//! Controls notch tab (Phase 3). Stage A: grid and edit mode. Stage B: real volume, mute,
//! sound output name, brightness, laptop battery and Energy saver state (`sys`).
//! Toggles stay sample state until stage D (see docs/plans/2026-11-29-controls-native.md).
mod actions;
mod layout;
pub(crate) mod sys;
pub use sys::Com;

/// Opens a URI such as `ms-settings:sound` with its registered handler.
pub fn open_uri(uri: &str) {
    if !actions::open(uri) {
        eprintln!("[nubi] could not open {uri}");
    }
}

use crate::{ControlDevice, ControlTile, ControlsData, NotchWindow};
use layout::{Layout, CATALOG};
use slint::{ComponentHandle, Model, VecModel};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

/// On/off and slider state. Sliders and Energy saver follow `sys`; the toggles stay sample
/// state until stage D.
struct Sample {
    on: BTreeMap<&'static str, bool>,
    values: BTreeMap<&'static str, f32>,
    muted: bool,
}

impl Default for Sample {
    fn default() -> Self {
        let on = [("wifi", true), ("bt", true), ("air", false), ("hot", false), ("share", false), ("focus", false), ("night", true), ("saver", false), ("dark", true), ("rotate", false), ("filter", false), ("micmute", false), ("mono", false), ("awake", false)];
        Self {
            on: on.into_iter().collect(),
            values: [("bri", 70.), ("vol", 46.)].into_iter().collect(),
            muted: false,
        }
    }
}

impl Sample {
    fn sub(&self, key: &str) -> String {
        let on = self.on.get(key).copied().unwrap_or(false);
        match key {
            "wifi" if on => "Connected".into(),
            "project" => "PC screen only".into(),
            "settings" => "Open Windows Settings".into(),
            "lock" => "Lock this PC".into(),
            "sleep" => "Put PC to sleep".into(),
            "shot" => "Snip the screen".into(),
            "record" => "Record the screen".into(),
            "camera" | "calc" => "Open".into(),
            "timer" => "Clock app".into(),
            "clip" => "History".into(),
            "emoji" => "Pick emoji".into(),
            "captions" => "Start or stop".into(),
            "micmute" if on => "Muted".into(),
            "focus" if on => "Do not disturb".into(),
            _ if on => "On".into(),
            _ => "Off".into(),
        }
    }
}

pub struct Controls {
    layout: Layout,
    /// Layout shown while a move or resize drag is in progress.
    preview: Option<Layout>,
    sample: Sample,
    tiles: Rc<VecModel<ControlTile>>,
    /// Last state read from Windows, and the channel for changes the user makes.
    system: sys::State,
    commands: std::sync::mpsc::Sender<sys::Command>,
    poll: Option<slint::Timer>,
}

impl Controls {
    pub fn connect(ui: &NotchWindow) -> Rc<RefCell<Self>> {
        let sys::Sys { commands, states } = sys::start();
        let this = Rc::new(RefCell::new(Self {
            layout: layout::load(),
            preview: None,
            sample: Sample::default(),
            tiles: Rc::new(VecModel::default()),
            system: sys::State::default(),
            commands,
            poll: None,
        }));
        let data = ui.global::<ControlsData>();
        data.set_tiles(this.borrow().tiles.clone().into());
        data.set_devices(Rc::new(VecModel::<ControlDevice>::default()).into());

        // Each callback edits state, saves the layout when it changed, then refreshes the models.
        macro_rules! on {
            ($setter:ident, |$this:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
                let owner = this.clone();
                let weak = ui.as_weak();
                data.$setter(move |$($arg: $ty),*| {
                    if let Some(ui) = weak.upgrade() {
                        let mut guard = owner.borrow_mut();
                        let $this = &mut *guard;
                        // A closure, so a callback body can `return` early.
                        #[allow(clippy::redundant_closure_call)]
                        let save: bool = (|| -> bool { $body })();
                        if save {
                            if let Err(error) = layout::save(&$this.layout) {
                                eprintln!("[nubi] controls layout not saved: {error}");
                            }
                        }
                        $this.update(&ui);
                    }
                });
            }};
        }
        on!(on_toggle, |this, id: slint::SharedString| {
            if actions::is_action(&id) {
                if !actions::run(&id) {
                    eprintln!("[nubi] control {id} did not run");
                }
                return false;
            }
            if id == "awake" {
                let on = !this.sample.on["awake"];
                this.sample.on.insert("awake", on);
                actions::keep_awake(on);
                return false;
            }
            // Energy saver shows the real state; switching it comes with the other toggles (stage D).
            if id != "saver" {
                if let Some(on) = this.sample.on.get_mut(id.as_str()) {
                    *on = !*on;
                    // Airplane mode turns the radios off, as Windows does.
                    if id == "air" && *on {
                        for radio in ["wifi", "bt"] {
                            this.sample.on.insert(radio, false);
                        }
                    }
                }
            }
            false
        });
        on!(on_toggle_mute, |this| {
            this.sample.muted = !this.sample.muted;
            let _ = this.commands.send(sys::Command::Mute(this.sample.muted));
            false
        });
        on!(on_set_value, |this, id: slint::SharedString, value: f32| {
            if let Some(slot) = this.sample.values.get_mut(id.as_str()) {
                *slot = value.clamp(0., 100.);
                if id == "vol" {
                    let _ = this.commands.send(sys::Command::Volume(*slot));
                    if this.sample.muted {
                        this.sample.muted = false;
                        let _ = this.commands.send(sys::Command::Mute(false));
                    }
                } else if id == "bri" {
                    let _ = this.commands.send(sys::Command::Brightness(*slot));
                }
            }
            false
        });
        on!(on_place, |this, id: slint::SharedString, col: i32, row: i32| {
            let mut preview = this.layout.clone();
            preview.place(&id, u8::try_from(col.max(0)).unwrap_or(0), u16::try_from(row.max(0)).unwrap_or(0));
            this.preview = Some(preview);
            false
        });
        on!(on_cycle, |this, id: slint::SharedString| {
            this.preview = None;
            this.layout.cycle(&id);
            true
        });
        on!(on_resize, |this, id: slint::SharedString, w: f32, h: f32| {
            // Grow from the tile's current corner: pin it there, then apply the nearest allowed size.
            let mut preview = this.layout.clone();
            if let Some(index) = preview.items.iter().position(|item| item.id == id.as_str()) {
                let cell = preview.pack()[index];
                preview.place(&id, cell.col, cell.row);
            }
            if let Some(size) = Layout::nearest(&id, w, h) {
                preview.resize(&id, size);
            }
            this.preview = Some(preview);
            false
        });
        on!(on_commit_preview, |this| {
            match this.preview.take() {
                Some(preview) => {
                    this.layout = preview;
                    true
                }
                None => false,
            }
        });
        on!(on_end_preview, |this| {
            this.preview = None;
            false
        });
        on!(on_remove, |this, id: slint::SharedString| {
            this.layout.remove(&id);
            true
        });
        on!(on_add, |this, id: slint::SharedString| {
            this.layout.add(&id);
            true
        });
        on!(on_reset, |this| {
            this.layout = Layout::default();
            true
        });
        on!(on_done_editing, |this| {
            let _ = this;
            false
        });
        // Apply what the worker reads from Windows (it sends only changes).
        let timer = slint::Timer::default();
        let owner = this.clone();
        let weak = ui.as_weak();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(100), move || {
            let Some(latest) = states.try_iter().last() else { return };
            if let (Some(ui), Ok(mut this)) = (weak.upgrade(), owner.try_borrow_mut()) {
                this.apply(latest);
                this.update(&ui);
            }
        });
        this.borrow_mut().poll = Some(timer);
        this.borrow().update(ui);
        this
    }

    fn apply(&mut self, state: sys::State) {
        if let Some(volume) = state.volume {
            self.sample.values.insert("vol", volume);
        }
        if let Some(level) = state.brightness {
            self.sample.values.insert("bri", level);
        }
        self.sample.muted = state.muted;
        self.sample.on.insert("saver", state.saver);
        self.system = state;
    }

    /// Second line of a tile. Sliders use it only to say they cannot be changed.
    fn sub(&self, id: &str) -> String {
        match id {
            "bri" if self.system.brightness.is_none() => "Not adjustable".into(),
            "vol" if self.system.volume.is_none() => "No output".into(),
            "bri" | "vol" => String::new(),
            "wifi" if self.sample.on["wifi"] => self.system.network.clone().unwrap_or_else(|| "Not connected".into()),
            "bt" if self.sample.on["bt"] => self.system.bluetooth.clone().unwrap_or_else(|| "On".into()),
            _ => self.sample.sub(id),
        }
    }

    fn update(&self, ui: &NotchWindow) {
        let layout = self.preview.as_ref().unwrap_or(&self.layout);
        let cells = layout.pack();
        for (index, tile) in CATALOG.iter().enumerate() {
            let placed = layout.items.iter().position(|item| item.id == tile.id);
            let cell = placed.map(|index| cells[index]);
            let previous = self.tiles.row_data(index);
            let row = ControlTile {
                id: tile.id.into(),
                name: tile.name.into(),
                icon: tile.icon.into(),
                section: tile.section.into(),
                shown: cell.is_some(),
                toggle: tile.toggle,
                on: self.sample.on.get(tile.id).copied().unwrap_or(false),
                sub: self.sub(tile.id).into(),
                // A removed tile keeps its last cell so it does not fly in from the corner when re-added.
                col: cell.map_or_else(|| previous.as_ref().map_or(0, |row| row.col), |cell| i32::from(cell.col)),
                row: cell.map_or_else(|| previous.as_ref().map_or(0, |row| row.row), |cell| i32::from(cell.row)),
                w: cell.map_or_else(|| previous.as_ref().map_or(1, |row| row.w), |cell| i32::from(cell.w)),
                h: cell.map_or_else(|| previous.as_ref().map_or(1, |row| row.h), |cell| i32::from(cell.h)),
                value: self.sample.values.get(tile.id).copied().unwrap_or(0.),
            };
            if previous.as_ref() != Some(&row) {
                if index < self.tiles.row_count() {
                    self.tiles.set_row_data(index, row);
                } else {
                    self.tiles.push(row);
                }
            }
        }
        let data = ui.global::<ControlsData>();
        data.set_rows(i32::from(layout.rows()));
        data.set_muted(self.sample.muted);
        data.set_output_name(self.system.output.clone().unwrap_or_else(|| "No output device".into()).into());
        let devices: Vec<ControlDevice> = self
            .system
            .battery
            .map(|battery| ControlDevice { icon: "pc".into(), name: "This PC".into(), percent: i32::from(battery.percent), charging: battery.charging })
            .into_iter()
            .collect();
        let model = data.get_devices();
        let same = model.row_count() == devices.len() && devices.iter().enumerate().all(|(index, device)| model.row_data(index).as_ref() == Some(device));
        if !same {
            data.set_devices(Rc::new(VecModel::from(devices)).into());
        }
    }
}
