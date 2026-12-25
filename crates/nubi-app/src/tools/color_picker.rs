//! Screen sampling and a short-lived, click-consuming eyedropper session.
use std::{cell::RefCell, sync::mpsc, thread};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}
impl Color {
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
    pub fn rgb(self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }
    pub fn hsl(self) -> String {
        let (r, g, b) = (
            f64::from(self.r) / 255.,
            f64::from(self.g) / 255.,
            f64::from(self.b) / 255.,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let light = (max + min) / 2.;
        let saturation = if delta == 0. {
            0.
        } else {
            delta / (1. - (2. * light - 1.).abs())
        };
        let hue = if delta == 0. {
            0.
        } else if max == r {
            60. * ((g - b) / delta).rem_euclid(6.)
        } else if max == g {
            60. * ((b - r) / delta + 2.)
        } else {
            60. * ((r - g) / delta + 4.)
        };
        format!(
            "hsl({:.0}, {:.0}%, {:.0}%)",
            hue,
            saturation * 100.,
            light * 100.
        )
    }
}
pub fn remember(history: &mut Vec<Color>, color: Color) {
    history.retain(|old| *old != color);
    history.insert(0, color);
    history.truncate(8);
}
pub fn sample_cursor() -> Result<Color, String> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(|error| error.to_string())?;
    sample(point)
}
fn sample(point: POINT) -> Result<Color, String> {
    unsafe {
        let dc = GetDC(None);
        if dc.0.is_null() {
            return Err("Cannot read the screen".into());
        }
        let pixel = GetPixel(dc, point.x, point.y).0;
        ReleaseDC(None, dc);
        if pixel == u32::MAX {
            return Err("Cannot read this screen pixel".into());
        }
        Ok(Color {
            r: pixel as u8,
            g: (pixel >> 8) as u8,
            b: (pixel >> 16) as u8,
        })
    }
}
#[derive(Default)]
struct Selection {
    point: Option<POINT>,
    cancelled: bool,
}
thread_local! { static SELECTION: RefCell<Selection> = RefCell::default(); }
unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 && wp.0 as u32 == WM_LBUTTONDOWN {
            let point = (*(lp.0 as *const MSLLHOOKSTRUCT)).pt;
            SELECTION.with(|state| state.borrow_mut().point = Some(point));
            return LRESULT(1);
        }
        if code >= 0
            && wp.0 as u32 == WM_LBUTTONUP
            && SELECTION.with(|state| state.borrow().point.is_some())
        {
            PostQuitMessage(0);
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wp, lp)
    }
}
unsafe extern "system" fn keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0
            && wp.0 as u32 == WM_KEYDOWN
            && (*(lp.0 as *const KBDLLHOOKSTRUCT)).vkCode == 0x1b
        {
            SELECTION.with(|state| state.borrow_mut().cancelled = true);
            PostQuitMessage(0);
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wp, lp)
    }
}
pub struct Picker {
    thread_id: u32,
    thread: Option<thread::JoinHandle<()>>,
    pub result: mpsc::Receiver<Result<Option<Color>, String>>,
}
impl Picker {
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (sender, result) = mpsc::channel();
        let thread = thread::spawn(move || unsafe {
            let setup = (|| -> windows::core::Result<(HHOOK, HHOOK)> {
                let module = GetModuleHandleW(None)?;
                let mouse_hook =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module.into()), 0)?;
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module.into()), 0) {
                    Ok(key_hook) => Ok((mouse_hook, key_hook)),
                    Err(error) => {
                        let _ = UnhookWindowsHookEx(mouse_hook);
                        Err(error)
                    }
                }
            })();
            let (mouse_hook, key_hook) = match setup {
                Ok(hooks) => hooks,
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                    return;
                }
            };
            let mut message = MSG::default();
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let _ = ready_tx.send(Ok(GetCurrentThreadId()));
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let _ = UnhookWindowsHookEx(mouse_hook);
            let _ = UnhookWindowsHookEx(key_hook);
            let picked = SELECTION.with(|state| {
                let state = state.borrow();
                if state.cancelled {
                    Ok(None)
                } else {
                    state.point.map(sample).transpose()
                }
            });
            let _ = sender.send(picked);
            wake();
        });
        let thread_id = ready_rx.recv().map_err(|error| error.to_string())??;
        Ok(Self {
            thread_id,
            thread: Some(thread),
            result,
        })
    }
}
impl Drop for Picker {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_formats_and_recent_eight() {
        let red = Color { r: 255, g: 0, b: 0 };
        assert_eq!(red.hex(), "#FF0000");
        assert_eq!(red.rgb(), "rgb(255, 0, 0)");
        assert_eq!(red.hsl(), "hsl(0, 100%, 50%)");
        assert_eq!(
            Color {
                r: 255,
                g: 255,
                b: 255
            }
            .hsl(),
            "hsl(0, 0%, 100%)"
        );
        assert_eq!(Color { r: 0, g: 0, b: 255 }.hsl(), "hsl(240, 100%, 50%)");
        let mut history = Vec::new();
        for r in 0..12 {
            remember(&mut history, Color { r, g: 0, b: 0 });
        }
        assert_eq!(history.len(), 8);
        let color = history[4];
        remember(&mut history, color);
        assert_eq!(history.len(), 8);
        assert_eq!(history[0], color);
    }
}
