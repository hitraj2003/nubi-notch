use super::*;
use nubi_core::settings::{PhoneCan, Settings};

fn host(terminal: bool) -> NativeHost {
    NativeHost::from_settings(Settings { phone_can: PhoneCan { terminal, ..Default::default() }, ..Default::default() }).0
}

struct Real {
    terminal: Arc<Terminal>,
    text: Arc<Mutex<String>>,
    ended: Arc<AtomicBool>,
}

impl Real {
    fn new() -> Self {
        let (text, ended) = (Arc::new(Mutex::new(String::new())), Arc::new(AtomicBool::new(false)));
        let (seen, over) = (text.clone(), ended.clone());
        let send = move |piece: &str| {
            seen.lock().unwrap().push_str(piece);
            true
        };
        let terminal = Terminal::start(&std::env::temp_dir(), "-NoLogo -NoProfile", send, move |_| over.store(true, Ordering::Release)).unwrap();
        Self { terminal, text, ended }
    }
    fn wait(&self, what: &str, done: impl Fn(&str) -> bool) -> String {
        for _ in 0..600 {
            let text = self.text.lock().unwrap().clone();
            if done(&text) {
                return text;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.terminal.close();
        panic!("{what}: {:?}", self.text.lock().unwrap());
    }
    fn running(&self) -> u32 {
        use windows_sys::Win32::System::JobObjects::{JobObjectBasicAccountingInformation, QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION};
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        unsafe { QueryInformationJobObject(self.terminal.job.as_raw_handle(), JobObjectBasicAccountingInformation, (&raw mut info).cast(), size_of_val(&info) as u32, std::ptr::null_mut()) };
        info.ActiveProcesses
    }
}

#[test]
fn only_one_plain_line_is_typed() {
    assert_eq!(line(Some("dir 日本")), Ok("dir 日本"));
    assert_eq!(line(Some("")), Ok(""));
    assert!(line(Some(&"é".repeat(4000))).is_ok());
    for wrong in [None, Some("a\rb"), Some("a\nb"), Some("a\tb"), Some("\u{1b}[A"), Some("\u{3}"), Some("\u{9b}A"), Some(&*"x".repeat(4001))] {
        assert!(line(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn only_three_keys_are_pressed() {
    assert_eq!(["esc", "tab", "ctrl-c"].map(|name| key(Some(name)).unwrap()), ["\u{1b}", "\t", "\u{3}"]);
    for wrong in [None, Some("enter"), Some("ctrl-z"), Some("")] {
        assert!(key(wrong).is_err());
    }
}

#[test]
fn a_command_is_noted_shortly() {
    assert_eq!(ran("my password").as_deref(), Some("Ran a command in the terminal"));
    assert_eq!(ran("  "), None);
}

#[test]
fn a_long_text_is_cut_between_letters() {
    let text = "日".repeat(MAX_MESSAGE);
    let all = pieces(&text);
    assert!(all.iter().all(|piece| piece.len() <= MAX_MESSAGE) && all.concat() == text);
    assert!(pieces("").is_empty());
}

#[test]
fn never_as_administrator() {
    assert!(allowed_as(true).unwrap_err().contains("administrator") && allowed_as(false).is_ok());
}

#[test]
fn without_a_terminal_or_a_line_everything_is_refused() {
    let host = host(true);
    for action in [json!({ "do": "term-type", "text": "dir" }), json!({ "do": "term-key", "key": "esc" }), json!({ "do": "term-open" })] {
        assert!(act(&host, "phone", &action).is_err(), "{action}");
    }
    assert!(act(&host, "phone", &json!({ "do": "term-close" })).is_ok() && !open(&host));
}

#[test]
fn a_real_terminal_runs_a_command_and_shows_it_once() {
    let real = Real::new();
    real.wait("prompt", |text| text.trim_end().ends_with('>'));
    real.terminal.write("echo ('nu' + 'bi é')\r").unwrap();
    let text = real.wait("answer", |text| text.contains("\nnubi é\n") && text.trim_end().ends_with('>'));
    assert_eq!((text.matches("nubi é").count(), text.matches("'nu'").count()), (1, 1), "{text:?}");
    assert!(!text.chars().any(|c| c.is_control() && c != '\n'), "{text:?}");
    // Ctrl C ends a program, not the shell.
    real.terminal.write("ping -n 60 127.0.0.1\r").unwrap();
    real.wait("ping", |text| text.matches("127.0.0.1").count() > 2);
    assert!(real.running() >= 2);
    real.terminal.write(key(Some("ctrl-c")).unwrap()).unwrap();
    for _ in 0..100 {
        if real.running() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(real.running(), 1);
    // What is typed before the shell asks again is lost.
    real.wait("prompt after Ctrl C", |text| text.contains("Control-C") && text.trim_end().ends_with('>'));
    // The shell ends by itself.
    real.terminal.write("exit\r").unwrap();
    real.wait("end", |text| text.ends_with("The terminal has ended.\n") && real.ended.load(Ordering::Acquire));
    assert!(real.terminal.write("dir\r").is_err());
}

#[test]
fn closing_ends_everything_in_it() {
    let real = Real::new();
    real.wait("prompt", |text| text.trim_end().ends_with('>'));
    real.terminal.write("cmd /c ping -n 60 127.0.0.1\r").unwrap();
    real.wait("ping", |text| text.matches("127.0.0.1").count() > 2);
    assert!(real.running() >= 3);
    real.terminal.close();
    for _ in 0..100 {
        if real.ended.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(real.ended.load(Ordering::Acquire) && real.running() == 0);
    assert!(!real.text.lock().unwrap().contains("has ended"), "nothing after closing");
}

#[test]
fn a_switch_turned_off_closes_it_before_the_next_key() {
    let host = host(true);
    let real = Real::new();
    host.phone.status().terminals.insert("phone".into(), real.terminal.clone());
    assert!(open(&host));
    assert!(act(&host, "other", &json!({ "do": "term-type", "text": "dir" })).is_err(), "each phone has its own");
    assert_eq!(act(&host, "phone", &json!({ "do": "term-type", "text": "$x = 1" })).unwrap().1.as_deref(), Some("Ran a command in the terminal"));
    assert_eq!(act(&host, "phone", &json!({ "do": "term-open" })).unwrap().1, None, "it is open");
    with(&host, |state| state.settings.phone_can.terminal = false);
    assert!(act(&host, "phone", &json!({ "do": "term-type", "text": "dir" })).unwrap_err().contains("turned off"));
    assert!(!open(&host) && real.terminal.closed());
    let real = Real::new();
    host.phone.status().terminals.insert("phone".into(), real.terminal.clone());
    gone(&host, "phone");
    assert!(!open(&host) && real.terminal.closed());
}
