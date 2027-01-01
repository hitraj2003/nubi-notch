//! Live checks against the real desktop. Run with `cargo test -p nubi-app tools::live -- --ignored --test-threads=1`.
use super::*;
use std::time::{Duration, Instant};

fn powershell(command: &str) -> String {
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", command]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
#[ignore]
fn live_clipboard_listener_sees_text_copied_by_another_app() {
    let saved = powershell("Get-Clipboard -Raw");
    let listener = clipboard::Listener::start(|| {}).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    powershell("Set-Clipboard -Value 'nubi-live-check'");
    let target = clipboard::Payload::Text("nubi-live-check".into());
    let end = Instant::now() + Duration::from_secs(3);
    let mut got = None;
    while Instant::now() < end {
        if let Ok(super::clipboard::Update::Copied(next, _)) = listener.updates.recv_timeout(Duration::from_millis(200)) { if next == target { got = Some(next); break; } }
    }
    powershell(&format!("Set-Clipboard -Value '{}'", saved.replace('\'', "''")));
    assert_eq!(got, Some(target));
}

#[test]
#[ignore]
fn live_keep_awake_sets_and_releases() {
    let mut awake = keep_awake::Awake::default();
    awake.start(Instant::now(), Some(Duration::from_millis(50))).unwrap();
    assert!(awake.lease.active);
    std::thread::sleep(Duration::from_millis(80));
    awake.tick(Instant::now()).unwrap();
    assert!(!awake.lease.active);
}

#[test]
#[ignore]
fn live_auto_lock_does_not_fire_early_and_cancels() {
    let mut lock = auto_lock::AutoLock::default();
    let now = Instant::now();
    lock.start(Duration::from_secs(600), now);
    lock.tick(now + Duration::from_secs(1)).unwrap();
    assert!(lock.active());
    lock.cancel();
    assert!(!lock.active());
}

#[test]
#[ignore]
fn live_color_sample_reads_a_screen_pixel() {
    let color = color_picker::sample_cursor().unwrap();
    assert_eq!(color.hex().len(), 7);
}

#[test]
#[ignore]
fn live_system_monitor_reports_cpu_memory_drives() {
    let monitor = system_monitor::Monitor::start(|| {}).unwrap();
    let mut lines = Vec::new();
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        if let Ok(next) = monitor.updates.recv_timeout(Duration::from_millis(500)) { lines = next; }
    }
    let text = lines.iter().map(|row| format!("{} {}", row.label, row.value)).collect::<Vec<_>>().join("\n");
    println!("{text}");
    for word in ["CPU", "Memory", "C:"] { assert!(text.contains(word), "missing {word} in {text}"); }
}

#[test]
#[ignore]
fn live_note_saves_and_loads() {
    let path = std::env::temp_dir().join("nubi-note-live.txt");
    let mut note = note::Note::empty(path.clone());
    note.edit("hello note".into(), Instant::now());
    note.save().unwrap();
    assert_eq!(note::Note::load(path.clone()).unwrap().text, "hello note");
    let _ = std::fs::remove_file(path);
}

#[test]
#[ignore]
fn live_calculator_and_shelf() {
    assert_eq!(calculator::evaluate("(2+3)*4^2 - 17 % 5").unwrap(), 78.);
    assert!((calculator::convert(100., "c", "f").unwrap() - 212.).abs() < 1e-6);
    assert!((calculator::convert(1., "km", "m").unwrap() - 1000.).abs() < 1e-6);
    let dir = std::env::temp_dir().join(format!("nubi-shelf-test-{}", std::process::id()));
    let source = dir.join("source.txt");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&source, "held").unwrap();
    let store = dir.join("store");
    let mut shelf = file_shelf::Shelf::load(store.clone());
    let copy = file_shelf::copy_in(&store, &source).unwrap();
    shelf.add(copy.clone()).unwrap();
    shelf.add(copy.clone()).unwrap();
    assert_eq!(shelf.paths.len(), 1);
    // The copy outlives the original and a restart.
    std::fs::remove_file(&source).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "held");
    let mut shelf = file_shelf::Shelf::load(store);
    assert_eq!(shelf.paths, vec![copy.clone()]);
    shelf.remove(0);
    assert!(shelf.paths.is_empty());
    assert!(!copy.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
