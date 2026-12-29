//! The screen in use: the one with the window the person works in. The notch, its messages and
//! Nubi's own windows go there, and new windows of other apps too when the person wants that.
//! Everything here runs on the UI thread.
use nubi_core::settings::Settings;
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL},
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::*,
    },
};

/// How long a window is in front before its screen counts, so that passing over windows moves nothing.
const SETTLE: Duration = Duration::from_millis(250);

thread_local! {
    static IN_USE: Cell<usize> = const { Cell::new(0) };
    /// The screen that may be next, and since when.
    static NEXT: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// All screens, in the order of `Settings::monitor`.
fn screens() -> Vec<HMONITOR> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: the enumeration below is synchronous and hands over its live Vec.
        unsafe { &mut *(data as *mut Vec<HMONITOR>) }.push(monitor);
        1
    }
    let mut found = Vec::new();
    // SAFETY: see `collect`.
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), &mut found as *mut Vec<HMONITOR> as LPARAM) };
    found
}

/// The part of a screen that the taskbar leaves free.
fn work(monitor: HMONITOR) -> Option<RECT> {
    let zero = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, rcMonitor: zero, rcWork: zero, dwFlags: 0 };
    // SAFETY: `info` is live and says its size.
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

fn class(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the length is that of the buffer.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

/// Parts of Windows that come to the front without the person working in them: the desktop spans
/// every screen, and the taskbar, Start and Alt+Tab stand where Windows wants them.
fn part_of_windows(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "MultitaskingViewFrame" | "TopLevelWindowForOverflowXamlIsland"
    )
}

/// The screen that counts after `seen` was in front at `now`.
fn settle(current: usize, next: Option<(usize, Instant)>, seen: Option<usize>, now: Instant) -> (usize, Option<(usize, Instant)>) {
    match (seen, next) {
        (None, _) => (current, None),
        (Some(seen), _) if seen == current => (current, None),
        (Some(seen), Some((waiting, since))) if seen == waiting => {
            if now.duration_since(since) >= SETTLE { (seen, None) } else { (current, next) }
        }
        (Some(seen), _) => (current, Some((seen, now))),
    }
}

/// Looks at the window in front. Called on every turn of the UI timer.
pub fn track(now: Instant) {
    // SAFETY: only reads.
    let window = unsafe { GetForegroundWindow() };
    // Tool windows are palettes and Nubi's own notch and messages.
    let counts = !window.is_null() && unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW as isize == 0 && unsafe { IsIconic(window) } == 0;
    let seen = counts
        .then(|| unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) })
        .filter(|monitor| !monitor.is_null() && !part_of_windows(&class(window)))
        .and_then(|monitor| screens().iter().position(|other| *other == monitor));
    let (current, next) = settle(IN_USE.get(), NEXT.get(), seen, now);
    IN_USE.set(current);
    NEXT.set(next);
}

/// Where the notch and the messages belong.
pub fn wanted(settings: &Settings) -> usize {
    if settings.follow_screen { IN_USE.get() } else { settings.monitor }
}

/// `window` at the same place on another screen, smaller only when it does not fit there.
fn moved(window: RECT, from: RECT, to: RECT) -> RECT {
    let axis = |start: i32, end: i32, from: (i32, i32), to: (i32, i32)| {
        let length = (end - start).min(to.1 - to.0);
        let start = (to.0 + start - from.0).clamp(to.0, to.1 - length);
        (start, start + length)
    };
    let (left, right) = axis(window.left, window.right, (from.left, from.right), (to.left, to.right));
    let (top, bottom) = axis(window.top, window.bottom, (from.top, from.bottom), (to.top, to.bottom));
    RECT { left, top, right, bottom }
}

/// Puts a window on the screen `index`. It keeps its place when it is there already.
fn bring(window: HWND, index: usize) {
    // SAFETY: handles are only passed on to Windows, which refuses the ones that are gone.
    unsafe {
        let screens = screens();
        let from = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let Some(&to) = screens.get(index) else { return };
        let mut area = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if from == to || GetWindowRect(window, &mut area) == 0 {
            return;
        }
        let (Some(from), Some(to)) = (work(from), work(to)) else { return };
        if IsZoomed(window) != 0 {
            // Its normal size goes over first, then it fills the screen it is on, whatever size that has.
            let mut place: WINDOWPLACEMENT = std::mem::zeroed();
            place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(window, &mut place) != 0 {
                place.flags |= WPF_ASYNCWINDOWPLACEMENT;
                place.rcNormalPosition = moved(place.rcNormalPosition, from, to);
                for show in [SW_SHOWNOACTIVATE, SW_SHOWMAXIMIZED] {
                    place.showCmd = show as u32;
                    SetWindowPlacement(window, &place);
                }
            }
            return;
        }
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let area = moved(area, from, to);
        SetWindowPos(window, std::ptr::null_mut(), area.left, area.top, area.right - area.left, area.bottom - area.top, flags);
    }
}

/// A window of Nubi that opens now.
pub fn open_here(window: isize, settings: &Settings) {
    if settings.follow_screen {
        bring(window as HWND, IN_USE.get());
    }
}

/// The middle of the screen in use, for a window that asks for one quick answer.
pub fn middle(width: f64, height: f64) -> Option<(i32, i32)> {
    let monitor = *screens().get(IN_USE.get())?;
    let area = work(monitor)?;
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(monitor: HMONITOR, kind: i32, x: *mut u32, y: *mut u32) -> i32;
    }
    let (mut x, mut y) = (96, 96);
    // SAFETY: both results are live.
    unsafe { GetDpiForMonitor(monitor, 0, &mut x, &mut y) };
    let scale = f64::from(x.max(96)) / 96.;
    let at = |from: i32, to: i32, size: f64| from + (to - from - (size * scale).round() as i32) / 2;
    Some((at(area.left, area.right, width), at(area.top, area.bottom, height)))
}

struct Hook(HWINEVENTHOOK);
impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: made on this thread by `follow_windows`.
        unsafe { UnhookWinEvent(self.0) };
    }
}

/// Moves new windows of other apps to the screen in use, or stops doing it.
pub fn follow_windows(on: bool) {
    HOOK.with_borrow_mut(|hook| {
        if on == hook.is_some() {
            return;
        }
        *hook = on
            // SAFETY: out of context, so the callback runs on this thread, which has a message loop.
            .then(|| unsafe { SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, std::ptr::null_mut(), Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) })
            .filter(|hook| !hook.is_null())
            .map(Hook);
    });
}

/// A window a person would call a window: it has a title bar, belongs to no other window and is no palette.
fn a_window(style: u32, extended: u32, owned: bool) -> bool {
    style & WS_CAPTION == WS_CAPTION && style & (WS_CHILD | WS_MINIMIZE) == 0 && extended & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0 && !owned
}

unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, child: i32, _: u32, _: u32) {
    if window.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    // SAFETY: only reads; a window that is gone reads as zero and is no window.
    let (style, extended, owned, pressed) = unsafe {
        (GetWindowLongPtrW(window, GWL_STYLE) as u32, GetWindowLongPtrW(window, GWL_EXSTYLE) as u32, !GetWindow(window, GW_OWNER).is_null(), GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0)
    };
    // While the button is down the person is placing it, such as a browser tab pulled out to another screen.
    if a_window(style, extended, owned) && !pressed && !part_of_windows(&class(window)) {
        bring(window, IN_USE.get());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }
    fn sides(area: RECT) -> [i32; 4] {
        [area.left, area.top, area.right, area.bottom]
    }

    #[test]
    fn a_screen_counts_only_after_a_moment() {
        let start = Instant::now();
        let later = start + SETTLE;
        assert_eq!(settle(0, None, Some(0), start), (0, None));
        let (current, next) = settle(0, None, Some(1), start);
        assert_eq!((current, next), (0, Some((1, start))));
        assert_eq!(settle(0, next, Some(1), start + SETTLE / 2), (0, next), "still passing");
        assert_eq!(settle(0, next, Some(1), later), (1, None));
        assert_eq!(settle(0, next, Some(2), later), (0, Some((2, later))), "a third screen starts over");
        assert_eq!(settle(0, next, None, later), (0, None), "the desktop or the taskbar says nothing");
    }

    #[test]
    fn a_window_keeps_its_place_and_fits_on_the_other_screen() {
        let (right, left) = (rect(0, 0, 1920, 1040), rect(-1920, 0, 0, 1080));
        assert_eq!(sides(moved(rect(100, 50, 900, 650), right, left)), [-1820, 50, -1020, 650]);
        assert_eq!(sides(moved(rect(-1820, 50, -1020, 650), left, right)), [100, 50, 900, 650]);
        let small = rect(1920, 200, 3200, 900);
        assert_eq!(sides(moved(rect(1000, 600, 1900, 1000), right, small)), [2300, 500, 3200, 900], "pushed inside");
        assert_eq!(sides(moved(rect(0, 0, 1920, 1040), right, small)), [1920, 200, 3200, 900], "too large, so it fills it");
    }

    #[test]
    fn only_real_windows_are_moved() {
        assert!(a_window(WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, false));
        assert!(!a_window(WS_POPUP | WS_VISIBLE, 0, false), "a menu or a hint");
        assert!(!a_window(WS_OVERLAPPEDWINDOW, 0, true), "a dialog stays with its window");
        assert!(!a_window(WS_OVERLAPPEDWINDOW, WS_EX_TOOLWINDOW, false));
        assert!(!a_window(WS_OVERLAPPEDWINDOW | WS_MINIMIZE, 0, false));
        assert!(part_of_windows("Shell_TrayWnd") && !part_of_windows("CASCADIA_HOSTING_WINDOW_CLASS"));
    }

    #[test]
    fn a_fixed_screen_wins_when_the_notch_does_not_follow() {
        let fixed = Settings { follow_screen: false, monitor: 1, ..Settings::default() };
        assert_eq!(wanted(&fixed), 1);
        assert_eq!(wanted(&Settings { follow_screen: true, ..fixed }), IN_USE.get());
    }
}
