//! A terminal on this PC, for the phone. One for each phone: PowerShell as the person, without a window.
//!
//! Three threads per terminal: one reads what it writes, one sends that to the phone, one waits for its end and cleans up.
use super::permitted;
use crate::host::NativeHost;
use nubi_core::host::{with, Host};
use screen::Screen;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, SetConsoleCtrlHandler, COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

mod screen;

pub const ACTIONS: &[&str] = &["term-open", "term-close", "term-type", "term-key"];
pub const SLOW: &[&str] = &[];

const MAX_CHARS: usize = 4000;
/// Text for the phone is collected this long.
const BATCH: Duration = Duration::from_millis(50);
/// After this long without anything new, a line counts as drawn to its end.
const QUIET: Duration = Duration::from_millis(400);
const MAX_MESSAGE: usize = 32 * 1024;
const CLOSED: &str = "The terminal is closed. Open it again.";

/// The open ones, by phone.
pub type Terminals = HashMap<String, Arc<Terminal>>;

/// The switch was asked before. The text is for "What it did today".
pub fn act(host: &NativeHost, phone: &str, action: &Value) -> Result<(Value, Option<String>), String> {
    let done = match action["do"].as_str().unwrap_or_default() {
        "term-open" => open_for(host, phone)?.then(|| "Opened a terminal".into()),
        "term-close" => {
            gone(host, phone);
            None
        }
        "term-type" => {
            let text = line(action["text"].as_str())?;
            write(host, phone, &format!("{text}\r"))?;
            ran(text)
        }
        _ => {
            write(host, phone, key(action["key"].as_str())?)?;
            None
        }
    };
    Ok((Value::Null, done))
}

/// The line of this phone ended, or it was removed.
pub fn gone(host: &NativeHost, phone: &str) {
    let open = host.phone.status().terminals.remove(phone);
    if let Some(terminal) = open {
        terminal.close();
        host.emit_state();
    }
}

/// The switch was turned off, or "Close" was pressed on the PC.
pub fn close_all(host: &NativeHost) {
    let open = std::mem::take(&mut host.phone.status().terminals);
    open.values().for_each(|terminal| terminal.close());
    host.emit_state();
}

/// A phone has a terminal open: the Phone page says so and can close it.
pub fn open(host: &NativeHost) -> bool {
    !host.phone.status().terminals.is_empty()
}

/// One line. A control character could press a key, and a line break would run something of its own.
fn line(text: Option<&str>) -> Result<&str, String> {
    let text = text.ok_or("Type a command")?;
    if text.chars().any(char::is_control) {
        return Err("Send one line without special keys".into());
    }
    if text.chars().count() > MAX_CHARS {
        return Err(format!("This is too long. Keep it under {MAX_CHARS} characters."));
    }
    Ok(text)
}

fn key(name: Option<&str>) -> Result<&'static str, String> {
    match name {
        Some("esc") => Ok("\u{1b}"),
        Some("tab") => Ok("\t"),
        Some("ctrl-c") => Ok("\u{3}"),
        _ => Err("This key does not work here".into()),
    }
}

/// For "What it did today". Never the text: it is kept on disk, and a line can be a password.
fn ran(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| "Ran a command in the terminal".into())
}

/// The switch is asked again right before: it can be turned off at any time.
fn write(host: &NativeHost, phone: &str, text: &str) -> Result<(), String> {
    let terminal = host.phone.status().terminals.get(phone).cloned().ok_or(CLOSED)?;
    if let Err(off) = with(host, |state| permitted(&state.settings.phone_can, "term-type")) {
        close_all(host);
        return Err(off);
    }
    terminal.write(text)
}

/// True when it was not open yet.
fn open_for(host: &NativeHost, phone: &str) -> Result<bool, String> {
    if host.phone.status().terminals.contains_key(phone) {
        return Ok(false);
    }
    allowed_as(elevated())?;
    let server = host.phone.server().ok_or("The phone connection is off")?;
    let folder = dirs::home_dir().ok_or("Your user folder was not found")?;
    let (line, id) = (server.clone(), phone.to_string());
    let send = move |text: &str| line.push(&id, json!({ "term": { "text": text } }));
    let (ended, id) = (host.clone(), phone.to_string());
    let terminal = Terminal::start(&folder, "-NoLogo", send, move |this| {
        // Another one may be open by now.
        let mut status = ended.phone.status();
        if status.terminals.get(&id).is_some_and(|open| Arc::ptr_eq(open, this)) {
            status.terminals.remove(&id);
        }
        drop(status);
        ended.emit_state();
    })?;
    let old = host.phone.status().terminals.insert(phone.into(), terminal.clone());
    if let Some(old) = old {
        old.close();
    }
    // Turned off, or the phone left, while it opened: whoever closes the open ones did not see this one.
    let off = with(host, |state| permitted(&state.settings.phone_can, "term-open"));
    if off.is_err() || !server.online(phone) || terminal.closed() {
        gone(host, phone);
        off?;
        return Err(CLOSED.into());
    }
    host.emit_state();
    Ok(true)
}

fn allowed_as(elevated: bool) -> Result<(), String> {
    if elevated {
        return Err("Nubi runs as administrator, so it opens no terminal for a phone. Start Nubi normally.".into());
    }
    Ok(())
}

/// Nubi runs with administrator rights. Not known counts as yes.
fn elevated() -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return true;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 1 };
        let mut size = 0;
        let read = GetTokenInformation(token.as_raw_handle(), TokenElevation, (&raw mut elevation).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut size);
        read == 0 || elevation.TokenIsElevated != 0
    }
}

/// The console without a window. Closing it waits until its last text was read.
struct Console(HPCON);
impl Drop for Console {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.0) };
    }
}

pub struct Terminal {
    input: Mutex<File>,
    /// Everything that was started in it. Windows ends all of it when Nubi ends, however that happens.
    job: OwnedHandle,
    closed: AtomicBool,
}

impl Terminal {
    /// `send` gives the phone some text; false: it is gone. `ended` runs once, when the shell is no more.
    fn start(folder: &std::path::Path, options: &str, send: impl Fn(&str) -> bool + Send + 'static, ended: impl FnOnce(&Arc<Self>) + Send + 'static) -> Result<Arc<Self>, String> {
        let failed = |error: std::io::Error| format!("The terminal did not open: {error}");
        let last = || failed(std::io::Error::last_os_error());
        let (from_phone, input) = std::io::pipe().map_err(failed)?;
        let (output, to_phone) = std::io::pipe().map_err(failed)?;
        let job = new_job().ok_or_else(last)?;
        let mut console: HPCON = 0;
        let size = COORD { X: screen::COLUMNS as i16, Y: screen::ROWS as i16 };
        let result = unsafe { CreatePseudoConsole(size, from_phone.as_raw_handle(), to_phone.as_raw_handle(), 0, &mut console) };
        if result < 0 {
            return Err(failed(std::io::Error::from_raw_os_error(result)));
        }
        let console = Console(console);
        // The console has its own; with these left open the reading would never end.
        drop((from_phone, to_phone));
        let mut output = File::from(OwnedHandle::from(output));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let terminal = Arc::new(Self { input: Mutex::new(OwnedHandle::from(input).into()), job, closed: AtomicBool::new(false) });
        let this = terminal.clone();
        // It reads before anything can fail: closing the console waits for a reader.
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(size @ 1..) = output.read(&mut buffer) {
                this.pass_on(&tx, buffer[..size].to_vec());
            }
        });
        let process = match launch(&console, &terminal.job, folder, options) {
            Ok(process) => process,
            Err(error) => {
                drop(console);
                return Err(failed(error));
            }
        };
        let this = terminal.clone();
        let sender = std::thread::spawn(move || this.send_all(&rx, send));
        let this = terminal.clone();
        std::thread::spawn(move || {
            unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
            // Also what the shell left behind.
            unsafe { TerminateJobObject(this.job.as_raw_handle(), 1) };
            drop(console);
            _ = sender.join();
            this.closed.store(true, Ordering::Release);
            ended(&this);
        });
        Ok(terminal)
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Ends the shell and everything it started. The thread that waits for it cleans up.
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
    }

    fn write(&self, text: &str) -> Result<(), String> {
        if self.closed() {
            return Err(CLOSED.into());
        }
        self.input.lock().unwrap_or_else(|error| error.into_inner()).write_all(text.as_bytes()).map_err(|_| CLOSED.into())
    }

    /// Waits while the phone is slow, so a program that writes without end waits too. After closing nothing is kept.
    fn pass_on(&self, tx: &SyncSender<Vec<u8>>, mut bytes: Vec<u8>) {
        while !self.closed() {
            match tx.try_send(bytes) {
                Err(TrySendError::Full(back)) => bytes = back,
                _ => return,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn send_all(&self, rx: &Receiver<Vec<u8>>, send: impl Fn(&str) -> bool) {
        let mut screen = Screen::new();
        let send = |text: String| {
            for piece in pieces(&text) {
                if self.closed() {
                    return;
                }
                if !send(piece) {
                    self.close();
                }
            }
        };
        let mut settled = true;
        loop {
            let first = if settled { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { rx.recv_timeout(QUIET) };
            match first {
                Ok(bytes) => {
                    screen.feed(&bytes);
                    let until = Instant::now() + BATCH;
                    while let Ok(bytes) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        screen.feed(&bytes);
                        if Instant::now() >= until {
                            break;
                        }
                    }
                    let reply = screen.reply();
                    if !reply.is_empty() {
                        _ = self.write(&reply);
                    }
                    send(screen.take(false));
                    settled = false;
                }
                Err(RecvTimeoutError::Timeout) => {
                    send(screen.take(true));
                    settled = true;
                }
                Err(RecvTimeoutError::Disconnected) => return send(screen.end() + "The terminal has ended.\n"),
            }
        }
    }
}

/// Messages of at most `MAX_MESSAGE`, cut between letters.
fn pieces(mut text: &str) -> Vec<&str> {
    let mut all = vec![];
    while !text.is_empty() {
        let (piece, rest) = text.split_at(text.floor_char_boundary(MAX_MESSAGE));
        all.push(piece);
        text = rest;
    }
    all
}

fn new_job() -> Option<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32);
        (set != 0).then_some(job)
    }
}

/// PowerShell in this console. It runs only after it is in the job, so nothing it starts can be outside.
fn launch(console: &Console, job: &OwnedHandle, folder: &std::path::Path, options: &str) -> std::io::Result<OwnedHandle> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let system = std::env::var_os("SystemRoot").ok_or(std::io::ErrorKind::NotFound)?;
    let program = std::path::Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = wide(format!("powershell.exe {options}").as_ref());
    let (program, folder) = (wide(program.as_os_str()), wide(folder.as_os_str()));
    let last = std::io::Error::last_os_error;
    unsafe {
        // Whoever started Nubi can have turned Ctrl C off, and everything started here would inherit that.
        SetConsoleCtrlHandler(None, 0);
        let mut size = 0;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let mut start: STARTUPINFOEXW = std::mem::zeroed();
        start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Without this it could write to the output of Nubi instead of its console.
        start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        start.lpAttributeList = list.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(start.lpAttributeList, 1, 0, &mut size) == 0 {
            return Err(last());
        }
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        let made = UpdateProcThreadAttribute(start.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, console.0 as *const _, size_of::<HPCON>(), std::ptr::null_mut(), std::ptr::null()) != 0
            && CreateProcessW(program.as_ptr(), command.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT, std::ptr::null(), folder.as_ptr(), &start.StartupInfo, &mut process) != 0;
        let error = last();
        DeleteProcThreadAttributeList(start.lpAttributeList);
        if !made {
            return Err(error);
        }
        let (thread, process) = (OwnedHandle::from_raw_handle(process.hThread), OwnedHandle::from_raw_handle(process.hProcess));
        if AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) == 0 || ResumeThread(thread.as_raw_handle()) == u32::MAX {
            let error = last();
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(error);
        }
        Ok(process)
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
