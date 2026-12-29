//! Clipboard payloads never leave memory, and go when the PC sleeps, except the pinned ones. The message-only HWND listens even with Tools closed.
use std::{io::Cursor, sync::mpsc, thread};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Power::{RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification}},
        UI::WindowsAndMessaging::*,
    },
};

const TEXT: u32 = 13; // CF_UNICODETEXT
const DIB: u32 = 8; // CF_DIB
const DIBV5: u32 = 17; // CF_DIBV5
/// The PC goes to sleep: from the window procedure to the message loop, which owns the channel.
const SLEEP: u32 = WM_APP + 1;
const MAX_PAYLOAD: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    Text(String),
    Image(u32, Vec<u8>),
}
pub struct Entry {
    pub payload: Payload,
    pub pinned: bool,
    pub at: std::time::Instant,
}
#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
}
impl History {
    /// What Clear does, and sleep too.
    pub fn clear(&mut self) {
        self.entries.retain(|entry| entry.pinned);
    }
    pub fn push(&mut self, payload: Payload) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.payload == payload)
        {
            let mut entry = self.entries.remove(index);
            entry.at = std::time::Instant::now();
            self.entries.insert(0, entry);
            return;
        }
        if self.entries.len() == 25 {
            let Some(index) = self.entries.iter().rposition(|entry| !entry.pinned) else {
                return;
            };
            self.entries.remove(index);
        }
        self.entries.insert(
            0,
            Entry {
                payload,
                pinned: false,
                at: std::time::Instant::now(),
            },
        );
    }
}

struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn write(hwnd: HWND, payload: &Payload) -> Result<(), String> {
    unsafe {
        OpenClipboard(Some(hwnd)).map_err(|e| e.to_string())?;
        let _open = Open;
        let (format, bytes) = match payload {
            Payload::Text(text) => (
                TEXT,
                text.encode_utf16()
                    .chain(Some(0))
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            Payload::Image(format, bytes) => (*format, bytes.clone()),
        };
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err("Cannot allocate clipboard memory".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        let result =
            EmptyClipboard().and_then(|()| SetClipboardData(format, Some(HANDLE(memory.0))));
        if let Err(error) = result {
            let _ = GlobalFree(Some(memory));
            return Err(error.to_string());
        }
        Ok(()) // Windows owns the allocation after SetClipboardData succeeds.
    }
}

/// Formats on the open clipboard. Windows lists the source's own formats first, then the ones it
/// can convert them to.
unsafe fn offered() -> Vec<u32> {
    let mut formats = Vec::new();
    let mut format = 0;
    loop {
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            return formats;
        }
        formats.push(format);
    }
}

/// Images before text, because a source may also supply a textual description. Of the two image
/// formats, the one offered first: the other is a conversion that can shift colours.
fn preferred(offered: &[u32]) -> Vec<u32> {
    offered.iter().copied().filter(|format| [DIB, DIBV5].contains(format)).chain([TEXT]).collect()
}

unsafe fn read(hwnd: HWND) -> Result<Option<Payload>, ()> {
    unsafe {
        OpenClipboard(Some(hwnd)).map_err(|_| ())?;
        let _open = Open;
        for format in preferred(&offered()) {
            let Ok(handle) = GetClipboardData(format) else {
                continue;
            };
            let memory = HGLOBAL(handle.0);
            let size = GlobalSize(memory);
            if size == 0 || size > MAX_PAYLOAD {
                continue;
            }
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                continue;
            }
            let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(memory);
            if format == TEXT {
                let text: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .take_while(|c| *c != 0)
                    .collect();
                if !text.is_empty() {
                    return Ok(Some(Payload::Text(String::from_utf16_lossy(&text))));
                }
            } else if decode(&bytes).is_some() {
                return Ok(Some(Payload::Image(format, bytes)));
            }
        }
        Ok(None)
    }
}
pub fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    let decoder =
        image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes)).ok()?;
    // Reject hostile dimensions before allocating decoded pixels.
    use image::ImageDecoder;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) * 4 > MAX_PAYLOAD as u64 {
        return None;
    }
    image::DynamicImage::from_decoder(decoder)
        .ok()
        .map(|i| i.into_rgba8())
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_CLOSE {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        if msg == WM_POWERBROADCAST && wp.0 as u32 == PBT_APMSUSPEND {
            let _ = PostMessageW(Some(hwnd), SLEEP, WPARAM(0), LPARAM(0));
        }
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
/// What the listener saw.
#[derive(Debug, PartialEq)]
pub enum Update {
    Copied(Payload),
    Slept,
}
pub struct Listener {
    hwnd: isize,
    thread: Option<thread::JoinHandle<()>>,
    pub updates: mpsc::Receiver<Update>,
}
impl Listener {
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (sender, updates) = mpsc::channel();
        let thread = thread::spawn(move || unsafe {
            let result = (|| -> windows::core::Result<HWND> {
                let instance = GetModuleHandleW(None)?;
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance.into(),
                    lpszClassName: w!("NubiToolsClipboard"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class.lpszClassName,
                    w!(""),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    Some(instance.into()),
                    None,
                )?;
                if let Err(error) = AddClipboardFormatListener(hwnd) {
                    let _ = DestroyWindow(hwnd);
                    return Err(error);
                }
                Ok(hwnd)
            })();
            let hwnd = match result {
                Ok(hwnd) => {
                    let _ = ready_tx.send(Ok(hwnd.0 as isize));
                    hwnd
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                    return;
                }
            };
            if let Ok(Some(payload)) = read(hwnd) {
                let _ = sender.send(Update::Copied(payload));
                wake();
            }
            // A message-only window gets no broadcasts, so it asks for this one. Without it the list only stays.
            let power = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
            let mut message = MSG::default();
            let mut retries = 0;
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == SLEEP {
                    let _ = sender.send(Update::Slept);
                    wake();
                }
                if message.message == WM_CLIPBOARDUPDATE {
                    retries = 5;
                }
                if message.message == WM_CLIPBOARDUPDATE
                    || (message.message == WM_TIMER && message.wParam.0 == 1)
                {
                    let _ = KillTimer(Some(hwnd), 1);
                    match read(hwnd) {
                        Ok(Some(payload)) => {
                            retries = 0;
                            let _ = sender.send(Update::Copied(payload));
                            wake();
                        }
                        Ok(None) => retries = 0,
                        Err(()) if retries > 0 => {
                            retries -= 1;
                            // A source can still own the clipboard when it sends the notification.
                            // Retry only that event, never poll an idle clipboard.
                            SetTimer(Some(hwnd), 1, 20, None);
                        }
                        Err(()) => {}
                    }
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if let Ok(power) = power {
                let _ = UnregisterSuspendResumeNotification(power);
            }
            let _ = RemoveClipboardFormatListener(hwnd);
        });
        let hwnd = ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            hwnd,
            thread: Some(thread),
            updates,
        })
    }
    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd as _)
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0));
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
    fn images_keep_the_format_the_source_placed() {
        assert_eq!(preferred(&[TEXT, DIB, 2, DIBV5]), [DIB, DIBV5, TEXT]);
        assert_eq!(preferred(&[DIBV5, 2, DIB]), [DIBV5, DIB, TEXT]);
        assert_eq!(preferred(&[1, TEXT]), [TEXT]);
    }

    /// Windows' message about sleep, sent by hand. The clipboard is only read.
    #[test]
    fn sleep_empties_the_list_but_keeps_what_is_pinned() {
        let mut history = History::default();
        history.push(Payload::Text("pinned".into()));
        history.entries[0].pinned = true;
        history.push(Payload::Text("password".into()));
        let listener = Listener::start(|| {}).unwrap();
        let send = |event: u32| unsafe { SendMessageW(listener.hwnd(), WM_POWERBROADCAST, Some(WPARAM(event as usize)), Some(LPARAM(0))) };
        send(PBT_APMRESUMEAUTOMATIC);
        send(PBT_APMSUSPEND);
        let wait = std::time::Duration::from_secs(5);
        let slept = std::iter::from_fn(|| listener.updates.recv_timeout(wait).ok()).find(|update| *update == Update::Slept);
        assert!(slept.is_some());
        assert!(!listener.updates.try_iter().any(|update| update == Update::Slept), "waking up clears nothing");
        history.clear();
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].payload, Payload::Text("pinned".into()));
    }

    #[test]
    fn history_caps_and_preserves_pins() {
        let mut history = History::default();
        history.push(Payload::Text("pinned".into()));
        history.entries[0].pinned = true;
        for n in 0..40 {
            history.push(Payload::Text(n.to_string()));
        }
        assert_eq!(history.entries.len(), 25);
        assert!(history.entries.last().unwrap().pinned);
        history.push(Payload::Text("39".into()));
        assert_eq!(history.entries.len(), 25);
        for entry in &mut history.entries {
            entry.pinned = true;
        }
        history.push(Payload::Text("overflow".into()));
        assert_eq!(history.entries[0].payload, Payload::Text("39".into()));
    }
    #[test]
    fn windows_dib_decodes_and_rejects_invalid_data() {
        let mut dib = vec![0u8; 44];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib[40..43].copy_from_slice(&[30, 20, 10]);
        let image = decode(&dib).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert!(decode(&[0; 4]).is_none());
        dib[4..8].copy_from_slice(&100_000i32.to_le_bytes());
        dib[8..12].copy_from_slice(&100_000i32.to_le_bytes());
        assert!(decode(&dib).is_none());
    }
}
