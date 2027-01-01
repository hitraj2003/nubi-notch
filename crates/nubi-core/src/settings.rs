//! User settings, stored in %APPDATA%\nubi\settings.json (moved from %APPDATA%\claude-overlay).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// "claude" | "codex" | "both"
    pub providers: String,
    /// "island" | "ring" | "taskbar" (old "notch" is read as "island")
    pub display_mode: String,
    /// Index into the monitor list.
    pub monitor: usize,
    /// The notch, its messages and Nubi's windows go to the screen in use instead of `monitor`.
    pub follow_screen: bool,
    /// New windows of other apps open on the screen in use too.
    pub apps_follow: bool,
    /// Edge for notch mode: "top" | "bottom" | "left" | "right"
    pub edge: String,
    /// Where the notch sits along its edge, 0..1 (centre = 0.5).
    pub notch_along: f64,
    /// Fold the notch to a small tab until the pointer reaches it.
    pub notch_on_hover: bool,
    /// Waiting approvals/questions in the notification island: "stack" (deck) | "list" (side by side).
    pub request_layout: String,
    /// Seconds a request card stays open before folding away (0 = until answered).
    pub request_popup_secs: u32,
    /// Seconds an approval or question waits in the overlay before the terminal asks instead.
    pub takeover_secs: u32,
    /// Claude questions in the overlay: "off" | "system" (the prompt's own options only) | "full".
    pub questions_mode: String,
    /// Floating ring position (physical px); None = default spot.
    pub ring_pos: Option<(i32, i32)>,
    /// Taskbar mode: "left" | "right"
    pub taskbar_side: String,
    pub dnd_hotkey: String,
    /// Opens the Claude/Codex launcher for the focused File Explorer folder. Empty = off.
    pub launch_hotkey: String,
    /// Opens the Agents window from any app. Empty = off.
    pub agents_hotkey: String,
    /// Opens the notch with the keyboard in it, and closes it again. Empty = off.
    pub notch_hotkey: String,
    /// The Agents window stays above other windows.
    pub agents_on_top: bool,
    pub launcher_enabled: bool,
    /// Quiet hours, local hour 0-23. Both set = active.
    pub quiet_start: Option<u8>,
    pub quiet_end: Option<u8>,
    /// Minute past the quiet hour, 0-59.
    pub quiet_start_min: u8,
    pub quiet_end_min: u8,
    pub follow_quiet_time: bool,
    pub sounds: bool,
    pub toast_when_fullscreen: bool,
    /// Keep notifications in the notch on every edge, including in full screen.
    pub notifications_inside_notch: bool,
    /// Install at idle startup; later checks offer updates. Off still checks and notifies.
    pub auto_update: bool,
    /// Start Nubi at Windows sign-in (HKCU Run key).
    pub auto_start: bool,
    /// Panel theme: "system" | "dark" | "light"
    pub theme: String,
    /// Panel accent: "yellow" | "terracotta" | "blue" | "green" | "violet" | "black"
    pub accent: String,
    /// Theme for the notch, toast, ring, ring tip and taskbar strip: "system" | "dark" | "light"
    pub notch_theme: String,
    /// Accent for the same surfaces (same values as `accent`).
    pub notch_accent: String,
    /// What the notch, its messages and the Agents window are made of:
    /// "ember" | "graphite" | "black" | "follow" | "fade" | "clear" | "acrylic" | "mica" | "color"
    pub notch_surface: String,
    /// How solid a see-through surface is, in percent (68 to 94).
    pub notch_solid: u8,
    /// The color of the surface "color", as "#rrggbb".
    pub notch_own: String,
    /// Fades only, no springs (also on when Windows asks for less motion).
    pub reduce_motion: bool,
    /// Music tab: look up synced lyrics on lrclib.net (sends the song title, artist, album and length).
    pub lyrics_online: bool,
    /// Tools, Keep awake: stop the PC from sleeping while an agent is working. The screen may turn off.
    pub awake_with_agents: bool,
    /// Say when an agent looks stuck.
    pub warn_stuck: bool,
    /// Say when the five-hour limit will not last.
    pub warn_limit: bool,
    /// One card with what happened while the person was away.
    pub away_card: bool,
    /// Local time "18:00" at which Nubi offers the daily summary. Empty = off.
    pub daily_at: String,
    /// Keep a note of each finished turn on this PC, for the daily summary.
    pub remember_day: bool,
    /// A paired phone may connect to this PC over the internet.
    pub phone: bool,
    /// What paired phones may do of the things that could do harm. Changed only on this PC.
    pub phone_can: PhoneCan,
    /// Folders in which a phone may start an agent.
    pub phone_folders: Vec<String>,
}

/// A switch for each thing a phone could do harm with (owner, 2026-12-30). The PC refuses what is off.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct PhoneCan {
    pub allow: bool,
    pub start: bool,
    pub rules: bool,
    pub unlock: bool,
    pub terminal: bool,
}

impl Default for PhoneCan {
    fn default() -> Self {
        Self { allow: true, start: true, rules: true, unlock: false, terminal: false }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            providers: "both".into(),
            display_mode: "island".into(),
            monitor: 0,
            follow_screen: true,
            apps_follow: false,
            edge: "top".into(),
            notch_along: 0.5,
            notch_on_hover: true,
            request_layout: "stack".into(),
            request_popup_secs: 8,
            questions_mode: "system".into(),
            takeover_secs: 10,
            ring_pos: None,
            taskbar_side: "right".into(),
            dnd_hotkey: "ctrl+alt+d".into(),
            launch_hotkey: "ctrl+shift+t".into(),
            agents_hotkey: "ctrl+alt+a".into(),
            notch_hotkey: String::new(),
            agents_on_top: false,
            launcher_enabled: true,
            quiet_start: None,
            quiet_end: None,
            quiet_start_min: 0,
            quiet_end_min: 0,
            follow_quiet_time: true,
            sounds: true,
            toast_when_fullscreen: true,
            notifications_inside_notch: false,
            auto_update: true,
            auto_start: false,
            theme: "system".into(),
            accent: "yellow".into(),
            notch_theme: "dark".into(),
            notch_accent: "yellow".into(),
            notch_surface: "ember".into(),
            notch_solid: 76,
            notch_own: "#2f6f62".into(),
            reduce_motion: false,
            lyrics_online: true,
            awake_with_agents: false,
            warn_stuck: true,
            warn_limit: true,
            away_card: true,
            daily_at: String::new(),
            remember_day: true,
            phone: false,
            phone_can: PhoneCan::default(),
            phone_folders: Vec::new(),
        }
    }
}

impl Settings {
    pub fn wants(&self, provider: &str) -> bool {
        self.providers == "both" || self.providers == provider
    }
}

pub fn data_dir() -> PathBuf {
    if crate::isolation::development() {
        return std::env::var_os("NUBI_DEV_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::config_dir()
                    .unwrap_or_else(std::env::temp_dir)
                    .join("nubi-dev")
            });
    }
    // Keep debug simulations and subprocess tests away from the installed app's data.
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("NUBI_SIM_DATA_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("nubi")
}

fn path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn load() -> Settings {
    // Before the rename to Nubi, settings lived in %APPDATA%\claude-overlay.
    let legacy = (!crate::isolation::development())
        .then(|| dirs::config_dir().map(|d| d.join("claude-overlay").join("settings.json")))
        .flatten();
    std::fs::read_to_string(path())
        .ok()
        .or_else(|| legacy.and_then(|p| std::fs::read_to_string(p).ok()))
        .and_then(|t| read(&t))
        .map(|mut s| {
            // The edge notch became the island (same edges, new shape).
            if s.display_mode == "notch" {
                s.display_mode = "island".into();
            }
            // Task Manager and "Startup apps" can turn it off too. The switch must show what really happens.
            s.auto_start = s.auto_start && starts_at_sign_in();
            s
        })
        .unwrap_or_default()
}

fn read(text: &str) -> Option<Settings> {
    let saved: serde_json::Value = serde_json::from_str(text).ok()?;
    let chosen = saved.get("follow_screen").is_some();
    let mut settings: Settings = serde_json::from_value(saved).ok()?;
    // Up to 0.1.6 the person could only pick a screen. Someone who picked another one keeps it.
    settings.follow_screen &= chosen || settings.monitor == 0;
    Some(settings)
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// What Task Manager and "Startup apps" say about each entry. No value means allowed.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
fn run_value(key: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_ANY};
    let mut data = [0u8; 2048];
    let mut size = data.len() as u32;
    // SAFETY: `size` is the length of `data`, and both names end in a zero.
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide("Nubi").as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), data.as_mut_ptr().cast(), &mut size) };
    (rc == 0).then(|| data[..size as usize].to_vec())
}
/// Windows marks an entry that was turned off with an odd first byte.
fn blocked(approved: Option<&[u8]>) -> bool {
    approved.and_then(|data| data.first()).is_some_and(|first| first & 1 == 1)
}
fn starts_at_sign_in() -> bool {
    crate::isolation::development() || (run_value(RUN).is_some() && !blocked(run_value(APPROVED).as_deref()))
}

/// Up to 0.1.3 Nubi told the browsers about a helper for its DeskTime extension. Both are gone.
pub fn forget_browser_helper() {
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
    if crate::isolation::development() {
        return;
    }
    for browser in [r"Google\Chrome", r"BraveSoftware\Brave-Browser", r"Microsoft\Edge"] {
        let key = wide(&format!(r"Software\{browser}\NativeMessagingHosts\dev.nubi.desktime"));
        // SAFETY: the name ends in a zero. A missing key is fine.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
}

/// Add or remove the HKCU Run entry that starts Nubi at sign-in.
pub fn apply_auto_start(on: bool) -> Result<(), String> {
    if crate::isolation::development() {
        return Ok(());
    }
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    };
    let key = wide(RUN);
    let name = wide("Nubi");
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = wide(&format!("\"{}\"", exe.display()));
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                cmd.as_ptr() as *const _,
                (cmd.len() * 2) as u32,
            )
        };
        if rc != 0 {
            return Err(format!("could not set auto-start (error {rc})"));
        }
        // The person asks for it here, so an older "off" in Startup apps goes.
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(APPROVED).as_ptr(), name.as_ptr()) };
        if rc != 0 && rc != 2 {
            return Err(format!("Windows keeps Nubi off in Startup apps (error {rc})"));
        }
    } else {
        // 2 = ERROR_FILE_NOT_FOUND: already off.
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        if rc != 0 && rc != 2 {
            return Err(format!("could not remove auto-start (error {rc})"));
        }
    }
    Ok(())
}

pub fn save(s: &Settings) -> Result<(), String> {
    std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
    let tmp = path().with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(s).unwrap()).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod startup_tests {
    #[test]
    fn settings_from_a_version_with_desktime_still_load() {
        let old = r#"{"sounds":false,"desktime_enabled":true,"desktime_tab":true,"dt_views":["day"],"dt_glance_kind":"leave","holidays":["2026-12-25"],"day_targets":{"1":"06:25"}}"#;
        assert!(!serde_json::from_str::<super::Settings>(old).unwrap().sounds);
    }

    #[test]
    fn a_screen_picked_before_the_notch_could_follow_stays_picked() {
        let follows = |text| super::read(text).unwrap().follow_screen;
        assert!(follows("{}") && follows(r#"{"monitor":0}"#));
        assert!(!follows(r#"{"monitor":1}"#));
        assert!(follows(r#"{"monitor":1,"follow_screen":true}"#) && !follows(r#"{"monitor":0,"follow_screen":false}"#));
    }

    #[test]
    fn windows_can_turn_the_start_at_sign_in_off() {
        assert!(!super::blocked(None), "no word from Windows means allowed");
        assert!(!super::blocked(Some(&[2, 0, 0, 0])) && !super::blocked(Some(&[6, 0, 0, 0])));
        assert!(super::blocked(Some(&[3, 0, 0, 0, 0x7e, 0x20])) && super::blocked(Some(&[7])));
        assert!(!super::blocked(Some(&[])));
    }
}
