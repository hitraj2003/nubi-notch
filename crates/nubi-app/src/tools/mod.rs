//! The Tools tab. All UI state stays on the Slint thread.
mod auto_lock;
mod calculator;
mod clipboard;
mod color_picker;
mod command;
mod file_shelf;
mod keep_awake;
mod note;
pub(crate) mod phone;
mod system_monitor;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod live_tests;
mod timer;
use crate::{ClipboardRow, MonitorRow, NotchWindow, ShelfRow, ToolsData};
use slint::{ComponentHandle, Model, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

/// Where the note and the shelf live. Tests get a folder of their own: they save on their own timers,
/// and must never reach the note of an installed Nubi.
fn data_dir() -> std::path::PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("nubi-tools-test-{}", std::process::id()));
    #[cfg(not(test))]
    nubi_core::settings::data_dir()
}
const TOOL_NAMES: [&str; 11] = [
    "Clipboard", "Calculator", "Timer", "Keep awake", "Auto-lock", "Note", "Colors", "System", "Shelf", "Converter",
    "Daily summary",
];
/// The tool that was open when Nubi last ran.
fn saved_tool(folder: &std::path::Path) -> i32 {
    std::fs::read_to_string(folder.join("last-tool"))
        .ok()
        .and_then(|tool| tool.trim().parse().ok())
        .filter(|tool| (0..TOOL_NAMES.len() as i32).contains(tool))
        .unwrap_or(0)
}
fn shows_clipboard(data: &ToolsData) -> bool {
    data.get_visible() && data.get_selected() == 0
}
/// Bars in a graph tile, one per second.
const HISTORY: usize = 24;
fn ago(age: Duration) -> String {
    match age.as_secs() {
        0..10 => "Just now".into(),
        seconds @ 10..60 => format!("{} sec ago", seconds / 5 * 5),
        seconds @ 60..3600 => format!("{} min ago", seconds / 60),
        seconds @ 3600..86400 => format!("{} hr ago", seconds / 3600),
        seconds => format!("{} days ago", seconds / 86400),
    }
}
/// "2:35 PM" or "14:35", as set in Windows.
pub fn time_of_day(at: chrono::DateTime<chrono::Local>) -> String {
    use chrono::Timelike;
    use windows_sys::Win32::{Foundation::SYSTEMTIME, Globalization::{GetTimeFormatEx, TIME_NOSECONDS}};
    let time = SYSTEMTIME { wYear: 2000, wMonth: 1, wDayOfWeek: 0, wDay: 1, wHour: at.hour() as u16, wMinute: at.minute() as u16, wSecond: 0, wMilliseconds: 0 };
    let mut text = [0u16; 32];
    // SAFETY: `time` and `text` live for the call, and the buffer length is its own.
    let length = unsafe { GetTimeFormatEx(std::ptr::null(), TIME_NOSECONDS, &time, std::ptr::null(), text.as_mut_ptr(), text.len() as i32) };
    if length <= 1 { at.format("%H:%M").to_string() } else { String::from_utf16_lossy(&text[..length as usize - 1]) }
}
fn minutes_left(time: Duration) -> f32 {
    time.as_secs_f32() / 60.
}
type Picture = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

pub struct Tools {
    history: clipboard::History,
    clipboard_dirty: bool,
    listener: Option<clipboard::Listener>,
    clocks: timer::Clocks,
    ticker: slint::Timer,
    /// Clears the "Copied" mark.
    copied: slint::Timer,
    host: crate::host::NativeHost,
    awake: keep_awake::Awake,
    auto_lock: auto_lock::AutoLock,
    note: note::Note,
    picker: Option<color_picker::Picker>,
    color: Option<color_picker::Color>,
    colors: Vec<color_picker::Color>,
    monitor: Option<system_monitor::Monitor>,
    shelf: file_shelf::Shelf,
    /// Pictures of shelf files; `None` while one is being read or where Windows has none.
    pictures: std::collections::HashMap<std::path::PathBuf, Option<Picture>>,
    picture_results: (mpsc::Sender<(std::path::PathBuf, Picture)>, mpsc::Receiver<(std::path::PathBuf, Picture)>),
    last_tool: i32,
    /// The calculator line holds an answer.
    answered: bool,
    /// The shelf as a phone gets it. Made with the rows of the notch.
    shelf_part: serde_json::Value,
    /// When the running timer ends, as the phone was told.
    timer_ends: Option<u64>,
    health: phone::Health,
}
impl Tools {
    pub fn connect(ui: &NotchWindow, host: crate::host::NativeHost) -> Rc<RefCell<Self>> {
        let path = data_dir().join("quick-note.txt");
        let note = note::Note::load(path.clone()).unwrap_or_else(|error| {
            ui.global::<ToolsData>()
                .set_error(format!("Cannot read note: {error}").into());
            note::Note::empty(path)
        });
        ui.global::<ToolsData>()
            .set_note_text(note.text.as_str().into());
        let owner = host.clone();
        ui.global::<ToolsData>().on_open_daily(move || {
            if let Err(error) = owner.post(crate::host::UiEvent::Activate(crate::singleton::Action::Daily)) {
                eprintln!("[nubi] daily summary: {error}");
            }
        });
        crate::daily::bind_notch(ui);
        let last_tool = saved_tool(&data_dir());
        ui.global::<ToolsData>().set_selected(last_tool);
        let this = Rc::new(RefCell::new(Self {
            history: Default::default(),
            clipboard_dirty: true,
            listener: None,
            clocks: Default::default(),
            ticker: Default::default(),
            copied: Default::default(),
            host,
            awake: Default::default(),
            auto_lock: Default::default(),
            note,
            picker: None,
            color: None,
            colors: Vec::new(),
            monitor: None,
            shelf: file_shelf::Shelf::load(data_dir().join("shelf")),
            pictures: Default::default(),
            picture_results: mpsc::channel(),
            answered: false,
            shelf_part: Default::default(),
            timer_ends: None,
            health: Default::default(),
            last_tool,
        }));
        let weak = ui.as_weak();
        // Tests must not read what the person copied.
        if !cfg!(test) {
            match clipboard::Listener::start(move || {
                let _ = weak
                    .upgrade_in_event_loop(|ui| ui.global::<ToolsData>().invoke_clipboard_received());
            }) {
                Ok(listener) => this.borrow_mut().listener = Some(listener),
                Err(error) => ui.global::<ToolsData>().set_error(error.into()),
            }
        }
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_received(move || {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                let incoming: Vec<_> = this
                    .listener
                    .as_ref()
                    .map(|l| l.updates.try_iter().collect())
                    .unwrap_or_default();
                for update in incoming {
                    match update {
                        clipboard::Update::Copied(payload, private) => this.history.push_as(payload, private, false),
                        clipboard::Update::Slept => this.history.clear(),
                    }
                    this.clipboard_dirty = true;
                }
                if shows_clipboard(&ui.global::<ToolsData>()) {
                    this.draw_clipboard(&ui);
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_copy(move |index| {
            if let Some(ui) = weak.upgrade() {
                let this = owner.borrow();
                if let Some(entry) = this.history.entries.get(index as usize) {
                    // Windows hands the copied entry back, which moves it to the top.
                    this.copy(&ui, "clip-0", &entry.payload);
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_copy_text(move |key, text| {
            if let Some(ui) = weak.upgrade() {
                owner.borrow().copy(&ui, &key, &clipboard::Payload::Text(text.into()));
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_search(move || {
            if let Some(ui) = weak.upgrade() {
                owner.borrow_mut().draw_clipboard(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_command_edited(move |input| {
            if let Some(ui) = weak.upgrade() {
                owner.borrow().preview(&ui, &input);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_command_run(move || {
            if let Some(ui) = weak.upgrade() {
                Self::run(&owner, &ui);
            }
        });
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_type_key(move |key| {
            let Some(ui) = weak.upgrade() else { return false };
            let data = ui.global::<ToolsData>();
            // Arrows and function keys are private-use characters.
            let printable = !key.trim().is_empty()
                && key.chars().all(|c| !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c));
            if !printable || data.get_editing() {
                return false;
            }
            data.set_typed_number(key.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-')));
            data.set_typed(format!("{}{key}", data.get_typed()).into());
            true
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_awake_agents_set(move |on| {
            if let Some(ui) = weak.upgrade() {
                let host = owner.borrow().host.clone();
                let mut settings = nubi_core::host::with(&host, |state| state.settings.clone());
                settings.awake_with_agents = on;
                match host.save_settings(settings) {
                    Ok(()) => ui.global::<ToolsData>().set_awake_agents(on),
                    Err(error) => ui.global::<ToolsData>().set_error(error.into()),
                }
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_pin(move |index| {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                if let Some(entry) = this.history.entries.get_mut(index as usize) {
                    entry.pinned = !entry.pinned;
                }
                this.draw_clipboard(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_clear(move || {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                this.history.clear();
                this.draw_clipboard(&ui);
            }
        });
        ui.global::<ToolsData>().invoke_clipboard_received();
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clipboard_times(move || {
            let Some(ui) = weak.upgrade() else { return };
            let rows = ui.global::<ToolsData>().get_clipboard();
            let this = owner.borrow();
            for (place, mut row) in rows.iter().enumerate() {
                let Some(entry) = this.history.entries.get(row.index as usize) else { continue };
                let time = ago(entry.at.elapsed());
                if row.time != time {
                    row.time = time.into();
                    rows.set_row_data(place, row);
                }
            }
        });
        let weak = ui.as_weak();
        let owner = this.clone();
        ui.global::<ToolsData>().on_calculate(move |input| {
            if let Some(ui) = weak.upgrade() {
                let data = ui.global::<ToolsData>();
                let answered = std::mem::take(&mut owner.borrow_mut().answered);
                let fresh = answered.then(|| calculator::after_answer(&input, &data.get_result())).flatten();
                let input = fresh.map_or(input, |line| {
                    data.set_expression(line.as_str().into());
                    line.into()
                });
                match calculator::calculate(&input) {
                    Ok(value) => {
                        data.set_result(value.into());
                        data.set_calculation_error(false);
                    }
                    // Half a sum is not a mistake: only "=" says what is wrong.
                    Err(_) => {
                        data.set_result("".into());
                        data.set_calculation_error(false);
                    }
                }
            }
        });
        ui.global::<ToolsData>().on_time_after(|minutes, _| {
            time_of_day(chrono::Local::now() + chrono::Duration::seconds((minutes * 60.) as i64)).into()
        });
        ui.global::<ToolsData>().on_number_text(|text| calculator::number_text(&text).into());
        ui.global::<ToolsData>().on_convert(|value, from, to| {
            let value = if value.is_empty() { "0".into() } else { value };
            let answer = calculator::calculate(&format!("{value} {from} to {to}")).unwrap_or_default();
            let number = answer.split(' ').next().unwrap_or_default();
            // Four decimals from 1 up: 12 cm is 4.7244 in. Below 1, four digits that count:
            // 0.3937. A terabyte is written out in bytes.
            match number.parse::<f64>() {
                Ok(exact) if (1e-6..1.).contains(&exact.abs()) => {
                    let places = (3 - exact.abs().log10().floor() as i32) as usize;
                    format!("{exact:.places$}").trim_end_matches('0').into()
                }
                Ok(exact) if (1. ..1e15).contains(&exact.abs()) && number.contains('.') => {
                    let short = format!("{exact:.4}");
                    short.trim_end_matches('0').trim_end_matches('.').into()
                }
                _ => number.into(),
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_calculator_key(move |key| {
            let Some(ui) = weak.upgrade() else { return };
            let data = ui.global::<ToolsData>();
            let line = data.get_expression();
            if key == "=" {
                match calculator::calculate(&line) {
                    Ok(answer) => {
                        owner.borrow_mut().answered = !answer.is_empty();
                        data.set_expression(answer.as_str().into());
                        data.set_result(answer.into());
                        data.set_calculation_error(false);
                    }
                    Err(error) => {
                        data.set_result(error.into());
                        data.set_calculation_error(true);
                    }
                }
                return;
            }
            let line = calculator::key(&line, &key);
            owner.borrow_mut().answered = false;
            data.set_expression(line.as_str().into());
            data.invoke_calculate(line.into());
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_clock_command(move |command| {
            if let Some(ui) = weak.upgrade() {
                let error = owner
                    .borrow_mut()
                    .clock_command(&ui, &command)
                    .err()
                    .unwrap_or_default();
                ui.global::<ToolsData>().set_error(error.into());
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_has_keyboard(move || {
            let window = weak.upgrade().and_then(|ui| crate::ui::hwnd(ui.window()));
            // Offscreen test windows have no handle and always get the keys.
            window.map_or(cfg!(test), |window| {
                window == unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize
            })
        });
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_visibility_changed(move || {
            if let Some(ui) = weak.upgrade() {
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_awake_start(move |seconds| {
            if let Some(ui) = weak.upgrade() {
                let result = if seconds == 0 {
                    owner.borrow_mut().awake.stop()
                } else {
                    owner.borrow_mut().awake.start(
                        Instant::now(),
                        (seconds > 0).then(|| Duration::from_secs(seconds as u64)),
                    )
                };
                ui.global::<ToolsData>().set_awake_choice(seconds);
                ui.global::<ToolsData>()
                    .set_error(result.err().unwrap_or_default().into());
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_lock_start(move |cancel| {
            if let Some(ui) = weak.upgrade() {
                if cancel {
                    owner.borrow_mut().auto_lock.cancel();
                } else {
                    match timer::minutes(&ui.global::<ToolsData>().get_lock_minutes()) {
                        Ok(duration) => {
                            owner.borrow_mut().auto_lock.start(duration, Instant::now());
                            ui.global::<ToolsData>().set_error("".into());
                        }
                        Err(error) => ui.global::<ToolsData>().set_error(error.into()),
                    }
                }
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_note_edit(move |text| {
            if let Some(ui) = weak.upgrade() {
                owner
                    .borrow_mut()
                    .note
                    .edit(text.to_string(), Instant::now());
                ui.global::<ToolsData>().set_note_status("Saving…".into());
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_note_save(move || {
            if let Some(ui) = weak.upgrade() {
                owner.borrow_mut().save_note(&ui);
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_pick_color(move || {
            if let Some(ui) = weak.upgrade() {
                let weak = ui.as_weak();
                let result = color_picker::Picker::start(move || {
                    let _ = weak.upgrade_in_event_loop(|ui| {
                        ui.global::<ToolsData>().invoke_color_received()
                    });
                });
                match result {
                    Ok(picker) => {
                        owner.borrow_mut().picker = Some(picker);
                        ui.global::<ToolsData>().set_picking(true);
                    }
                    Err(error) => ui.global::<ToolsData>().set_error(error.into()),
                }
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_color_received(move || {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                let result = this
                    .picker
                    .as_ref()
                    .and_then(|picker| picker.result.try_recv().ok());
                if let Some(result) = result {
                    this.picker.take();
                    ui.global::<ToolsData>().set_picking(false);
                    match result {
                        Ok(Some(color)) => {
                            this.color = Some(color);
                            color_picker::remember(&mut this.colors, color);
                            // Picking is for using the color, so it is ready to paste.
                            this.copy(&ui, "color-0", &clipboard::Payload::Text(color.hex()));
                        }
                        Ok(None) => {}
                        Err(error) => ui.global::<ToolsData>().set_error(error.into()),
                    }
                    this.draw_colors(&ui);
                }
                drop(this);
                Self::schedule(&owner, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_color_select(move |index| {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                if let Some(color) = this.colors.get(index as usize).copied() {
                    this.color = Some(color);
                    this.draw_colors(&ui);
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_color_copy(move |kind| {
            if let Some(ui) = weak.upgrade() {
                let this = owner.borrow();
                if let Some(color) = this.color {
                    let text = match kind {
                        1 => color.rgb(),
                        2 => color.hsl(),
                        _ => color.hex(),
                    };
                    this.copy(&ui, &format!("color-{kind}"), &clipboard::Payload::Text(text));
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>().on_monitor_received(move || {
            if let Some(ui) = weak.upgrade() {
                if let Some(rows) = owner
                    .borrow()
                    .monitor
                    .as_ref()
                    .and_then(|monitor| monitor.updates.try_iter().last())
                {
                    let data = ui.global::<ToolsData>();
                    let rows: Vec<_> = rows
                        .into_iter()
                        .map(|row| MonitorRow {
                            label: row.label.into(),
                            value: row.value.into(),
                            note: row.note.into(),
                            percent: row.percent.map_or(-1., |percent| percent as f32),
                        })
                        .collect();
                    for (index, history) in [(0, data.get_cpu_history()), (1, data.get_memory_history())] {
                        let level: f32 = rows.get(index).map_or(0., |row: &MonitorRow| row.percent.max(0.));
                        for place in 1..history.row_count() {
                            let next = history.row_data(place).unwrap_or_default();
                            history.set_row_data(place - 1, next);
                        }
                        history.set_row_data(history.row_count().saturating_sub(1), level);
                    }
                    // Update in place: new rows would rebuild every tile.
                    let shown = data.get_monitor_rows();
                    if shown.row_count() == rows.len() {
                        for (index, row) in rows.into_iter().enumerate() {
                            shown.set_row_data(index, row);
                        }
                    } else {
                        data.set_monitor_rows(Rc::new(VecModel::from(rows)).into());
                    }
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        for set in [ToolsData::set_cpu_history, ToolsData::set_memory_history] {
            set(&ui.global::<ToolsData>(), Rc::new(VecModel::from(vec![0f32; HISTORY])).into());
        }
        let pictures_owner = this.clone();
        let pictures_weak = ui.as_weak();
        ui.global::<ToolsData>().on_shelf_pictures_received(move || {
            if let Some(ui) = pictures_weak.upgrade() {
                let mut this = pictures_owner.borrow_mut();
                let ready: Vec<_> = this.picture_results.1.try_iter().collect();
                this.pictures.extend(ready.into_iter().map(|(path, picture)| (path, Some(picture))));
                this.draw_shelf(&ui);
            }
        });
        this.borrow_mut().draw_shelf(ui);
        ui.global::<ToolsData>().on_shelf_add(move |path| {
            if let Some(ui) = weak.upgrade() {
                let path = std::path::PathBuf::from(path.as_str());
                let mut this = owner.borrow_mut();
                if this.shelf.holds(&path) {
                    let result = this.shelf.add(path);
                    ui.global::<ToolsData>()
                        .set_error(result.err().unwrap_or_default().into());
                    this.draw_shelf(&ui);
                    return;
                }
                // A dropped original is copied off the UI thread, then listed as the copy.
                let dir = this.shelf.dir.clone();
                let weak = ui.as_weak();
                let _ = std::thread::Builder::new().name("nubi-shelf".into()).spawn(move || {
                    let copied = file_shelf::copy_in(&dir, &path);
                    let _ = weak.upgrade_in_event_loop(move |ui| match copied {
                        Ok(copy) => ui.global::<ToolsData>().invoke_shelf_add(copy.to_string_lossy().as_ref().into()),
                        Err(error) => ui.global::<ToolsData>().set_error(error.into()),
                    });
                });
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.global::<ToolsData>()
            .on_shelf_action(move |index, action| {
                if let Some(ui) = weak.upgrade() {
                    if action == "remove" {
                        let mut this = owner.borrow_mut();
                        this.shelf.remove(index as usize);
                        this.draw_shelf(&ui);
                        return;
                    }
                    // Do not hold RefCell across the Shell's modal drag loop: it pumps UI events.
                    let path = owner.borrow().shelf.paths.get(index as usize).cloned();
                    if let Some(path) = path {
                        // A held file may have been moved or deleted since it was dropped.
                        if action != "reveal" && !path.exists() {
                            ui.global::<ToolsData>().set_error(
                                format!("{} no longer exists", path.display()).into(),
                            );
                            return;
                        }
                        ui.global::<ToolsData>()
                            .set_shelf_dragging(action == "drag");
                        let result = match action.as_str() {
                            "open" => file_shelf::open(&path),
                            "reveal" => file_shelf::reveal(&path),
                            "drag" => file_shelf::drag(
                                crate::ui::hwnd(ui.window())
                                    .map(|handle| windows::Win32::Foundation::HWND(handle as _)),
                                &path,
                            ),
                            _ => Ok(()),
                        };
                        ui.global::<ToolsData>().set_shelf_dragging(false);
                        ui.global::<ToolsData>()
                            .set_error(result.err().unwrap_or_default().into());
                    }
                }
            });
        this
    }
    pub fn shutdown(&mut self) {
        self.ticker.stop();
        self.picker.take();
        self.monitor.take();
        let _ = self.awake.set_agents(false);
        let _ = self.awake.stop();
        self.auto_lock.cancel();
        if let Err(error) = self.note.save() {
            eprintln!("[nubi] quick note: {error}");
        }
        self.listener.take();
    }
    fn needs_ticks(&self, ui: &NotchWindow) -> bool {
        self.clocks.running()
            || self.awake.lease.active
            || self.auto_lock.active()
            || self.picker.is_some()
            || (ui.global::<ToolsData>().get_visible() && self.note.dirty() && !self.note.failed)
    }
    fn copy(&self, ui: &NotchWindow, key: &str, payload: &clipboard::Payload) {
        let Some(listener) = &self.listener else { return };
        let data = ui.global::<ToolsData>();
        match clipboard::write(listener.hwnd(), payload) {
            Ok(()) => {
                data.set_error("".into());
                data.set_copied(key.into());
                let weak = ui.as_weak();
                self.copied.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<ToolsData>().set_copied("".into());
                    }
                });
            }
            Err(error) => data.set_error(error.into()),
        }
    }
    /// Says what Enter will do with the typed line.
    fn preview(&self, ui: &NotchWindow, input: &str) {
        use command::Action;
        let data = ui.global::<ToolsData>();
        let time = |minutes: &str| timer::minutes(minutes).map(timer::short).unwrap_or_default();
        let (text, verb) = match command::parse(input) {
            None => (String::new(), ""),
            Some(Action::Timer(minutes)) if self.clocks.timer.running() => (format!("Replace the timer with {}", time(&minutes)), "Start"),
            Some(Action::Timer(minutes)) => (format!("Timer for {}", time(&minutes)), "Start"),
            Some(Action::Awake(0)) => ("Let the PC sleep again".into(), "Turn off"),
            Some(Action::Awake(-1)) => ("Keep awake until you turn it off".into(), "Start"),
            Some(Action::Awake(seconds)) => (format!("Keep awake for {}", timer::short(Duration::from_secs(seconds as u64))), "Start"),
            Some(Action::Lock(None)) => ("Cancel the auto-lock".into(), "Cancel"),
            Some(Action::Lock(Some(minutes))) => (format!("Lock Windows in {}", time(&minutes)), "Start"),
            Some(Action::Note(text)) => (format!("Add to note: {text}"), "Add"),
            Some(Action::Open(tool)) => (TOOL_NAMES[tool as usize].into(), "Open"),
            Some(Action::Stopwatch) if self.clocks.stopwatch.running() => ("Restart the stopwatch".into(), "Start"),
            Some(Action::Stopwatch) => ("Stopwatch".into(), "Start"),
            Some(Action::Focus) => (format!("Focus {} min, then a {} min break", data.get_work_minutes(), data.get_break_minutes()), "Start"),
            Some(Action::Pick) => ("Pick a pixel and copy its HEX".into(), "Pick"),
            Some(Action::Answer(answer)) => (answer, "Copy"),
            Some(Action::Find(text)) => (format!("Find \u{201c}{text}\u{201d} in the clipboard"), "Search"),
            Some(Action::Problem(error)) => (error, ""),
        };
        data.set_command_answer(text.into());
        data.set_command_verb(verb.into());
    }
    /// Runs the typed line through the same callbacks as the tools' own buttons.
    fn run(owner: &Rc<RefCell<Self>>, ui: &NotchWindow) {
        use command::Action;
        let data = ui.global::<ToolsData>();
        let input = data.get_command();
        match command::parse(&input) {
            None | Some(Action::Problem(_)) => return,
            // The answer stays, so it can be read and copied again.
            Some(Action::Answer(answer)) => {
                data.invoke_copy_text("command".into(), answer.as_str().into());
                data.set_expression(input);
                data.set_result(answer.into());
                data.set_calculation_error(false);
                return;
            }
            Some(Action::Timer(minutes)) => {
                data.set_clock_mode(0);
                data.set_timer_minutes(minutes.into());
                data.set_selected(2);
                data.invoke_clock_command("reset".into());
                data.invoke_clock_command("toggle".into());
            }
            // Each command opens its tool, so the person sees what it did.
            Some(Action::Awake(seconds)) => {
                data.set_selected(3);
                data.invoke_awake_start(seconds);
            }
            Some(Action::Lock(minutes)) => {
                let cancel = minutes.is_none();
                data.set_selected(4);
                if let Some(minutes) = minutes {
                    data.set_lock_minutes(minutes.into());
                }
                data.invoke_lock_start(cancel);
            }
            Some(Action::Note(line)) => {
                let text = data.get_note_text();
                let text = if text.trim().is_empty() { line } else { format!("{}\n{line}", text.trim_end()) };
                data.set_selected(5);
                data.set_note_text(text.as_str().into());
                data.invoke_note_edit(text.into());
            }
            Some(Action::Open(tool)) => data.set_selected(tool),
            Some(action @ (Action::Stopwatch | Action::Focus)) => {
                data.set_selected(2);
                data.set_clock_mode(if action == Action::Stopwatch { 1 } else { 2 });
                data.invoke_clock_command("reset".into());
                data.invoke_clock_command("toggle".into());
            }
            Some(Action::Pick) => {
                data.set_selected(6);
                data.invoke_pick_color();
            }
            Some(Action::Find(text)) => {
                data.set_clipboard_query(text.into());
                owner.borrow_mut().clipboard_dirty = true;
                data.set_selected(0);
            }
        }
        data.set_command("".into());
        data.invoke_command_edited("".into());
    }
    fn save_note(&mut self, ui: &NotchWindow) {
        ui.global::<ToolsData>().set_note_status(
            match self.note.save() {
                Ok(()) => "Saved".into(),
                Err(error) => format!("Save failed: {error}"),
            }
            .into(),
        );
    }
    fn schedule(owner: &Rc<RefCell<Self>>, ui: &NotchWindow) {
        owner.borrow_mut().tick(ui);
        if !owner.borrow().needs_ticks(ui) {
            owner.borrow().ticker.stop();
            return;
        }
        if owner.borrow().ticker.running() {
            return;
        }
        let weak = ui.as_weak();
        let state = Rc::downgrade(owner);
        owner.borrow().ticker.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(100),
            move || {
                if let (Some(ui), Some(owner)) = (weak.upgrade(), state.upgrade()) {
                    let mut this = owner.borrow_mut();
                    this.tick(&ui);
                    if !this.needs_ticks(&ui) {
                        this.ticker.stop();
                    }
                }
            },
        );
    }
    fn clock_command(&mut self, ui: &NotchWindow, command: &str) -> Result<(), String> {
        let data = ui.global::<ToolsData>();
        let now = Instant::now();
        match data.get_clock_mode() {
            0 => {
                if command == "reset" {
                    self.clocks.timer.reset();
                } else if command == "set" {
                    // The dial was turned: a running timer goes on with the new time, a paused one waits.
                    let paused = !self.clocks.timer.running();
                    self.clocks.timer.start(timer::minutes(&data.get_timer_minutes())?, now);
                    if paused {
                        self.clocks.timer.pause(now);
                    }
                } else if self.clocks.timer.running() {
                    self.clocks.timer.pause(now);
                } else if !self.clocks.timer.remaining(now).is_zero() {
                    self.clocks.timer.resume(now);
                } else {
                    self.clocks
                        .timer
                        .start(timer::minutes(&data.get_timer_minutes())?, now);
                }
            }
            1 => {
                if command == "reset" {
                    self.clocks.stopwatch.reset();
                } else {
                    self.clocks.stopwatch.toggle(now);
                }
            }
            _ => {
                let pomo = &mut self.clocks.pomodoro;
                if command == "reset" {
                    pomo.reset();
                } else if pomo.clock.running() {
                    pomo.clock.pause(now);
                } else if !pomo.clock.remaining(now).is_zero() {
                    pomo.clock.resume(now);
                } else {
                    pomo.start(
                        timer::minutes(&data.get_work_minutes())?,
                        timer::minutes(&data.get_break_minutes())?,
                        now,
                    );
                }
            }
        }
        Ok(())
    }
    fn tick(&mut self, ui: &NotchWindow) {
        let now = Instant::now();
        for message in self.clocks.tick(now) {
            self.host.alert(nubi_core::state::Alert {
                ts: nubi_core::state::now_ms(),
                provider: "nubi".into(),
                kind: "done".into(),
                title: message.into(),
                body: "Tools · Clocks".into(),
                session_key: None,
                queued: false,
            });
        }
        let data = ui.global::<ToolsData>();
        if data.get_selected() != self.last_tool {
            self.last_tool = data.get_selected();
            // Only a convenience: without the file Tools opens on the clipboard.
            let _ = std::fs::write(data_dir().join("last-tool"), self.last_tool.to_string());
        }
        // Coming back lists the newest clips, not the results of an old search.
        if data.get_selected() != 0 && !data.get_clipboard_query().is_empty() {
            data.set_clipboard_query("".into());
            self.clipboard_dirty = true;
        }
        if self.clipboard_dirty && shows_clipboard(&data) {
            self.draw_clipboard(ui);
        }
        if data.get_visible() && data.get_selected() == 7 {
            if self.monitor.is_none() {
                let weak = ui.as_weak();
                match system_monitor::Monitor::start(move || {
                    let _ = weak.upgrade_in_event_loop(|ui| {
                        ui.global::<ToolsData>().invoke_monitor_received()
                    });
                }) {
                    Ok(monitor) => self.monitor = Some(monitor),
                    Err(error) => data.set_error(error.into()),
                }
            }
        } else {
            self.monitor.take();
        }
        if self.picker.is_some() {
            if !data.get_visible() || data.get_selected() != 6 {
                self.picker.take();
                data.set_picking(false);
                self.draw_colors(ui);
            } else if let Ok(color) = color_picker::sample_cursor() {
                Self::draw_color(ui, Some(color));
            }
        }
        if self.note.due(now) || (!data.get_visible() && self.note.dirty() && !self.note.failed) {
            self.save_note(ui);
        }
        if let Err(error) = self.auto_lock.tick(now) {
            data.set_error(error.into());
        }
        data.set_lock_active(self.auto_lock.active());
        data.set_lock_text(
            self.auto_lock
                .remaining(now)
                .map_or_else(
                    || "Off".into(),
                    timer::short,
                )
                .into(),
        );
        if let Err(error) = self.awake.tick(now) {
            data.set_error(error.into());
        }
        if let Err(error) = self.awake.set_agents(data.get_awake_agents() && data.get_agents_working()) {
            data.set_error(error.into());
        }
        data.set_awake_active(self.awake.lease.active);
        data.set_awake_text(
            if self.awake.lease.active {
                self.awake
                    .lease
                    .remaining(now)
                    .map_or_else(|| "Until turned off".into(), timer::display)
            } else {
                "Off".into()
            }
            .into(),
        );
        data.set_awake_dial(self.awake.lease.remaining(now).map_or(0., minutes_left));
        data.set_lock_dial(self.auto_lock.remaining(now).map_or(0., minutes_left));
        data.set_awake_left(
            self.awake.lease.active.then(|| self.awake.lease.remaining(now)).flatten().map_or_else(Default::default, timer::short).into(),
        );
        let (duration, running, phase, progress) = match data.get_clock_mode() {
            0 => (
                self.clocks.timer.remaining(now),
                self.clocks.timer.running(),
                "Timer",
                self.clocks.timer.progress(now),
            ),
            1 => (
                self.clocks.stopwatch.elapsed(now),
                self.clocks.stopwatch.running(),
                "Stopwatch",
                self.clocks.stopwatch.elapsed(now).as_secs_f32() % 60. / 60.,
            ),
            _ => (
                self.clocks.pomodoro.clock.remaining(now),
                self.clocks.pomodoro.clock.running(),
                if self.clocks.pomodoro.on_break {
                    "Break"
                } else {
                    "Focus"
                },
                self.clocks.pomodoro.clock.progress(now),
            ),
        };
        data.set_clock_paused(!running && !duration.is_zero());
        data.set_clock_mode_progress(progress);
        data.set_clock_left(minutes_left(duration));
        data.set_clock_text(timer::short(duration).into());
        data.set_clock_running(running);
        data.set_clock_phase(phase.into());
        data.set_clock_active(self.clocks.running());
        let (mode, left, progress) = if self.clocks.timer.running() {
            (
                0,
                self.clocks.timer.remaining(now),
                self.clocks.timer.progress(now),
            )
        } else if self.clocks.pomodoro.clock.running() {
            (
                2,
                self.clocks.pomodoro.clock.remaining(now),
                self.clocks.pomodoro.clock.progress(now),
            )
        } else {
            let elapsed = self.clocks.stopwatch.elapsed(now);
            (1, elapsed, elapsed.as_secs_f32() % 60. / 60.)
        };
        data.set_compact_clock(timer::display(left).into());
        data.set_clock_live_mode(mode);
        data.set_clock_live(timer::short(left).into());
        data.set_clock_progress(progress);
    }
    fn draw_clipboard(&mut self, ui: &NotchWindow) {
        let data = ui.global::<ToolsData>();
        let query = data.get_clipboard_query().trim().to_lowercase();
        let rows: Vec<_> = self
            .history
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| match &entry.payload {
                clipboard::Payload::Text(text) => query.is_empty() || text.to_lowercase().contains(&query),
                clipboard::Payload::Image(..) => "image".contains(&query),
            })
            .map(|(index, entry)| {
                let (label, image) = match &entry.payload {
                    clipboard::Payload::Text(text) => (
                        text.trim()
                            .chars()
                            .take(120)
                            .collect::<String>()
                            .replace(['\r', '\n'], " "),
                        None,
                    ),
                    clipboard::Payload::Image(_, bytes) => {
                        let image = clipboard::decode(bytes).map(|image| {
                            // Fills a 152 by 96px card at 2x.
                            let scale = (304. / image.width() as f32).max(192. / image.height() as f32).min(1.);
                            let size = |edge: u32| ((edge as f32 * scale) as u32).max(1);
                            let image = image::imageops::thumbnail(&image, size(image.width()), size(image.height()));
                            let buffer =
                                slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                    image.as_raw(),
                                    image.width(),
                                    image.height(),
                                );
                            slint::Image::from_rgba8(buffer)
                        });
                        ("Image".into(), image)
                    }
                };
                ClipboardRow {
                    label: label.into(),
                    pinned: entry.pinned,
                    has_image: image.is_some(),
                    image: image.unwrap_or_default(),
                    index: index as i32,
                    time: ago(entry.at.elapsed()).into(),
                }
            })
            .collect();
        data.set_clipboard_total(self.history.entries.len() as i32);
        data.set_clipboard(Rc::new(VecModel::from(rows)).into());
        self.clipboard_dirty = false;
    }
    fn draw_color(ui: &NotchWindow, color: Option<color_picker::Color>) {
        let data = ui.global::<ToolsData>();
        data.set_has_color(color.is_some());
        if let Some(color) = color {
            data.set_color_hex(color.hex().into());
            data.set_color_rgb(color.rgb().into());
            data.set_color_hsl(color.hsl().into());
            data.set_color_swatch(slint::Color::from_rgb_u8(color.r, color.g, color.b));
        }
    }
    fn draw_shelf(&mut self, ui: &NotchWindow) {
        self.pictures.retain(|path, _| self.shelf.paths.contains(path));
        for path in &self.shelf.paths {
            if self.pictures.contains_key(path) || path.is_dir() {
                continue;
            }
            self.pictures.insert(path.clone(), None);
            let (path, results, weak) = (path.clone(), self.picture_results.0.clone(), ui.as_weak());
            let _ = std::thread::Builder::new().name("nubi-picture".into()).spawn(move || {
                // Twice the 92px it is drawn at.
                let Some(image) = file_shelf::picture(&path, 184) else { return };
                let _ = results.send((path, Picture::clone_from_slice(image.as_raw(), image.width(), image.height())));
                let _ = weak.upgrade_in_event_loop(|ui| ui.global::<ToolsData>().invoke_shelf_pictures_received());
            });
        }
        self.shelf_part = self.shelf_for_phone();
        let rows: Vec<_> = self
            .shelf
            .paths
            .iter()
            .map(|path| ShelfRow {
                name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().as_ref().into(),
                detail: match std::fs::metadata(path) {
                    Ok(found) if found.is_dir() => "Folder".into(),
                    Ok(found) => system_monitor::bytes(found.len() as f64).into(),
                    Err(_) => "Missing".into(),
                },
                path: path.to_string_lossy().as_ref().into(),
                kind: path.extension().map(|kind| kind.to_string_lossy().to_uppercase()).filter(|kind| kind.len() <= 4).unwrap_or_default().into(),
                folder: path.is_dir(),
                has_picture: matches!(self.pictures.get(path), Some(Some(_))),
                picture: self.pictures.get(path).and_then(Option::as_ref).map(|picture| slint::Image::from_rgba8(picture.clone())).unwrap_or_default(),
            })
            .collect();
        ui.global::<ToolsData>()
            .set_shelf_rows(Rc::new(VecModel::from(rows)).into());
    }
    fn draw_colors(&self, ui: &NotchWindow) {
        Self::draw_color(ui, self.color);
        let rows: Vec<_> = self
            .colors
            .iter()
            .map(|color| crate::ToolColor {
                hex: color.hex().into(),
                swatch: slint::Color::from_rgb_u8(color.r, color.g, color.b),
            })
            .collect();
        ui.global::<ToolsData>()
            .set_colors(Rc::new(VecModel::from(rows)).into());
    }
}
