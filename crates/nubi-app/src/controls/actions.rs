//! One-tap Controls tiles: open a Windows app or tool, lock, sleep, and Keep awake.
use windows_sys::Win32::System::Power::{SetSuspendState, SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_OEM_PERIOD,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// True when `id` is a one-tap tile handled here (it has no on/off state).
pub fn is_action(id: &str) -> bool {
    matches!(id, "lock" | "shot" | "record" | "calc" | "camera" | "sleep" | "timer" | "clip" | "emoji" | "captions" | "settings")
}

/// Runs a one-tap tile. Returns false when Windows refused.
pub fn run(id: &str) -> bool {
    match id {
        "lock" => unsafe { LockWorkStation() != 0 },
        "sleep" => unsafe { SetSuspendState(0, 0, 0) != 0 },
        "shot" => open("ms-screenclip:"),
        "record" => open("ms-screenclip:?type=recording"),
        "calc" => open("calculator:"),
        "camera" => open("microsoft.windows.camera:"),
        "timer" => open("ms-clock:"),
        "settings" => open("ms-settings:"),
        // Clipboard history, the emoji panel and Live captions have no URI: send their shortcuts.
        "clip" => keys(&[VK_LWIN, b'V'.into()]),
        "emoji" => keys(&[VK_LWIN, VK_OEM_PERIOD]),
        "captions" => keys(&[VK_LWIN, VK_CONTROL, b'L'.into()]),
        _ => false,
    }
}

/// Keeps the PC and screen awake while `on`.
pub fn keep_awake(on: bool) {
    let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
    unsafe { SetThreadExecutionState(flags) };
}

pub fn open(uri: &str) -> bool {
    let wide: Vec<u16> = uri.encode_utf16().chain(Some(0)).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    result as isize > 32
}

/// Presses the keys in order, then releases them in reverse.
fn keys(chord: &[VIRTUAL_KEY]) -> bool {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
    };
    let inputs: Vec<INPUT> = chord.iter().map(|&vk| key(vk, false)).chain(chord.iter().rev().map(|&vk| key(vk, true))).collect();
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}
