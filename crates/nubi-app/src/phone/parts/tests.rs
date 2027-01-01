use super::*;
use crate::controls::{sys::Battery, Controls};
use crate::host::{Stage, UiEvent};
use crate::media::Music;
use crate::{ControlsData, MediaData, NotchWindow};
use nubi_core::daily::{Brief, Line, Project};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// The UI thread of a Nubi that never reaches Windows. `done`: what the notch was asked to do.
struct Desk {
    ui: NotchWindow,
    host: NativeHost,
    events: Receiver<UiEvent>,
    controls: RefCell<Controls>,
    music: RefCell<Music>,
    tools: Rc<RefCell<Tools>>,
    keys: Receiver<media::phone::tests::Key>,
    _sound: Receiver<media::phone::tests::Sound>,
    done: Rc<RefCell<Vec<String>>>,
}
impl Desk {
    fn new(name: &str) -> Self {
        let ui = NotchWindow::new().unwrap();
        let (host, events) = NativeHost::from_settings(Default::default());
        let battery = Battery { percent: 78, charging: false, plugged: false, minutes: None };
        let (music, keys, _sound) = media::phone::tests::offline();
        let done = Rc::new(RefCell::new(Vec::new()));
        let log = done.clone();
        ui.global::<ControlsData>().on_toggle(move |id| log.borrow_mut().push(format!("toggle {id}")));
        let log = done.clone();
        ui.global::<ControlsData>().on_set_value(move |id, value| log.borrow_mut().push(format!("{id} {value}")));
        let log = done.clone();
        ui.global::<MediaData>().on_set_default_device(move |id| log.borrow_mut().push(format!("output {id}")));
        let tools = tools::tests::offline(&ui, name);
        Self { controls: RefCell::new(controls::tests::offline(Default::default(), Some(battery))), music: RefCell::new(music), tools, ui, host, events, keys, _sound, done }
    }
    fn stage(&self) -> Stage<'_> {
        Stage { ui: &self.ui, controls: &self.controls, music: &self.music, tools: &self.tools }
    }
    /// A phone asks on its own thread, while this one does the work of the notch.
    fn ask(&self, action: Value) -> Done {
        let host = self.host.clone();
        let phone = std::thread::spawn(move || act(&host, "one", &action));
        while !phone.is_finished() {
            for event in self.events.try_iter() {
                if let UiEvent::Phone(job) = event {
                    job.run(&self.stage());
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        phone.join().unwrap()
    }
    fn said(&self, action: Value) -> Option<String> {
        self.ask(action).unwrap().1
    }
    fn refused(&self, action: Value) {
        assert!(self.ask(action.clone()).is_err(), "{action}");
    }
    fn did(&self) -> Vec<String> {
        std::mem::take(&mut *self.done.borrow_mut())
    }
    fn view(&self) -> Value {
        *self.host.parts() = self.stage().parts().unwrap();
        let mut shown = json!({});
        view(&self.host, &mut shown);
        shown
    }
    fn send(&self, name: &str, bytes: &[u8]) -> Done {
        self.ask(json!({ "do": "put", "what": "shelf", "upload": name, "name": name, "kind": "file", "part": 0, "parts": 1, "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
    }
}

/// The fields of Shown.swift that must be there, with their type: s text, n number, b yes or no.
fn has(value: &Value, fields: &str) {
    for field in fields.split(' ') {
        let (name, kind) = field.split_once(':').unwrap();
        let it = &value[name];
        assert!(match kind { "s" => it.is_string(), "n" => it.is_u64() || it.is_i64(), _ => it.is_boolean() }, "{name}: {value}");
    }
}

#[test]
fn the_phone_can_read_every_part_and_nothing_moves_by_itself() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-view");
    desk.send("hours.txt", b"9 to 5").unwrap();
    let shown = desk.view();
    for tile in shown["controls"]["tiles"].as_array().unwrap() {
        has(tile, "id:s name:s kind:s");
        assert!(tile["on"].is_boolean() == (tile["kind"] == "toggle"), "{tile}");
    }
    has(&shown["controls"]["outputs"][0], "id:s name:s on:b");
    has(&shown["music"], "title:s artist:s playing:b pos_ms:n len_ms:n at_ms:n art:s");
    has(&shown["timer"], "minutes:n");
    has(&shown["note"], "text:s version:n");
    has(&shown["shelf"][0], "id:s name:s bytes:n picture:b");
    assert!(shown["clips"].is_array());
    has(&shown["today"], "finished:n");
    assert!(!shown.to_string().contains("phone-view"), "no path");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(desk.view(), shown);

    // Nothing plays, no phone: nothing is shown.
    desk.music.borrow_mut().stop_for_test();
    assert!(desk.view().get("music").is_none());
    desk.stage().show_phone(&desk.host);
    assert!(desk.host.parts().is_empty());
}

#[test]
fn controls_do_what_the_notch_would_and_refuse_the_rest() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-controls");
    assert_eq!(desk.said(json!({ "do": "set", "tile": "wifi", "on": false })).as_deref(), Some("Turned off Wi-Fi"));
    assert_eq!(desk.said(json!({ "do": "set", "tile": "wifi", "on": true })), None, "it is on already");
    assert_eq!(desk.said(json!({ "do": "set", "tile": "vol", "value": 250 })), None, "no line for a volume step");
    assert_eq!(desk.said(json!({ "do": "set", "tile": "bri", "value": -3.5 })), None);
    assert!(desk.said(json!({ "do": "output", "output": "Headset" })).unwrap().contains("(Headset)"));
    assert_eq!(desk.did(), ["toggle wifi", "vol 100", "bri 0", "output Headset"]);
    for wrong in [
        json!({ "do": "set", "tile": "wifi" }), json!({ "do": "set", "tile": "wifi", "value": 5 }), json!({ "do": "set", "tile": "vol", "on": true }), json!({ "do": "set", "tile": "lock", "on": true }),
        json!({ "do": "press", "tile": "wifi" }), json!({ "do": "press", "tile": "batt" }), json!({ "do": "set", "tile": "batt", "value": 5 }), json!({ "do": "press", "tile": "settings" }),
        json!({ "do": "press", "tile": "app:C:\\x.exe" }), json!({ "do": "press", "tile": "none" }), json!({ "do": "press" }), json!({ "do": "output", "output": "gone" }), json!({ "do": "output" }),
    ] {
        desk.refused(wrong);
    }
    assert!(desk.did().is_empty());
}

#[test]
fn music_takes_only_what_makes_sense() {
    use media::phone::tests::Key as Command;
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-music");
    for action in [json!({ "do": "play", "on": false }), json!({ "do": "skip", "by": 1 }), json!({ "do": "skip", "by": -1 }), json!({ "do": "seek", "pos_ms": 42_000 }), json!({ "do": "seek", "pos_ms": 9e9 })] {
        assert_eq!(desk.said(action), None);
    }
    let keys: Vec<_> = desk.keys.try_iter().collect();
    assert!(matches!(keys[..], [Command::Play(false), Command::Next, Command::Previous, Command::Seek(at), Command::Seek(end)] if at == 42. && end == 200.));
    for wrong in [json!({ "do": "play" }), json!({ "do": "skip", "by": 7 }), json!({ "do": "seek" }), json!({ "do": "get", "what": "art", "of": "old" })] {
        desk.refused(wrong);
    }
    desk.music.borrow_mut().stop_for_test();
    desk.refused(json!({ "do": "play", "on": true }));
    assert_eq!(desk.ask(json!({ "do": "lyrics" })).unwrap().0, json!([]));
    assert_eq!(desk.keys.try_iter().count(), 0);
}

#[test]
fn a_file_goes_to_the_shelf_and_back() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-shelf");
    let (value, said) = desk.send("hours.txt", b"9 to 5").unwrap();
    assert_eq!((value, said.as_deref()), (Value::Null, Some("Put hours.txt on the shelf")));
    desk.send("other.txt", b"x").unwrap();
    let shelf = desk.view()["shelf"].clone();
    let file = shelf.as_array().unwrap().iter().find(|file| file["name"] == "hours.txt").unwrap().clone();
    assert_eq!(file["bytes"], 6);
    let get = |of: &Value| desk.ask(json!({ "do": "get", "what": "shelf", "of": of }));
    assert_eq!(get(&file["id"]).unwrap(), (json!({ "data": "OSB0byA1" }), Some("Took hours.txt from the shelf".into())));
    for wrong in [json!(""), json!("0"), json!(".."), json!("..\\note.txt"), Value::Null] {
        assert!(get(&wrong).is_err(), "{wrong}");
    }
    desk.refused(json!({ "do": "get", "what": "disk", "of": "C:\\" }));
    assert!(desk.send("..\\x.exe", b"x").is_err());
    // The clipboard of Windows cannot be used here: said, not kept quiet.
    let clip = |data: &str| json!({ "do": "put", "what": "clip", "upload": "clip", "name": "", "kind": "text", "part": 0, "parts": 1, "data": data });
    assert!(desk.ask(clip("aGk=")).unwrap_err().contains("clipboard"));
    assert!(desk.ask(clip("")).unwrap_err().contains("no text"));
    assert!(fits(LARGEST).is_ok() && fits(LARGEST + 1).unwrap_err().contains("29 MB"));
}

#[test]
fn timer_note_and_to_dos_refuse_what_is_old_or_strange() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-tools");
    assert_eq!(desk.said(json!({ "do": "timer", "minutes": 1 })).as_deref(), Some("Started a timer for 1 minute"));
    assert!(desk.view()["timer"]["ends_ms"].is_u64());
    assert_eq!(desk.said(json!({ "do": "timer" })).as_deref(), Some("Stopped the timer"));
    assert!(desk.view()["timer"]["ends_ms"].is_null());
    for minutes in [json!(0), json!(-5), json!(1.5), json!("5"), json!(99_999_999)] {
        desk.refused(json!({ "do": "timer", "minutes": minutes }));
    }
    let version = desk.view()["note"]["version"].as_u64().unwrap();
    assert!(version < i32::MAX as u64, "Android reads it as an Int");
    assert_eq!(desk.said(json!({ "do": "note", "text": "milk", "version": version })), None);
    desk.refused(json!({ "do": "note", "text": "late", "version": version }));
    desk.refused(json!({ "do": "note", "text": "late" }));
    assert_eq!(desk.view()["note"], json!({ "text": "milk", "version": version + 1 }));
    for todo in [json!(987_654), json!("1"), Value::Null] {
        desk.refused(json!({ "do": "todo-done", "todo": todo }));
    }
    desk.refused(json!({ "do": "format-disk" }));
}

#[test]
fn a_summary_is_written_from_the_chosen_lines_only() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-daily");
    let data = std::env::temp_dir().join(format!("nubi-phone-summary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let line = |id: &str, text: &str| Line { id: id.into(), kind: "Fixes".into(), text: text.into(), ..Default::default() };
    let brief = Brief { projects: vec![Project { name: "shop".into(), lines: vec![line("a", "the login"), Line { state: "unfinished".into(), ..line("b", "the SECRET export") }], ..Default::default() }] };
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let asked = prompts.clone();
    daily::set_env(daily::Env {
        data: data.clone(),
        brief: Arc::new(move |_| brief.clone()),
        writers: Arc::new(|| vec!["claude".into()]),
        ask: Arc::new(move |_, prompt| { lock(&asked).push(prompt.to_owned()); Ok("**Fixed** the login.".into()) }),
    });
    let (shown, said) = desk.ask(json!({ "do": "daily" })).unwrap();
    assert_eq!(said, None);
    assert_eq!(shown, json!({
        "lines": [{ "id": "a", "text": "Fixes in shop: the login" }, { "id": "b", "text": "Fixes in shop: the SECRET export - not finished" }],
        "formats": ["Bullets", "Paragraphs", "Standup", "Team chat", "Email"],
    }));
    for wrong in [json!({ "do": "daily-write", "format": "Poem", "lines": ["a"] }), json!({ "do": "daily-write", "format": "Email", "lines": ["x"] }), json!({ "do": "daily-write", "format": "Email" }), json!({ "do": "daily-write", "lines": ["a"] })] {
        desk.refused(wrong);
    }
    assert!(lock(&prompts).is_empty());
    let (text, _) = desk.ask(json!({ "do": "daily-write", "format": "Email", "lines": ["a", "x"] })).unwrap();
    assert_eq!(text, json!({ "text": "Fixed the login." }));
    assert!(lock(&prompts)[0].contains("the login") && !lock(&prompts)[0].contains("SECRET"));
    // The page on the PC has it too, and its ticks are as they were.
    let day = nubi_core::daily::load(&data, &chrono::Local::now().date_naive());
    assert_eq!((day.reports.len(), day.reports[0].by.as_str(), day.left_out.len()), (1, "claude", 0));
    let _ = std::fs::remove_dir_all(data);
}

#[test]
fn what_the_notch_did_not_do_in_time_never_happens() {
    let _window = crate::ui_test::window(720, 700);
    let desk = Desk::new("phone-late");
    // Nobody takes the events here.
    let answer = act(&desk.host, "one", &json!({ "do": "set", "tile": "wifi", "on": false }));
    assert_eq!(answer.unwrap_err(), BUSY);
    for event in desk.events.try_iter() {
        if let UiEvent::Phone(job) = event {
            job.run(&desk.stage());
        }
    }
    assert!(desk.did().is_empty());
}
