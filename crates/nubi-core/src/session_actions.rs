//! Actions bound to a native agent process, never its terminal host.
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
/// After the arguments of `--type-session`: press Esc and nothing else.
const ESCAPE: &str = "escape";

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub pid: u32,
    pub born: u64,
    pub provider: String,
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn identity(pid: u32) -> Result<(Process, u64), String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return Err("The session process is unavailable.".into());
        }
        let h = Process(h);
        let mut created: FILETIME = std::mem::zeroed();
        let mut other: [FILETIME; 3] = std::mem::zeroed();
        let mut code = 0;
        if GetProcessTimes(
            h.0,
            &mut created,
            &mut other[0],
            &mut other[1],
            &mut other[2],
        ) == 0
            || GetExitCodeProcess(h.0, &mut code) == 0
            || code != 259
        {
            return Err("The session process has exited.".into());
        }
        let born = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Ok((h, born))
    }
}

fn matches_agent(provider: &str, image: &str) -> bool {
    let name = image.rsplit(['\\', '/']).next().unwrap_or("");
    let name = name.to_ascii_lowercase();
    // An update renames the program of a running session: "claude.exe.old.1798085140769.19056".
    let name = name.split_once(".old.").map_or(name.as_str(), |(before, _)| before);
    matches!((provider, name), ("claude", "claude.exe") | ("codex", "codex.exe"))
}

pub fn find_target(provider: &str, pids: &[u32]) -> Option<Target> {
    pids.iter().find_map(|&pid| {
        if !matches_agent(provider, &crate::winutil::process_image(pid)?) {
            return None;
        }
        let (_, born) = identity(pid).ok()?;
        Some(Target {
            pid,
            born,
            provider: provider.into(),
        })
    })
}

/// The id of a Claude background session. It has no window of its own: `claude attach <id>` shows it.
pub fn background_job(session_id: &str) -> Option<String> {
    let home = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from).or_else(|| Some(dirs::home_dir()?.join(".claude")))?;
    job_in(&home.join("sessions"), session_id)
}

fn job_in(sessions: &std::path::Path, session_id: &str) -> Option<String> {
    std::fs::read_dir(sessions).ok()?.flatten().find_map(|file| {
        let path = file.path();
        if path.extension().is_none_or(|kind| kind != "json") {
            return None;
        }
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let job = value["jobId"].as_str()?;
        // It becomes part of a command line.
        let safe = !job.is_empty() && job.len() <= 64 && job.chars().all(|letter| letter.is_ascii_alphanumeric());
        (safe && value["kind"] == "bg" && value["sessionId"] == session_id).then(|| job.to_owned())
    })
}

/// Prints the window that shows a session's console. Runs as a helper, because a process has one console.
pub fn window_helper(args: &[String]) -> Result<(), String> {
    use std::os::windows::io::{AsHandle, OwnedHandle};
    use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole};
    let target = target_from(args)?;
    // Attaching to a console can replace the output handle.
    let out: OwnedHandle = std::io::stdout().as_handle().try_clone_to_owned().map_err(|e| e.to_string())?;
    let _process = target.verify()?;
    unsafe {
        FreeConsole();
        if AttachConsole(target.pid) == 0 {
            return Err("Cannot attach to the session console".into());
        }
    }
    use std::io::Write;
    write!(std::fs::File::from(out), "{}", crate::winutil::console_window()).map_err(|e| e.to_string())
}

fn target_from(args: &[String]) -> Result<Target, String> {
    Ok(Target {
        pid: args.get(2).and_then(|s| s.parse().ok()).ok_or("Missing process ID")?,
        born: args.get(3).and_then(|s| s.parse().ok()).ok_or("Missing process identity")?,
        provider: args.get(4).cloned().ok_or("Missing provider")?,
    })
}

impl Target {
    pub fn alive(&self) -> bool {
        self.verify().is_ok()
    }

    /// The window that shows this session's terminal, or 0. Exact, even when one program owns several windows.
    pub fn window(&self) -> u64 {
        std::env::current_exe().map_or(0, |helper| self.window_with(&helper))
    }

    fn window_with(&self, helper: &std::path::Path) -> u64 {
        use std::io::Read;
        let child = Command::new(helper)
            .args(["--find-window", &self.pid.to_string(), &self.born.to_string(), &self.provider])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return 0 };
        // A click waits for this.
        for _ in 0..100 {
            if let Ok(Some(_)) = child.try_wait() {
                let mut text = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut text);
                }
                return text.trim().parse().unwrap_or(0);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = child.kill();
        0
    }
    pub fn available(&self) -> bool {
        self.verify().is_ok()
    }

    fn verify(&self) -> Result<Process, String> {
        let (h, born) = identity(self.pid)?;
        let image = crate::winutil::process_image(self.pid)
            .ok_or("Cannot identify the session process.")?;
        if born != self.born || !matches_agent(&self.provider, &image) {
            return Err(
                "The original session has ended. Start a new session to use this action.".into(),
            );
        }
        Ok(h)
    }

    pub fn close(&self) -> Result<(), String> {
        // Keep the verified process handle open while taskkill targets its tree.
        let _process = self.verify()?;
        let output = Command::new(system_exe("taskkill.exe")?)
            .args(["/PID", &self.pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("Could not close this session. {detail}"));
        }
        Ok(())
    }

    pub fn compact(&self) -> Result<(), String> {
        self.type_text("/compact")
    }

    /// Types into the agent's own console and presses Enter. A helper process does it: attaching to a
    /// console is per process, and Nubi may have one of its own.
    pub fn type_text(&self, text: &str) -> Result<(), String> {
        self.type_with(&std::env::current_exe().map_err(|e| e.to_string())?, text, None)
    }

    /// Presses Esc in the agent's own console and types nothing. That interrupts what it does and leaves it open.
    pub fn interrupt(&self) -> Result<(), String> {
        self.type_with(&std::env::current_exe().map_err(|e| e.to_string())?, "", Some(ESCAPE))
    }

    fn type_with(&self, helper: &std::path::Path, text: &str, mode: Option<&str>) -> Result<(), String> {
        use std::io::Write;
        let _process = self.verify()?;
        let mut child = Command::new(helper)
            .args([
                "--type-session",
                &self.pid.to_string(),
                &self.born.to_string(),
                &self.provider,
            ])
            .args(mode)
            .creation_flags(CREATE_NO_WINDOW)
            // Not an argument: other programs can read those.
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text.as_bytes());
        }
        for _ in 0..100 {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return if status.success() {
                    Ok(())
                } else {
                    Err("Nubi could not type into this terminal. Open it and type there.".into())
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        Err("The terminal did not respond.".into())
    }
}

fn system_exe(name: &str) -> Result<std::path::PathBuf, String> {
    Ok(std::path::PathBuf::from(
        std::env::var_os("SystemRoot").ok_or("Windows directory is unavailable.")?,
    )
    .join("System32")
    .join(name))
}

pub fn new_terminal(cwd: &str) -> Result<(), String> {
    open_terminal(cwd, None)
}

/// Opens a terminal in `cwd`; `run` is a CLI name started inside PowerShell so npm shims resolve.
pub fn open_terminal(cwd: &str, run: Option<&str>) -> Result<(), String> {
    let mut ps: Vec<&str> = vec!["-NoLogo", "-NoExit"];
    if let Some(cli) = run {
        ps.extend(["-Command", cli]);
    }
    let path = std::path::Path::new(cwd);
    if !path.is_absolute() || !path.is_dir() {
        return Err("The folder is no longer available.".into());
    }
    // Argument arrays preserve spaces and shell metacharacters in the directory.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let wt = std::path::PathBuf::from(local).join("Microsoft/WindowsApps/wt.exe");
        if wt.is_file()
            && Command::new(wt)
                .args(["-w", "new", "-d", cwd])
                .args(if run.is_some() {
                    vec!["powershell.exe"]
                } else {
                    vec![]
                })
                .args(if run.is_some() { ps.clone() } else { vec![] })
                .current_dir(path)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .is_ok()
        {
            return Ok(());
        }
    }
    // A visible window is intentional: the user explicitly requested a new terminal.
    Command::new(system_exe("WindowsPowerShell/v1.0/powershell.exe")?)
        .args(&ps)
        .current_dir(path)
        .creation_flags(0x00000010)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// A short-lived process attaches to exactly one console. No foreground keystrokes.
pub fn type_helper(args: &[String]) -> Result<(), String> {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{
        AttachConsole, FreeConsole, GetConsoleProcessList, WriteConsoleInputW,
    };
    let target = target_from(args)?;
    let escape = args.get(5).is_some_and(|mode| mode == ESCAPE);
    let mut text = String::new();
    std::io::stdin().take(64 * 1024).read_to_string(&mut text).map_err(|e| e.to_string())?;
    if !escape && text.trim().is_empty() {
        return Err("Nothing to type".into());
    }
    let _process = target.verify()?;
    unsafe {
        FreeConsole();
        if AttachConsole(target.pid) == 0 {
            return Err("Cannot attach to the session console".into());
        }
    }
    let mut pids = vec![0u32; 256];
    let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) } as usize;
    if count == 0 || count > pids.len() {
        return Err("Cannot identify the console clients".into());
    }
    if pids[..count].iter().any(|&pid| {
        pid != target.pid
            && crate::winutil::process_image(pid)
                .map(|image| matches_agent("claude", &image) || matches_agent("codex", &image))
                .unwrap_or(false)
    }) {
        return Err("Several agents share this console".into());
    }
    let input = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONIN$")
        .map_err(|e| e.to_string())?;
    let send = |text: &str| {
        let records = key_records(text);
        let mut written = 0;
        let ok = unsafe {
            WriteConsoleInputW(
                input.as_raw_handle() as HANDLE,
                records.as_ptr(),
                records.len() as u32,
                &mut written,
            )
        };
        if ok == 0 || written != records.len() as u32 { Err("Console input failed".to_string()) } else { Ok(()) }
    };
    if escape {
        return send("\u{1b}");
    }
    send(&typed(&text))?;
    // Agents take a fast burst for a paste, and Enter inside a paste is a line break. Enter comes later.
    std::thread::sleep(std::time::Duration::from_millis(300));
    send("\r")
}

/// What to type for a text. Enter on an open list of files or commands would pick from the list,
/// so a text that ends in one gets a space, which closes it.
fn typed(text: &str) -> String {
    let text: String = text.replace("\r\n", "\n").chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    let text = text.trim();
    let open = text.rsplit(char::is_whitespace).next().is_some_and(|word| word.starts_with('@') || (word.starts_with('/') && word.len() < text.len()));
    if open { format!("{text} ") } else { text.into() }
}

fn key_records(text: &str) -> Vec<windows_sys::Win32::System::Console::INPUT_RECORD> {
    use windows_sys::Win32::System::Console::{
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, LEFT_CTRL_PRESSED,
    };
    text.encode_utf16()
        .flat_map(|c| {
            [1, 0].map(|down| INPUT_RECORD {
                EventType: KEY_EVENT as u16,
                Event: INPUT_RECORD_0 {
                    KeyEvent: KEY_EVENT_RECORD {
                        bKeyDown: down,
                        wRepeatCount: 1,
                        // Ctrl+J is a line break in both agents.
                        wVirtualKeyCode: match c {
                            13 => 13,
                            27 => 27,
                            10 => u16::from(b'J'),
                            _ => 0,
                        },
                        wVirtualScanCode: 0,
                        uChar: KEY_EVENT_RECORD_0 { UnicodeChar: c },
                        dwControlKeyState: if c == 10 { LEFT_CTRL_PRESSED } else { 0 },
                    },
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_native_provider_processes_match() {
        for provider in ["claude", "codex"] {
            assert!(matches_agent(
                provider,
                &format!("C:\\Program Files\\{provider}.exe")
            ));
            for image in [
                "node.exe",
                "powershell.exe",
                "WindowsTerminal.exe",
                "Code.exe",
                "nubi.exe",
                "codex-helper.exe",
            ] {
                assert!(!matches_agent(provider, image));
            }
        }
        assert!(!matches_agent("claude", "codex.exe"));
        assert!(!matches_agent("codex", "claude.exe"));
        assert!(!matches_agent("other", "other.exe"));
    }
    #[test]
    fn rejects_unrelated_live_process() {
        let pid = std::process::id();
        let (_, born) = identity(pid).unwrap();
        assert!(Target {
            pid,
            born,
            provider: "codex".into()
        }
        .verify()
        .is_err());
        assert!(find_target("claude", &[pid]).is_none());
    }
    #[test]
    fn text_is_typed_without_control_keys() {
        assert_eq!(typed(" a\r\nb\u{1b}[A\t\u{3} \n"), "a\nb[A");
        assert_eq!(typed("look at @src/a.rs"), "look at @src/a.rs ");
        assert_eq!(typed("/compact"), "/compact");
        let records = key_records("/compact\r");
        let text: String = records
            .iter()
            .step_by(2)
            .map(|r| unsafe { char::from_u32(r.Event.KeyEvent.uChar.UnicodeChar as u32).unwrap() })
            .collect();
        assert_eq!(text, "/compact\r");
        assert_eq!(records.len(), 18);
    }

    #[test]
    #[ignore = "subprocess fixture, launched only by typed_into_a_console"]
    fn type_fixture() {
        if let Ok(target) = std::env::var("NUBI_TEST_TYPE_FIXTURE") {
            let args: Vec<String> = target.split(' ').map(Into::into).collect();
            type_helper(&args).unwrap();
        }
    }

    /// Reads its console the way the agents do: raw, as a stream of characters.
    #[test]
    #[ignore = "subprocess fixture, launched only by typed_into_a_console"]
    fn console_fixture() {
        use windows_sys::Win32::System::Console::{ReadConsoleW, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_INPUT};
        use std::os::windows::io::AsRawHandle;
        let Some(out) = std::env::var_os("NUBI_TEST_CONSOLE_FIXTURE") else { return };
        let input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$").unwrap();
        let handle = input.as_raw_handle() as HANDLE;
        assert_ne!(unsafe { SetConsoleMode(handle, ENABLE_VIRTUAL_TERMINAL_INPUT) }, 0);
        std::fs::write(&out, "ready").unwrap();
        let mut reads: Vec<String> = vec![];
        while !reads.iter().any(|read| read.contains(['\r', '\u{1b}'])) {
            let mut buffer = [0u16; 512];
            let mut count = 0;
            unsafe { ReadConsoleW(handle, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count, std::ptr::null()) };
            reads.push(String::from_utf16_lossy(&buffer[..count as usize]));
        }
        std::fs::write(&out, serde_json::to_string(&reads).unwrap()).unwrap();
    }

    #[test]
    fn a_reply_reaches_the_agents_own_console() {
        let reads = typed_into_a_console("type", "", "Fix the café test 日本 👍\nthen push");
        assert_eq!(reads.concat(), "Fix the café test 日本 👍\nthen push\r");
        assert_eq!(reads.last().map(String::as_str), Some("\r"), "Enter arrives on its own: {reads:?}");
    }

    #[test]
    fn stopping_presses_escape_and_types_nothing() {
        assert_eq!(typed_into_a_console("stop", " escape", "not typed"), ["\u{1b}"]);
    }

    fn typed_into_a_console(name: &str, mode: &str, input: &str) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("nubi-{name}-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, out) = (dir.join("claude.exe"), dir.join("typed.txt"));
        let me = std::env::current_exe().unwrap();
        std::fs::copy(&me, &exe).unwrap();
        // CREATE_NO_WINDOW gives the child a console of its own, without a window.
        let fixture = |exe: &std::path::Path, name: &str| {
            let mut command = Command::new(exe);
            command.args(["--ignored", "--exact", &format!("session_actions::tests::{name}")]).creation_flags(CREATE_NO_WINDOW).stdout(Stdio::null()).stderr(Stdio::null());
            command
        };
        let mut agent = fixture(&exe, "console_fixture").env("NUBI_TEST_CONSOLE_FIXTURE", &out).spawn().unwrap();
        let wait = |wanted: &dyn Fn(&str) -> bool| {
            for _ in 0..100 {
                if let Some(text) = std::fs::read_to_string(&out).ok().filter(|text| wanted(text)) {
                    return text;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            String::new()
        };
        assert_eq!(wait(&|text| text == "ready"), "ready");
        let target = find_target("claude", &[agent.id()]).expect("Fixture must be identifiable");
        let mut helper = fixture(&me, "type_fixture")
            .env("NUBI_TEST_TYPE_FIXTURE", format!("nubi --type-session {} {} claude{mode}", target.pid, target.born))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        helper.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let typed = helper.wait().unwrap();
        let text = wait(&|text| text.starts_with('['));
        let _ = agent.kill();
        agent.wait().unwrap();
        assert!(typed.success());
        std::fs::remove_file(&exe).unwrap();
        std::fs::remove_file(&out).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        serde_json::from_str(&text).expect("The fixture must see the text")
    }

    #[test]
    #[ignore = "subprocess fixture, launched only by closes_only_the_bound_process"]
    fn agent_fixture() {
        if std::env::var_os("NUBI_TEST_AGENT_FIXTURE").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    #[test]
    fn closes_only_the_bound_process() {
        let dir = std::env::temp_dir().join(format!("nubi-agent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("codex.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut child = Command::new(&exe)
            .args([
                "--ignored",
                "--exact",
                "session_actions::tests::agent_fixture",
            ])
            .env("NUBI_TEST_AGENT_FIXTURE", "1")
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let target = find_target("codex", &[child.id()]).expect("Fixture must be identifiable");
        assert!(find_target("claude", &[child.id()]).is_none());
        let stale = Target {
            born: target.born + 1,
            ..target.clone()
        };
        assert!(stale.close().is_err());
        assert!(
            child.try_wait().unwrap().is_none(),
            "Stale identity must not kill a live process"
        );
        let result = target.close();
        if result.is_err() {
            let _ = child.kill();
        }
        child.wait().unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert!(!target.available());
        // Remove only the two explicitly created test artifacts.
        std::fs::remove_file(&exe).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_background_session_is_known_by_its_file() {
        let folder = std::env::temp_dir().join(format!("nubi-jobs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        write("1.json", r#"{"sessionId":"a","kind":"bg","jobId":"392b9bed"}"#);
        write("2.json", r#"{"sessionId":"b","kind":"interactive"}"#);
        write("3.json", r#"{"sessionId":"c","kind":"bg","jobId":"x; calc"}"#);
        write("4.key", "no");
        assert_eq!(job_in(&folder, "a").as_deref(), Some("392b9bed"));
        for other in ["b", "c", "d"] {
            assert_eq!(job_in(&folder, other), None, "{other}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_session_is_known_after_an_update_renamed_its_program() {
        for (provider, image, known) in [
            ("claude", r"C:\x\claude.exe", true),
            ("claude", r"C:\x\Claude.exe.old.1798085140769.19056", true),
            ("claude", r"C:\x\codex.exe", false),
            ("claude", r"C:\x\claude.exe.txt", false),
            ("codex", r"C:\x\codex.exe", true),
        ] {
            assert_eq!(matches_agent(provider, image), known, "{image}");
        }
    }
}
