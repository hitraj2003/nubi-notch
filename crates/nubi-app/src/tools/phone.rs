//! Clipboard, timer, note, shelf and health of the PC for a phone. The same state as in the notch, never a copy of it.
//! Everything here runs on the UI thread, except what says otherwise.
use super::{clipboard, file_shelf, system_monitor, timer, Tools, HISTORY};
use crate::{NotchWindow, ToolsData};
pub(crate) use clipboard::{from_photo, Payload};
use serde_json::{json, Map, Value};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    io::Cursor,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

/// Letters of a copied text that are sent without asking.
const START: usize = 500;
/// Longest side of a preview.
const SMALL: u32 = 400;
const HEALTH: Duration = Duration::from_secs(5);
/// Numbers of the PC move all the time: sizes are told in steps of 100 MB.
const STEP: u64 = 100_000_000;

impl Tools {
    pub(crate) fn show_phone(&mut self, ui: &NotchWindow, parts: &mut Map<String, Value>) {
        let now = Instant::now();
        parts.insert("clips".into(), clips(&self.history));
        parts.insert("timer".into(), self.timer_for_phone(ui, now, nubi_core::state::now_ms()));
        parts.insert("note".into(), json!({ "text": self.note.text, "version": self.note.version }));
        parts.insert("shelf".into(), self.shelf_part.clone());
        self.health.tick(now);
        if let Some(health) = &self.health.value {
            parts.insert("health".into(), health.clone());
        }
    }
    /// The last phone is gone.
    pub(crate) fn phone_left(&mut self) {
        self.health = Health::default();
    }

    fn timer_for_phone(&mut self, ui: &NotchWindow, now: Instant, now_ms: u64) -> Value {
        let clock = &self.clocks.timer;
        let ends = clock.running().then(|| now_ms + clock.remaining(now).as_millis() as u64);
        // The two clocks of Windows drift by some milliseconds: that is no news.
        if ends.zip(self.timer_ends).is_none_or(|(new, old)| new.abs_diff(old) > 1500) {
            self.timer_ends = ends;
        }
        let minutes = if clock.running() { Ok(clock.duration) } else { timer::minutes(&ui.global::<ToolsData>().get_timer_minutes()) };
        let minutes = minutes.map_or(25, |time| (time.as_secs_f64() / 60.).round().max(1.) as u64);
        json!({ "minutes": minutes, "ends_ms": self.timer_ends })
    }

    pub(super) fn shelf_for_phone(&self) -> Value {
        // A folder cannot be sent, and a file that is gone neither.
        let files = self.shelf.paths.iter().filter_map(|path| Some((path, std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?)));
        files
            .map(|(path, found)| {
                json!({
                    "id": file_shelf::Shelf::id(path), "name": path.file_name().unwrap_or_default().to_string_lossy(), "bytes": found.len(),
                    "picture": matches!(self.pictures.get(path), Some(Some(_))),
                })
            })
            .collect()
    }

    /// None stops it.
    pub(crate) fn set_timer(owner: &Rc<RefCell<Self>>, ui: &NotchWindow, minutes: Option<u64>) -> Result<(), String> {
        match minutes.map(|minutes| (minutes, timer::minutes(&minutes.to_string()))) {
            Some((minutes, time)) => {
                owner.borrow_mut().clocks.timer.start(time?, Instant::now());
                ui.global::<ToolsData>().set_timer_minutes(minutes.to_string().into());
            }
            None => owner.borrow_mut().clocks.timer.reset(),
        }
        Self::schedule(owner, ui);
        Ok(())
    }

    pub(crate) fn set_note(owner: &Rc<RefCell<Self>>, ui: &NotchWindow, text: &str, version: u64) -> Result<(), String> {
        {
            let note = &mut owner.borrow_mut().note;
            if note.version != version {
                return Err("The note was changed on the PC meanwhile".into());
            }
            if note.text == text {
                return Ok(());
            }
            note.edit(text.into(), Instant::now());
        }
        let data = ui.global::<ToolsData>();
        data.set_note_text(text.into());
        data.set_note_status("Saving…".into());
        Self::schedule(owner, ui);
        if owner.borrow().note.failed { Err("The PC could not store the note".into()) } else { Ok(()) }
    }

    /// None: gone, or marked as private.
    pub(crate) fn clip(&self, id: &str) -> Option<Payload> {
        self.history.entries.iter().find(|entry| !entry.private && entry.id.to_string() == id).map(|entry| entry.payload.clone())
    }
    /// Puts it on the clipboard of Windows, and so in the list.
    pub(crate) fn take_clip(&mut self, ui: &NotchWindow, payload: Payload) -> Result<(), String> {
        let listener = self.listener.as_ref().ok_or("The clipboard of the PC cannot be used now")?;
        clipboard::write(listener.hwnd(), &payload)?;
        self.list_clip(ui, payload);
        Ok(())
    }
    fn list_clip(&mut self, ui: &NotchWindow, payload: Payload) {
        // Windows hands it back in a moment: then it is known already.
        self.history.push_as(payload, false, true);
        self.clipboard_dirty = true;
        if super::shows_clipboard(&ui.global::<ToolsData>()) {
            self.draw_clipboard(ui);
        }
    }

    pub(crate) fn shelf_file(&self, id: &str) -> Option<PathBuf> {
        self.shelf.paths.iter().find(|path| file_shelf::Shelf::id(path) == id).cloned()
    }
    pub(crate) fn shelf_folder(&self) -> PathBuf {
        self.shelf.dir.clone()
    }
    /// A file that `receive` stored.
    pub(crate) fn list_file(&mut self, ui: &NotchWindow, file: PathBuf) -> Result<(), String> {
        self.shelf.add(file)?;
        self.draw_shelf(ui);
        Ok(())
    }
}

/// Newest first, without what is marked as private.
fn clips(history: &clipboard::History) -> Value {
    let open = history.entries.iter().filter(|entry| !entry.private);
    open.map(|entry| {
        let (kind, text, more, bytes) = match &entry.payload {
            Payload::Text(text) => {
                let start: String = text.chars().take(START).collect();
                let more = start.len() < text.len();
                (kind(&start), start, more, text.len())
            }
            Payload::Image(_, bytes) => ("image", String::new(), false, bytes.len()),
        };
        json!({ "id": entry.id.to_string(), "kind": kind, "text": text, "at_ms": entry.at_ms, "more": more, "bytes": bytes, "mine": entry.mine })
    })
    .collect()
}

/// Only how it is drawn depends on this.
fn kind(text: &str) -> &'static str {
    let hex = text.trim().strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let code = ["();", ") {", "};", "=>", "->", "::", "</", "&&", " --", "fn ", "def ", "const ", "import "];
    if hex {
        "color"
    } else if code.iter().any(|sign| text.contains(sign)) {
        "code"
    } else {
        "text"
    }
}

/// From any thread: a file that a phone sent, stored in the folder of the shelf.
pub(crate) fn receive(folder: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    file_shelf::receive(folder, name, bytes)
}
pub(crate) fn safe_name(name: &str) -> Result<String, String> {
    file_shelf::safe_name(name)
}
/// From any thread: the preview of a file.
pub(crate) fn preview(path: &Path) -> Result<Vec<u8>, String> {
    png(&file_shelf::picture(path, SMALL as i32).ok_or("Windows has no picture of this file")?)
}
/// From any thread: a copied text as it is, a picture as PNG.
pub(crate) fn clip_file(payload: &Payload, small: bool) -> Result<Vec<u8>, String> {
    match payload {
        Payload::Text(text) => Ok(text.clone().into_bytes()),
        Payload::Image(_, bytes) => {
            let image = clipboard::decode(bytes).ok_or("This picture could not be read")?;
            if small && image.width().max(image.height()) > SMALL {
                return png(&image::DynamicImage::from(image).thumbnail(SMALL, SMALL).into_rgba8());
            }
            png(&image)
        }
    }
}
pub(crate) fn png(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut file = Vec::new();
    image.write_to(&mut Cursor::new(&mut file), image::ImageFormat::Png).map_err(|error| error.to_string())?;
    Ok(file)
}

/// Read only while a phone is connected.
#[derive(Default)]
pub(super) struct Health {
    next: Option<Instant>,
    cpu: Option<(u64, u64)>,
    log: Vec<u64>,
    value: Option<Value>,
}
impl Health {
    fn tick(&mut self, now: Instant) {
        if self.next.is_some_and(|next| now < next) {
            return;
        }
        let Ok(sample) = system_monitor::cpu_sample() else { return };
        let used = self.cpu.replace(sample).and_then(|old| system_monitor::cpu_percent(old, sample));
        // The load is what lies between two looks: the second one comes soon.
        self.next = Some(now + if used.is_some() { HEALTH } else { Duration::from_secs(1) });
        let Some(used) = used else { return };
        self.log.push(used.round() as u64);
        self.log.drain(..self.log.len().saturating_sub(HISTORY));
        let round = |bytes: u64| bytes.div_ceil(STEP) * STEP;
        self.value = system_monitor::memory_bytes().ok().zip(system_monitor::system_drive()).map(|((mem_used, mem_all, _), (disk_free, disk_all))| {
            json!({ "cpu": used.round() as u64, "cpu_log": self.log, "mem_used": round(mem_used).min(mem_all), "mem_all": mem_all, "disk_free": round(disk_free).min(disk_all), "disk_all": disk_all })
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui_test::window;

    /// Without the clipboard of this PC, and with a shelf of its own.
    pub(crate) fn offline(ui: &NotchWindow, shelf: &str) -> Rc<RefCell<Tools>> {
        let (host, _events) = crate::host::NativeHost::from_settings(Default::default());
        let owner = Tools::connect(ui, host);
        let folder = std::env::temp_dir().join(format!("nubi-{shelf}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        {
            let mut tools = owner.borrow_mut();
            tools.history = Default::default();
            tools.shelf = file_shelf::Shelf::load(folder.clone());
            tools.note = super::super::note::Note::empty(folder.join("note.txt"));
            tools.draw_shelf(ui);
        }
        owner
    }

    #[test]
    fn clips_leave_out_what_is_private_and_keep_their_ids() {
        let mut history = clipboard::History::default();
        history.push(Payload::Text("ä".repeat(600)));
        history.push_as(Payload::Text("my password".into()), true, false);
        history.push_as(Payload::Text("#1b5560".into()), false, true);
        let shown = clips(&history);
        assert!(!shown.to_string().contains("password"));
        assert_eq!((shown[0]["kind"].as_str(), shown[0]["mine"].as_bool(), shown[0]["more"].as_bool()), (Some("color"), Some(true), Some(false)));
        assert_eq!((shown[1]["text"].as_str().unwrap().chars().count(), shown[1]["more"].as_bool()), (500, Some(true)));
        let id = shown[1]["id"].clone();
        history.push(Payload::Text("ä".repeat(600)));
        assert_eq!(clips(&history)[0]["id"], id, "an id is not a place");
        // Windows hands back what a phone sent: it stays one entry, and the phone's own.
        history.push_as(Payload::Text("from the phone".into()), false, true);
        history.push(Payload::Text("from the phone".into()));
        assert_eq!((clips(&history)[0]["mine"].as_bool(), clips(&history).as_array().unwrap().len()), (Some(true), 3));
        assert_eq!([kind("cargo test && ls"), kind("Pay by Friday"), kind("#12345g")], ["code", "text", "text"]);
    }

    #[test]
    fn the_timer_and_the_note_are_those_of_the_notch() {
        let _window = window(720, 700);
        let ui = NotchWindow::new().unwrap();
        let owner = offline(&ui, "phone-clock");
        let data = ui.global::<ToolsData>();
        assert!(Tools::set_timer(&owner, &ui, Some(0)).is_err() && Tools::set_timer(&owner, &ui, Some(20_000)).is_err());
        assert!(!data.get_clock_active());
        Tools::set_timer(&owner, &ui, Some(15)).unwrap();
        assert!(data.get_clock_active() && data.get_timer_minutes() == "15");
        let shown = |after: u64| owner.borrow_mut().timer_for_phone(&ui, Instant::now(), nubi_core::state::now_ms() + after);
        let first = shown(0);
        assert_eq!(first["minutes"], 15);
        assert!(first["ends_ms"].is_u64());
        assert_eq!(shown(40), first, "a drifting clock is no news");
        // Stopped in the notch.
        data.invoke_clock_command("reset".into());
        assert_eq!(shown(0), json!({ "minutes": 15, "ends_ms": null }));

        let version = owner.borrow().note.version;
        Tools::set_note(&owner, &ui, "from the phone", version).unwrap();
        assert_eq!(data.get_note_text(), "from the phone");
        assert!(Tools::set_note(&owner, &ui, "late", version).is_err());
        data.invoke_note_edit("from the PC".into());
        let note = |owner: &Rc<RefCell<Tools>>| (owner.borrow().note.text.clone(), owner.borrow().note.version);
        assert_eq!(note(&owner), ("from the PC".into(), version + 2));
        assert!(Tools::set_note(&owner, &ui, "late", version + 1).is_err());
        assert_eq!(note(&owner).0, "from the PC");
    }

    #[test]
    fn health_is_told_seldom_and_in_steps() {
        let mut health = Health::default();
        let start = Instant::now();
        health.tick(start);
        assert!(health.value.is_none(), "one look says nothing about the load");
        std::thread::sleep(Duration::from_millis(60));
        health.tick(start + Duration::from_secs(1));
        let first = health.value.clone().unwrap();
        for part in ["cpu", "mem_used", "mem_all", "disk_free", "disk_all"] {
            assert!(first[part].is_u64(), "{part}");
        }
        assert_eq!(first["cpu_log"].as_array().unwrap().len(), 1);
        health.tick(start + Duration::from_secs(5));
        assert_eq!(health.value.as_ref(), Some(&first));
    }
}
