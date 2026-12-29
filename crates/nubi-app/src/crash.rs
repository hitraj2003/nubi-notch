//! Crash reports that ask first. A panic or a fault writes a few facts to `crashes/` in the data folder;
//! the next start asks once whether to report it. Nothing is ever sent from here.
use crate::{host::NativeHost, panel_logic::Panel, PanelData, ParityPanel};
use chrono::TimeZone;
use nubi_core::state::Notice;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    ffi::c_void,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        Mutex, OnceLock,
    },
    time::Duration,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const KEEP: usize = 5;
const MESSAGE_CHARS: usize = 500;

/// What a crash file holds. A panic has a place in the source, a fault a place in the program.
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Facts {
    pub kind: String,
    pub file: String,
    pub line: u32,
    pub message: String,
    pub thread: String,
    pub code: String,
    pub module: String,
    pub offset: String,
    pub version: String,
    pub windows: String,
    pub at_ms: u64,
}

/// The crash the question is about, until the form is filled.
static PENDING: Mutex<Option<Facts>> = Mutex::new(None);

fn folder() -> PathBuf {
    nubi_core::settings::data_dir().join("crashes")
}

#[cfg(test)]
pub fn pend_for_test(facts: Facts) {
    *PENDING.lock().unwrap_or_else(|error| error.into_inner()) = Some(facts);
}

/// Watch for crashes from here on. Call once, on the main thread.
pub fn start() {
    let folder = folder();
    let _ = std::fs::create_dir_all(&folder);
    fault::watch(&folder);
    let windows = windows_version();
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("");
        let (file, line) = info.location().map_or(("", 0), |at| (at.file(), at.line()));
        let at_ms = nubi_core::state::now_ms();
        // Hidden before it is cut, so no half of the folder is left over.
        let message: String = hide(message.lines().next().unwrap_or(""), &profile).chars().take(MESSAGE_CHARS).collect();
        let facts = json!({
            "kind": "panic",
            "file": hide(file, &profile),
            "line": line,
            "message": message,
            "thread": hide(std::thread::current().name().unwrap_or("unnamed"), &profile),
            "version": VERSION,
            "windows": windows,
            "at_ms": at_ms,
        });
        let _ = std::fs::write(folder.join(format!("{at_ms}.json")), facts.to_string());
        previous(info);
    }));
}

/// After the last start: keep the newest files and ask once about a new crash.
pub fn offer(host: &NativeHost) {
    let folder = folder();
    prune(&folder);
    if let Some(facts) = take(&folder) {
        *PENDING.lock().unwrap_or_else(|error| error.into_inner()) = Some(facts);
        crate::notch::notice::ask(
            host,
            Notice {
                id: "crash".into(),
                title: "Nubi closed by itself. Report it?".into(),
                yes: "See the report".into(),
                no: "Not now".into(),
            },
        );
    }
}

/// Our files only, newest first: (time, already asked, path).
fn files(folder: &Path) -> Vec<(u64, bool, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".json")?;
            let (digits, asked) = stem.strip_suffix(".asked").map_or((stem, false), |digits| (digits, true));
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            Some((digits.parse::<u64>().ok()?, asked, entry.path()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
}

fn prune(folder: &Path) {
    for (_, _, path) in files(folder).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(path);
    }
}

/// The newest new crash that reads well. Every new file is marked as asked, so it asks once.
fn take(folder: &Path) -> Option<Facts> {
    let mut newest = None;
    for (at, asked, path) in files(folder) {
        if asked {
            continue;
        }
        if newest.is_none() {
            newest = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Facts>(&bytes).ok())
                .filter(|facts| facts.kind == "panic" || facts.kind == "exception");
        }
        let _ = std::fs::rename(&path, folder.join(format!("{at}.asked.json")));
    }
    newest
}

/// `text` with the profile folder written as %USERPROFILE%: any slashes, doubled ones too, any letter case.
fn hide(text: &str, profile: &str) -> String {
    let slash = |c: char| c == '\\' || c == '/';
    let want: Vec<char> = profile.trim_end_matches(slash).chars().collect();
    if want.len() < 4 {
        return text.into();
    }
    let have: Vec<char> = text.chars().collect();
    let end_of_match = |mut at: usize| {
        for &letter in &want {
            let found = *have.get(at)?;
            if !(slash(letter) && slash(found) || letter.to_lowercase().eq(found.to_lowercase())) {
                return None;
            }
            at += 1;
            while slash(letter) && have.get(at).is_some_and(|c| slash(*c)) {
                at += 1;
            }
        }
        // "bob" is not the start of "bobby".
        (!have.get(at).is_some_and(|c| c.is_alphanumeric())).then_some(at)
    };
    let mut clean = String::with_capacity(text.len());
    let mut at = 0;
    while at < have.len() {
        if let Some(end) = end_of_match(at) {
            clean.push_str("%USERPROFILE%");
            at = end;
        } else {
            clean.push(have[at]);
            at += 1;
        }
    }
    clean
}

fn windows_version() -> String {
    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        pack: [u16; 128],
    }
    windows_link::link!("ntdll.dll" "system" fn RtlGetVersion(version: *mut Version) -> i32);
    let mut version = Version { size: std::mem::size_of::<Version>() as u32, major: 0, minor: 0, build: 0, platform: 0, pack: [0; 128] };
    if unsafe { RtlGetVersion(&mut version) } != 0 {
        return String::new();
    }
    format!("{}.{}.{}", version.major, version.minor, version.build)
}

/// The form's words for a crash. What the person wrote and has not sent stays as it is.
fn fill(report: &mut Map<String, Value>, typed: &str, facts: &Facts) {
    let written = |value: Option<&Value>| value.and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty());
    if !written(report.get("what-happened")) {
        let what = if typed.trim().is_empty() {
            let when = chrono::Local
                .timestamp_millis_opt(facts.at_ms as i64)
                .single()
                .map(|at| at.format(", %-d %B %Y at %H:%M").to_string())
                .unwrap_or_default();
            format!("Nubi closed by itself.\nNubi {}{when}.", facts.version)
        } else {
            typed.into()
        };
        report.insert("what-happened".into(), json!(what));
        report.insert("area".into(), json!("Other"));
        report.insert("frequency".into(), json!("Once"));
        report.insert("provider".into(), json!("Not related to an agent"));
    }
    report.insert("logs".into(), json!(logs(facts)));
}

fn logs(facts: &Facts) -> String {
    let windows = if facts.windows.is_empty() { windows_version() } else { facts.windows.clone() };
    let what = if facts.kind == "panic" {
        format!(
            "Kind: panic\nAt: {}:{}\nMessage: {}\nThread: {}",
            facts.file, facts.line, facts.message, facts.thread
        )
    } else {
        format!("Kind: exception\nCode: {}\nAt: {} + {}", facts.code, facts.module, facts.offset)
    };
    format!("{what}\nNubi: {}\nWindows: {windows}", facts.version)
}

/// "See the report": the About form, filled in to read and change. Its own button sends it.
pub fn open_form(panel: &ParityPanel, state: &Rc<RefCell<Panel>>) {
    panel.set_pane(7);
    panel.invoke_navigate(4);
    let data = panel.global::<PanelData>();
    let facts = PENDING.lock().unwrap_or_else(|error| error.into_inner()).clone();
    if let Some(facts) = &facts {
        fill(&mut state.borrow_mut().report, &data.get_report_text(), facts);
    }
    // Opens the sheet and gathers versions and setup; it keeps what is filled in.
    data.invoke_action("report".into(), "".into());
    state.borrow_mut().sync_report();
    data.set_report_fields(true);
}

/// `--dev --panic` and `--dev --fault`: crash on purpose two seconds after the start.
static ON_PURPOSE: AtomicU8 = AtomicU8::new(0);

pub fn plan(argument: &str) {
    ON_PURPOSE.store(if argument == "--panic" { 1 } else { 2 }, Ordering::Relaxed);
}

/// From the main loop, with the time since the start.
pub fn tick(running: Duration) {
    if ON_PURPOSE.load(Ordering::Relaxed) == 0 || running < Duration::from_secs(2) {
        return;
    }
    match ON_PURPOSE.swap(0, Ordering::Relaxed) {
        1 => panic!("Crash asked for with --panic"),
        _ => fault::cause(),
    }
}

/// Crashes outside Rust. Nothing here may allocate or lock: the program is broken when it runs.
mod fault {
    use super::*;

    #[repr(C)]
    struct Record {
        code: u32,
        flags: u32,
        next: *const c_void,
        address: *const c_void,
    }
    #[repr(C)]
    struct Pointers {
        record: *const Record,
        context: *const c_void,
    }
    type Filter = unsafe extern "system" fn(*const Pointers) -> i32;

    windows_link::link!("kernel32.dll" "system" fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>);
    windows_link::link!("kernel32.dll" "system" fn SetThreadStackGuarantee(bytes: *mut u32) -> i32);
    windows_link::link!("kernel32.dll" "system" fn GetModuleHandleW(name: *const u16) -> *const u8);
    windows_link::link!("kernel32.dll" "system" fn GetSystemTimeAsFileTime(time: *mut u64));
    windows_link::link!("kernel32.dll" "system" fn CreateFileW(path: *const u16, access: u32, share: u32, security: *const c_void, create: u32, flags: u32, template: *const c_void) -> isize);
    windows_link::link!("kernel32.dll" "system" fn WriteFile(file: isize, bytes: *const u8, length: u32, written: *mut u32, overlapped: *const c_void) -> i32);
    windows_link::link!("kernel32.dll" "system" fn CloseHandle(handle: isize) -> i32);

    /// Made at the start; only read afterwards.
    struct Ready {
        folder: Vec<u16>,
        base: usize,
        size: usize,
    }
    static READY: OnceLock<Ready> = OnceLock::new();
    static PREVIOUS: AtomicUsize = AtomicUsize::new(0);
    static TAKEN: AtomicBool = AtomicBool::new(false);
    const PATH: usize = 640;
    const TEXT: usize = 256;
    static mut PATH_SPACE: [u16; PATH] = [0; PATH];
    static mut TEXT_SPACE: [u8; TEXT] = [0; TEXT];

    pub(super) fn watch(folder: &Path) {
        use std::os::windows::ffi::OsStrExt;
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain(['\\' as u16]).collect();
        // Room for the digits, ".json" and the closing zero.
        if folder.len() + 32 > PATH {
            return;
        }
        let base = unsafe { GetModuleHandleW(std::ptr::null()) };
        // SizeOfImage, from the header Windows loaded with the program.
        let size = unsafe {
            let header = base.add(base.add(0x3c).cast::<u32>().read_unaligned() as usize);
            header.add(80).cast::<u32>().read_unaligned() as usize
        };
        if READY.set(Ready { folder, base: base as usize, size }).is_err() {
            return;
        }
        // Room to write the file after a stack overflow.
        let mut guarantee = 64 * 1024;
        unsafe { SetThreadStackGuarantee(&mut guarantee) };
        let previous = unsafe { SetUnhandledExceptionFilter(Some(filter)) };
        PREVIOUS.store(previous.map_or(0, |filter| filter as usize), Ordering::SeqCst);
    }

    struct Line<'a> {
        bytes: &'a mut [u8],
        length: usize,
    }
    impl Line<'_> {
        fn text(&mut self, text: &[u8]) {
            for &byte in text {
                if self.length < self.bytes.len() {
                    self.bytes[self.length] = byte;
                    self.length += 1;
                }
            }
        }
        fn number(&mut self, mut value: u64, radix: u64) {
            let mut digits = [0u8; 20];
            let mut at = digits.len();
            loop {
                at -= 1;
                digits[at] = b"0123456789ABCDEF"[(value % radix) as usize];
                value /= radix;
                if value == 0 {
                    break;
                }
            }
            self.text(&digits[at..]);
        }
    }

    fn write(code: u32, address: usize) {
        let Some(ready) = READY.get() else { return };
        // One writer: the space below is shared.
        if TAKEN.swap(true, Ordering::SeqCst) {
            return;
        }
        let path = unsafe { &mut *std::ptr::addr_of_mut!(PATH_SPACE) };
        let text = unsafe { &mut *std::ptr::addr_of_mut!(TEXT_SPACE) };
        let mut time = 0;
        unsafe { GetSystemTimeAsFileTime(&mut time) };
        // From 100ns steps since 1601 to milliseconds since 1970.
        let at_ms = (time / 10_000).saturating_sub(11_644_473_600_000);

        let mut digits = [0u8; 20];
        let mut name = Line { bytes: &mut digits, length: 0 };
        name.number(at_ms, 10);
        let length = name.length;
        let mut at = ready.folder.len();
        path[..at].copy_from_slice(&ready.folder);
        for &byte in digits[..length].iter().chain(b".json\0") {
            path[at] = u16::from(byte);
            at += 1;
        }

        let inside = address >= ready.base && address - ready.base < ready.size;
        let mut line = Line { bytes: text, length: 0 };
        line.text(b"{\"kind\":\"exception\",\"code\":\"0x");
        line.number(u64::from(code), 16);
        line.text(if inside { b"\",\"module\":\"nubi.exe\",\"offset\":\"0x" } else { b"\",\"module\":\"other\",\"offset\":\"0x" });
        line.number(if inside { (address - ready.base) as u64 } else { 0 }, 16);
        line.text(b"\",\"version\":\"");
        line.text(VERSION.as_bytes());
        line.text(b"\",\"at_ms\":");
        line.number(at_ms, 10);
        line.text(b"}");
        let length = line.length as u32;

        // GENERIC_WRITE, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL.
        let file = unsafe { CreateFileW(path.as_ptr(), 0x4000_0000, 0, std::ptr::null(), 2, 0x80, std::ptr::null()) };
        if file != -1 {
            let mut written = 0;
            unsafe {
                WriteFile(file, text.as_ptr(), length, &mut written, std::ptr::null());
                CloseHandle(file);
            }
        }
    }

    unsafe extern "system" fn filter(pointers: *const Pointers) -> i32 {
        if let Some(record) = unsafe { pointers.as_ref().and_then(|pointers| pointers.record.as_ref()) } {
            write(record.code, record.address as usize);
        }
        let previous = PREVIOUS.load(Ordering::SeqCst);
        if previous != 0 {
            let previous: Filter = unsafe { std::mem::transmute::<usize, Filter>(previous) };
            unsafe { previous(pointers) };
        }
        0 // EXCEPTION_CONTINUE_SEARCH: Windows ends the program as it would have.
    }

    /// A write to address 0, as a real fault. Rust's own checks would stop a plain pointer write first.
    pub(super) fn cause() {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::asm!("mov dword ptr [{0}], 1", in(reg) 0usize);
        }
        #[cfg(not(target_arch = "x86_64"))]
        std::process::abort();
    }
}

#[cfg(test)]
#[path = "crash_tests.rs"]
mod tests;
