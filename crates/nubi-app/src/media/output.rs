//! Sound output panel for the Music tab: output devices (pick the default) and per-app volume.
//! Runs on its own COM thread. Setting the default device uses the undocumented `IPolicyConfig`
//! interface, the same one the Windows sound flyout uses; owner approved it on 2026-11-30.
// `IPolicyConfig` methods keep their COM names.
#![allow(non_snake_case)]
use crate::controls::sys::audio::Com;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::core::{interface, IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateExpired, ERole, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

/// CPolicyConfigClient.
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Only `SetDefaultEndpoint` is called; the slots before it keep the vtable order.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self) -> HRESULT;
    fn GetDeviceFormat(&self) -> HRESULT;
    fn ResetDeviceFormat(&self) -> HRESULT;
    fn SetDeviceFormat(&self) -> HRESULT;
    fn GetProcessingPeriod(&self) -> HRESULT;
    fn SetProcessingPeriod(&self) -> HRESULT;
    fn GetShareMode(&self) -> HRESULT;
    fn SetShareMode(&self) -> HRESULT;
    fn GetPropertyValue(&self) -> HRESULT;
    fn SetPropertyValue(&self) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// Sessions are grouped by this name.
    pub name: String,
    /// 0..100.
    pub volume: f32,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub apps: Vec<App>,
}

pub enum Command {
    Refresh,
    SetDefault(String),
    /// App name, 0..100.
    SetVolume(String, f32),
    SetMute(String, bool),
}

pub struct Output {
    pub commands: Sender<Command>,
    pub states: Receiver<State>,
}

pub fn start() -> Output {
    let (commands, command_rx) = mpsc::channel();
    let (state_tx, states) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new().name("nubi-output".into()).spawn(move || run(&command_rx, &state_tx)) {
        eprintln!("[nubi] sound output worker not started: {error}");
    }
    Output { commands, states }
}

fn run(commands: &Receiver<Command>, states: &Sender<State>) {
    let _com = Com::init();
    let Ok(enumerator) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
        return;
    };
    for command in commands {
        match command {
            Command::Refresh => {}
            Command::SetDefault(id) => set_default(&id),
            Command::SetVolume(name, volume) => {
                for (_, control) in sessions(&enumerator).into_iter().filter(|(app, _)| *app == name) {
                    let _ = unsafe { control.SetMasterVolume((volume / 100.).clamp(0., 1.), std::ptr::null()) };
                }
            }
            Command::SetMute(name, muted) => {
                for (_, control) in sessions(&enumerator).into_iter().filter(|(app, _)| *app == name) {
                    let _ = unsafe { control.SetMute(muted, std::ptr::null()) };
                }
            }
        }
        if states.send(read(&enumerator)).is_err() {
            return;
        }
    }
}

fn read(enumerator: &IMMDeviceEnumerator) -> State {
    let default = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.ok().and_then(|device| device_id(&device));
    let mut devices = Vec::new();
    if let Ok(collection) = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) } {
        for index in 0..unsafe { collection.GetCount() }.unwrap_or(0) {
            let Ok(device) = (unsafe { collection.Item(index) }) else { continue };
            let Some(id) = device_id(&device) else { continue };
            let name = friendly_name(&device).unwrap_or_else(|| "Output device".into());
            devices.push(Device { default: default.as_deref() == Some(id.as_str()), id, name });
        }
    }
    let mut apps: Vec<App> = Vec::new();
    for (name, control) in sessions(enumerator) {
        if apps.iter().any(|app| app.name == name) {
            continue;
        }
        let volume = unsafe { control.GetMasterVolume() }.unwrap_or(1.) * 100.;
        let muted = unsafe { control.GetMute() }.is_ok_and(|muted| muted.as_bool());
        apps.push(App { name, volume, muted });
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    State { devices, apps }
}

/// Live audio sessions on the default output device, with the app name of each.
fn sessions(enumerator: &IMMDeviceEnumerator) -> Vec<(String, ISimpleAudioVolume)> {
    let mut found = Vec::new();
    let Ok(device) = (unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }) else { return found };
    let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else { return found };
    let Ok(list) = (unsafe { manager.GetSessionEnumerator() }) else { return found };
    for index in 0..unsafe { list.GetCount() }.unwrap_or(0) {
        let Ok(session) = (unsafe { list.GetSession(index) }) else { continue };
        if unsafe { session.GetState() }.is_ok_and(|state| state == AudioSessionStateExpired) {
            continue;
        }
        let Ok(session2) = session.cast::<IAudioSessionControl2>() else { continue };
        let Ok(control) = session.cast::<ISimpleAudioVolume>() else { continue };
        let system = unsafe { session2.IsSystemSoundsSession() } == windows::Win32::Foundation::S_OK;
        let name = if system {
            "System sounds".to_string()
        } else {
            match unsafe { session2.GetProcessId() }.ok().and_then(process_name) {
                Some(name) => name,
                None => continue,
            }
        };
        found.push((name, control));
    }
    found
}

fn set_default(id: &str) {
    let Ok(policy) = (unsafe { CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG, None, CLSCTX_ALL) }) else { return };
    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    for role in [eConsole, eMultimedia, eCommunications] {
        let _ = unsafe { policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role) };
    }
}

fn device_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let id = device.GetId().ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as _));
        text
    }
}

fn friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let text = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let text = text.ok()?;
        let name = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        name
    }
}

/// "chrome.exe" becomes "Chrome".
fn process_name(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return None;
    }
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let ok = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        ok
    };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buffer[..size as usize]);
    let stem = std::path::Path::new(&path).file_stem()?.to_string_lossy().to_string();
    let mut chars = stem.chars();
    Some(chars.next()?.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_has_a_name() {
        assert!(process_name(std::process::id()).is_some_and(|name| !name.is_empty()));
    }

    /// Needs real audio hardware.
    #[test]
    #[ignore]
    fn reads_live_devices_and_policy_config() {
        let _com = Com::init();
        let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
        let state = read(&enumerator);
        println!("{state:#?}");
        assert!(state.devices.iter().filter(|device| device.default).count() == 1);
        let policy = unsafe { CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG, None, CLSCTX_ALL) };
        assert!(policy.is_ok());
    }

    #[test]
    fn missing_process_has_no_name() {
        assert_eq!(process_name(0), None);
    }
}
