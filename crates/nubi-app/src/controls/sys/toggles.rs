//! On/off tiles: reads the real Windows state and switches it (stage D).
//!
//! Runs on its own COM thread, apart from the volume worker, because a radio or the hotspot
//! can take seconds to answer. It does nothing until the UI sends a command, so a closed
//! Controls tab costs nothing.
//!
//! Night light, Focus and Nearby sharing have no public API. The owner approved the
//! undocumented state they use on 2026-11-29. A tile that cannot be switched reports
//! `available: false` instead of pretending.
use super::audio::Com;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::core::{w, GUID, PCWSTR};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringCapability, TetheringOperationStatus, TetheringOperationalState,
};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eCommunications, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Toggle {
    pub on: bool,
    /// False when Nubi cannot switch it on this PC. `on` may still be the real state.
    pub available: bool,
    /// Second line of the tile, when it says more than On or Off.
    pub note: Option<String>,
}

impl Toggle {
    fn switch(on: bool) -> Self {
        Self { on, available: true, note: None }
    }
    fn fixed(on: bool, note: &str) -> Self {
        Self { on, available: false, note: Some(note.into()) }
    }
    fn read(on: Option<bool>) -> Self {
        on.map_or_else(|| Self::fixed(false, "Not available"), Self::switch)
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub toggles: BTreeMap<&'static str, Toggle>,
    /// Changes Windows refused since the last state: tile and reason.
    pub failed: Vec<(&'static str, String)>,
}

pub enum Command {
    Refresh,
    Set(&'static str, bool),
    /// Next display arrangement: this screen only, duplicate, extend.
    Project,
}

pub struct Toggles {
    pub commands: Sender<Command>,
    pub states: Receiver<State>,
}

pub fn start() -> Toggles {
    let (commands, command_rx) = mpsc::channel();
    let (state_tx, states) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new().name("nubi-toggles".into()).spawn(move || run(&command_rx, &state_tx)) {
        eprintln!("[nubi] toggles worker not started: {error}");
    }
    Toggles { commands, states }
}

fn run(commands: &Receiver<Command>, states: &Sender<State>) {
    let _com = Com::init();
    let mut grounded = Vec::new();
    while let Ok(first) = commands.recv() {
        let mut failed = Vec::new();
        for command in std::iter::once(first).chain(commands.try_iter()) {
            let (id, result) = match command {
                Command::Refresh => continue,
                Command::Set(id, on) => (id, set(id, on, &mut grounded)),
                Command::Project => ("project", next_projection()),
            };
            if let Err(error) = result {
                eprintln!("[nubi] control {id}: {error}");
                failed.push((id, error));
            }
        }
        if states.send(State { toggles: read(), failed }).is_err() {
            return;
        }
    }
}

pub fn read() -> BTreeMap<&'static str, Toggle> {
    let radios = radios();
    let states: Vec<_> = radios.iter().filter_map(|radio| radio.State().ok()).collect();
    BTreeMap::from([
        ("wifi", radio(&radios, RadioKind::WiFi)),
        ("bt", radio(&radios, RadioKind::Bluetooth)),
        ("air", Toggle::read((!states.is_empty()).then(|| !states.contains(&RadioState::On)))),
        ("hot", hotspot()),
        ("share", Toggle::read(Some(dword(HKEY_CURRENT_USER, CDP, w!("NearShareChannelUserAuthzPolicy")).unwrap_or(0) != 0))),
        ("focus", Toggle::read(quiet_profile().map(|profile| profile != 0))),
        ("night", Toggle::read(binary(NIGHT, w!("Data")).as_deref().and_then(night_on))),
        ("dark", Toggle::switch(dword(HKEY_CURRENT_USER, THEME, w!("AppsUseLightTheme")) == Some(0))),
        ("micmute", Toggle::read(microphones().first().and_then(|mic| unsafe { mic.GetMute() }.ok()).map(|muted| muted.as_bool()))),
        ("project", projection()),
        // Windows gives apps no supported way to switch these, so the tiles only show them.
        ("rotate", Toggle::fixed(dword(HKEY_LOCAL_MACHINE, ROTATION, w!("Enable")) == Some(0), "Not available")),
        ("filter", shown_only(dword(HKEY_CURRENT_USER, FILTER, w!("Active")) == Some(1))),
        ("mono", shown_only(dword(HKEY_CURRENT_USER, SOUND, w!("AccessibilityMonoMixState")) == Some(1))),
    ])
}

fn shown_only(on: bool) -> Toggle {
    Toggle::fixed(on, if on { "On in Windows" } else { "Not available" })
}

fn set(id: &str, on: bool, grounded: &mut Vec<RadioKind>) -> Result<(), String> {
    match id {
        "wifi" => set_radios(&[RadioKind::WiFi], on),
        "bt" => set_radios(&[RadioKind::Bluetooth], on),
        "air" => airplane(on, grounded),
        "hot" => set_hotspot(on),
        "share" => {
            // 1 is "My devices only", the narrower of the two sharing choices.
            set_dword(CDP, w!("NearShareChannelUserAuthzPolicy"), u32::from(on))
        }
        "focus" => set_quiet_profile(u32::from(on)),
        "night" => {
            let data = binary(NIGHT, w!("Data")).ok_or("Night light is not set up")?;
            let next = night_set(&data, on).ok_or("Unknown Night light data")?;
            set_value(NIGHT, w!("Data"), REG_BINARY, &next)
        }
        "dark" => {
            let light = u32::from(!on);
            set_dword(THEME, w!("AppsUseLightTheme"), light)?;
            set_dword(THEME, w!("SystemUsesLightTheme"), light)?;
            theme_changed();
            Ok(())
        }
        "micmute" => {
            let mics = microphones();
            if mics.is_empty() {
                return Err("No microphone".into());
            }
            mics.iter().try_for_each(|mic| unsafe { mic.SetMute(on, std::ptr::null()) }.map_err(text))
        }
        _ => Err("Not available".into()),
    }
}

fn text(error: windows::core::Error) -> String {
    error.message()
}

// Radios.

fn radios() -> Vec<Radio> {
    Radio::GetRadiosAsync().and_then(|operation| operation.join()).map(|list| list.into_iter().collect()).unwrap_or_default()
}

fn radio(radios: &[Radio], kind: RadioKind) -> Toggle {
    let Some(radio) = radios.iter().find(|radio| radio.Kind() == Ok(kind)) else {
        return Toggle::fixed(false, "Not available");
    };
    match radio.State() {
        Ok(RadioState::On) => Toggle::switch(true),
        Ok(RadioState::Off) => Toggle::switch(false),
        _ => Toggle::fixed(false, "Off by hardware"),
    }
}

fn set_radios(kinds: &[RadioKind], on: bool) -> Result<(), String> {
    let access = Radio::RequestAccessAsync().and_then(|operation| operation.join()).map_err(text)?;
    if access != RadioAccessStatus::Allowed {
        return Err("Blocked by Windows".into());
    }
    let state = if on { RadioState::On } else { RadioState::Off };
    let mut found = false;
    for radio in radios().iter().filter(|radio| radio.Kind().is_ok_and(|kind| kinds.contains(&kind))) {
        found = true;
        let status = radio.SetStateAsync(state).and_then(|operation| operation.join()).map_err(text)?;
        if status != RadioAccessStatus::Allowed {
            return Err("Blocked by Windows".into());
        }
    }
    found.then_some(()).ok_or_else(|| "Not available".into())
}

/// Turns every radio off, and later turns back on only the ones it turned off.
fn airplane(on: bool, grounded: &mut Vec<RadioKind>) -> Result<(), String> {
    if on {
        let flying: Vec<_> = radios()
            .iter()
            .filter(|radio| radio.State() == Ok(RadioState::On))
            .filter_map(|radio| radio.Kind().ok())
            .collect();
        set_radios(&flying, false)?;
        *grounded = flying;
        return Ok(());
    }
    let kinds = if grounded.is_empty() { vec![RadioKind::WiFi, RadioKind::Bluetooth] } else { std::mem::take(grounded) };
    set_radios(&kinds, true)
}

// Hotspot.

fn tethering() -> Result<NetworkOperatorTetheringManager, String> {
    let profile = NetworkInformation::GetInternetConnectionProfile().map_err(|_| "No internet")?;
    match NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&profile) {
        Ok(TetheringCapability::Enabled) => {}
        _ => return Err("Not available".into()),
    }
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).map_err(text)
}

fn hotspot() -> Toggle {
    let manager = match tethering() {
        Ok(manager) => manager,
        Err(reason) => return Toggle::fixed(false, &reason),
    };
    let on = manager.TetheringOperationalState() == Ok(TetheringOperationalState::On);
    let clients = if on { manager.ClientCount().unwrap_or(0) } else { 0 };
    Toggle { on, available: true, note: (clients > 0).then(|| format!("{clients} connected")) }
}

fn set_hotspot(on: bool) -> Result<(), String> {
    let manager = tethering()?;
    let operation = if on { manager.StartTetheringAsync() } else { manager.StopTetheringAsync() };
    let result = operation.and_then(|operation| operation.join()).map_err(text)?;
    match result.Status().map_err(text)? {
        TetheringOperationStatus::Success => Ok(()),
        TetheringOperationStatus::WiFiDeviceOff => Err("Wi-Fi is off".into()),
        _ => Err("Windows refused".into()),
    }
}

// Registry.

const CDP: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CDP");
const THEME: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const FILTER: PCWSTR = w!("Software\\Microsoft\\ColorFiltering");
const SOUND: PCWSTR = w!("Software\\Microsoft\\Multimedia\\Audio");
const ROTATION: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AutoRotation");
const NIGHT: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current\\default$windows.data.bluelightreduction.bluelightreductionstate\\windows.data.bluelightreduction.bluelightreductionstate");

fn dword(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let read = unsafe { RegGetValueW(root, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size)) };
    (read == ERROR_SUCCESS).then_some(value)
}

fn binary(key: PCWSTR, name: PCWSTR) -> Option<Vec<u8>> {
    let mut data = vec![0u8; 1024];
    let mut size = data.len() as u32;
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr().cast()), Some(&mut size)) };
    data.truncate(size as usize);
    (read == ERROR_SUCCESS).then_some(data)
}

fn set_dword(key: PCWSTR, name: PCWSTR, value: u32) -> Result<(), String> {
    set_value(key, name, REG_DWORD, &value.to_le_bytes())
}

fn set_value(key: PCWSTR, name: PCWSTR, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), String> {
    let written = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, kind.0, Some(data.as_ptr().cast()), data.len() as u32) };
    written.ok().map_err(text)
}

/// Tells open apps and the taskbar to read the theme again.
fn theme_changed() {
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None);
    }
}

// Night light. The value is a header, a change stamp (bytes 10 to 14), the length of the inner
// record (byte 18) and the record itself, which holds the pair 10 00 at byte 23 while it is on.

const NIGHT_STAMP: std::ops::Range<usize> = 10..15;
const NIGHT_LENGTH: usize = 18;
const NIGHT_FLAG: usize = 23;

fn night_on(data: &[u8]) -> Option<bool> {
    let known = data.starts_with(b"CB\x01\0") && data.len() > NIGHT_FLAG + 1 && data[NIGHT_LENGTH + 1..].starts_with(b"CB\x01\0");
    known.then(|| data[NIGHT_FLAG..].starts_with(&[0x10, 0]))
}

fn night_set(data: &[u8], on: bool) -> Option<Vec<u8>> {
    let mut data = data.to_vec();
    if night_on(&data)? == on {
        return Some(data);
    }
    if on {
        data.splice(NIGHT_FLAG..NIGHT_FLAG, [0x10, 0]);
        data[NIGHT_LENGTH] = data[NIGHT_LENGTH].checked_add(2)?;
    } else {
        data.drain(NIGHT_FLAG..NIGHT_FLAG + 2);
        data[NIGHT_LENGTH] = data[NIGHT_LENGTH].checked_sub(2)?;
    }
    // Windows ignores a value whose stamp did not grow. The stamp is a little-endian base-128
    // number: the top bit of a byte only says that another byte follows.
    for byte in &mut data[NIGHT_STAMP] {
        if *byte & 0x7f != 0x7f {
            *byte += 1;
            return Some(data);
        }
        *byte &= 0x80;
    }
    None
}

// Focus (Do not disturb): the shell's published state. 0 off, 1 priority only, 2 alarms only.

const QUIET_HOURS: u64 = 0x0D83_063E_A3BF_1C75;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryWnfStateData(name: *const u64, kind: *const GUID, scope: *const core::ffi::c_void, stamp: *mut u32, data: *mut core::ffi::c_void, size: *mut u32) -> i32;
    fn NtUpdateWnfStateData(name: *const u64, data: *const core::ffi::c_void, size: u32, kind: *const GUID, scope: *const core::ffi::c_void, matching: u32, check: u32) -> i32;
}

fn quiet_profile() -> Option<u32> {
    let (mut stamp, mut value, mut size) = (0, 0u32, size_of::<u32>() as u32);
    let status = unsafe { NtQueryWnfStateData(&QUIET_HOURS, std::ptr::null(), std::ptr::null(), &mut stamp, (&raw mut value).cast(), &mut size) };
    (status >= 0 && size == 4).then_some(value)
}

fn set_quiet_profile(profile: u32) -> Result<(), String> {
    let status = unsafe { NtUpdateWnfStateData(&QUIET_HOURS, (&raw const profile).cast(), 4, std::ptr::null(), std::ptr::null(), 0, 0) };
    if status >= 0 && quiet_profile() == Some(profile) {
        Ok(())
    } else {
        Err("Windows refused".into())
    }
}

// Microphone: the default devices for apps and for calls, which may differ.

fn microphones() -> Vec<IAudioEndpointVolume> {
    let Ok(enumerator) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
        return Vec::new();
    };
    [eConsole, eCommunications]
        .into_iter()
        .filter_map(|role| unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, role).ok()?.Activate(CLSCTX_ALL, None).ok() })
        .collect()
}

// Projection.

/// Connected displays and the current arrangement.
fn displays() -> Option<(usize, DISPLAYCONFIG_TOPOLOGY_ID)> {
    let query = |flags: QUERY_DISPLAY_CONFIG_FLAGS, topology: Option<*mut DISPLAYCONFIG_TOPOLOGY_ID>| unsafe {
        let (mut paths, mut modes) = (0, 0);
        GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes).ok().ok()?;
        let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(flags, &mut paths, path_list.as_mut_ptr(), &mut modes, mode_list.as_mut_ptr(), topology).ok().ok()?;
        path_list.truncate(paths as usize);
        Some(path_list)
    };
    let mut targets: Vec<_> = query(QDC_ALL_PATHS, None)?
        .iter()
        .map(|path| path.targetInfo)
        .filter(|target| target.targetAvailable.as_bool())
        .map(|target| (target.adapterId.HighPart, target.adapterId.LowPart, target.id))
        .collect();
    targets.sort_unstable();
    targets.dedup();
    let mut topology = DISPLAYCONFIG_TOPOLOGY_ID::default();
    query(QDC_DATABASE_CURRENT, Some(&mut topology))?;
    Some((targets.len(), topology))
}

fn projection() -> Toggle {
    match displays() {
        Some((count, topology)) if count > 1 => Toggle { on: false, available: true, note: Some(arrangement(topology).into()) },
        Some(_) => Toggle::fixed(false, "One screen"),
        None => Toggle::fixed(false, "Not available"),
    }
}

fn arrangement(topology: DISPLAYCONFIG_TOPOLOGY_ID) -> &'static str {
    match topology {
        DISPLAYCONFIG_TOPOLOGY_CLONE => "Duplicate",
        DISPLAYCONFIG_TOPOLOGY_EXTEND => "Extend",
        DISPLAYCONFIG_TOPOLOGY_EXTERNAL => "Second screen only",
        _ => "PC screen only",
    }
}

/// "Second screen only" is left out of the cycle: it can turn off the screen Nubi is on.
fn after(topology: DISPLAYCONFIG_TOPOLOGY_ID) -> SET_DISPLAY_CONFIG_FLAGS {
    match topology {
        DISPLAYCONFIG_TOPOLOGY_INTERNAL => SDC_TOPOLOGY_CLONE,
        DISPLAYCONFIG_TOPOLOGY_CLONE => SDC_TOPOLOGY_EXTEND,
        _ => SDC_TOPOLOGY_INTERNAL,
    }
}

fn next_projection() -> Result<(), String> {
    let (count, topology) = displays().ok_or("Not available")?;
    if count < 2 {
        return Err("One screen".into());
    }
    match unsafe { SetDisplayConfig(None, None, SDC_APPLY | after(topology)) } {
        0 => Ok(()),
        _ => Err("Windows refused".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: [u8; 26] = [
        0x43, 0x42, 1, 0, 0x0A, 2, 1, 0, 0x2A, 6, 0xC1, 0xF4, 0xE0, 0xD6, 6, 0x2A, 0x2B, 0x0E, 5, 0x43, 0x42, 1, 0, 0, 0, 0,
    ];

    #[test]
    fn night_light_data_switches_both_ways_and_always_grows_its_stamp() {
        assert_eq!(night_on(&OFF), Some(false));
        let on = night_set(&OFF, true).unwrap();
        assert_eq!(night_on(&on), Some(true));
        assert_eq!((on.len(), on[NIGHT_LENGTH]), (OFF.len() + 2, 7));
        let off = night_set(&on, false).unwrap();
        assert_eq!(night_on(&off), Some(false));
        assert_eq!(off[NIGHT_LENGTH..], OFF[NIGHT_LENGTH..]);
        assert_eq!(off[10], OFF[10] + 2);
        assert_eq!(night_set(&OFF, false).unwrap(), OFF, "no change, no new stamp");
        let mut full = OFF;
        full[10] = 0xFF;
        let carried = night_set(&full, true).unwrap();
        assert_eq!(carried[10..12], [0x80, 0xF5], "a full digit carries into the next");
    }

    #[test]
    fn unknown_night_light_data_is_never_rewritten() {
        assert_eq!(night_on(&[]), None);
        assert_eq!(night_set(&[0; 40], true), None);
        assert_eq!(night_set(&OFF[..20], true), None);
    }

    #[test]
    fn projection_cycle_never_leaves_only_the_second_screen() {
        for topology in [DISPLAYCONFIG_TOPOLOGY_INTERNAL, DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND, DISPLAYCONFIG_TOPOLOGY_EXTERNAL] {
            assert_ne!(after(topology), SDC_TOPOLOGY_EXTERNAL);
        }
    }

    /// Reads this PC's real state; changes nothing.
    #[test]
    #[ignore]
    fn live_state_reads() {
        let _com = Com::init();
        for (id, toggle) in read() {
            println!("{id}: {toggle:?}");
        }
    }

    /// Switches harmless settings and puts each one back. Skips the radios and hotspot, which
    /// would drop the network. Needs the owner's go-ahead: the screen changes for a moment.
    #[test]
    #[ignore]
    fn live_switches_and_restores() {
        let _com = Com::init();
        for id in ["micmute", "dark", "night", "focus", "share"] {
            let before = read()[id].clone();
            if !before.available {
                println!("{id}: not available");
                continue;
            }
            let switched = set(id, !before.on, &mut Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(700));
            let during = read()[id].on;
            let restored = set(id, before.on, &mut Vec::new());
            println!("{id}: {} -> {during} ({switched:?}), restored {restored:?}", before.on);
            assert_eq!(read()[id].on, before.on, "{id} restored");
            assert_ne!(during, before.on, "{id} switched");
        }
    }
}
