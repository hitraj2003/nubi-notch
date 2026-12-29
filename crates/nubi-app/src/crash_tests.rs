//! Crash files. Real crashes happen in a child copy of this test program with a folder of its own.
use super::*;

const PROFILE: &str = r"C:\Users\Test Person";

fn temp(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("nubi-crash-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Does nothing in a normal run; the tests below start it with the variable set.
#[test]
fn child() {
    let Ok(what) = std::env::var("NUBI_CRASH_TEST") else { return };
    windows_link::link!("kernel32.dll" "system" fn SetErrorMode(mode: u32) -> u32);
    // No Windows error window for a crash made on purpose.
    unsafe { SetErrorMode(3) };
    start();
    match what.as_str() {
        "panic" => panic!("could not read c:/users/TEST PERSON/notes.txt\nsecond line"),
        "fault" => fault::cause(),
        _ => {
            deeper(0);
        }
    }
}

#[allow(unconditional_recursion)]
fn deeper(n: u64) -> u64 {
    let space = std::hint::black_box([n; 512]);
    deeper(n + 1) + space[1]
}

fn crash(what: &str) -> (Facts, String) {
    let data = temp(what);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash::tests::child"])
        .env("NUBI_CRASH_TEST", what)
        .env("NUBI_SIM_DATA_DIR", &data)
        .env("USERPROFILE", PROFILE)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{what}: the child crashed");
    let found = files(&data.join("crashes"));
    assert_eq!(found.len(), 1, "{what}: one file");
    let text = std::fs::read_to_string(&found[0].2).unwrap();
    let facts = take(&data.join("crashes")).expect("reads well");
    assert_eq!(facts.at_ms, found[0].0);
    assert_eq!(facts.version, VERSION);
    std::fs::remove_dir_all(data).unwrap();
    (facts, text)
}

#[test]
fn a_panic_leaves_one_file_without_the_profile_folder() {
    let (facts, text) = crash("panic");
    assert_eq!(facts.kind, "panic");
    assert!(facts.file.ends_with("crash_tests.rs"), "{}", facts.file);
    assert!(facts.line > 0);
    assert_eq!(facts.message, "could not read %USERPROFILE%/notes.txt");
    assert_eq!(facts.thread, "crash::tests::child");
    assert_eq!(facts.windows.split('.').count(), 3);
    assert!(!text.to_lowercase().contains("test person"));
}

#[test]
fn an_access_violation_leaves_one_file() {
    let (facts, text) = crash("fault");
    assert_eq!((facts.kind.as_str(), facts.code.as_str(), facts.module.as_str()), ("exception", "0xC0000005", "nubi.exe"), "{text}");
    assert!(facts.offset.len() > 2 && facts.offset != "0x0", "{text}");
    assert!(facts.at_ms > 1_700_000_000_000);
}

#[test]
fn a_stack_overflow_can_still_write() {
    let (facts, text) = crash("overflow");
    assert_eq!(facts.code, "0xC00000FD", "{text}");
}

#[test]
fn the_profile_folder_is_hidden_however_it_is_written() {
    for text in [r"C:\Users\Test Person\x", r"c:\users\test person\x", "C:/Users/Test Person/x", r"C:\\Users\\Test Person\\x"] {
        let clean = hide(text, PROFILE);
        assert!(clean.starts_with("%USERPROFILE%") && clean.ends_with('x'), "{clean}");
    }
    assert_eq!(hide(r"at C:\Users\Test Person", PROFILE), "at %USERPROFILE%");
    assert_eq!(hide(r"C:\Users\Test Personal\x", PROFILE), r"C:\Users\Test Personal\x");
    assert_eq!(hide("plain words", ""), "plain words");
}

#[test]
fn it_asks_once_skips_a_broken_file_and_keeps_five() {
    let folder = temp("files");
    let good = |line: u32| format!(r#"{{"kind":"panic","line":{line}}}"#);
    for at in 1..=8 {
        std::fs::write(folder.join(format!("{at}.json")), good(at)).unwrap();
    }
    std::fs::write(folder.join("9.json"), "{\"kind\":\"pan").unwrap();
    std::fs::write(folder.join("notes.json"), "not ours").unwrap();
    prune(&folder);
    let names = |folder: &Path| {
        let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&folder), ["5.json", "6.json", "7.json", "8.json", "9.json", "notes.json"]);
    assert_eq!(take(&folder).map(|facts| facts.line), Some(8), "the newest that reads well");
    assert_eq!(names(&folder), ["5.asked.json", "6.asked.json", "7.asked.json", "8.asked.json", "9.asked.json", "notes.json"]);
    assert_eq!(take(&folder), None, "the next start does not ask again");
    std::fs::write(folder.join("10.json"), good(10)).unwrap();
    prune(&folder);
    assert_eq!(names(&folder).len(), 6, "five of ours and the other one");
    assert_eq!(take(&folder).map(|facts| facts.line), Some(10));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_form_keeps_what_the_person_wrote() {
    let facts = Facts { kind: "exception".into(), code: "0xC0000005".into(), module: "nubi.exe".into(), offset: "0x1F".into(), version: "1.2.3".into(), windows: "10.0.1".into(), at_ms: 1_800_000_000_000, ..Default::default() };
    let mut report = Map::new();
    fill(&mut report, "", &facts);
    assert!(report["what-happened"].as_str().unwrap().starts_with("Nubi closed by itself.\nNubi 1.2.3, "));
    assert_eq!((&report["area"], &report["frequency"], &report["provider"]), (&json!("Other"), &json!("Once"), &json!("Not related to an agent")));
    assert_eq!(report["logs"], "Kind: exception\nCode: 0xC0000005\nAt: nubi.exe + 0x1F\nNubi: 1.2.3\nWindows: 10.0.1");

    let mut report = Map::from_iter([("what-happened".to_string(), json!("My own words")), ("area".to_string(), json!("Sounds"))]);
    fill(&mut report, "", &facts);
    assert_eq!((&report["what-happened"], &report["area"]), (&json!("My own words"), &json!("Sounds")));
    assert!(report.contains_key("logs"));

    let mut report = Map::new();
    fill(&mut report, "Typed but not sent", &facts);
    assert_eq!(report["what-happened"], "Typed but not sent");
}
