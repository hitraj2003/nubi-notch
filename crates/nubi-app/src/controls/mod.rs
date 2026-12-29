//! Controls notch tab (Phase 3). Stage A: grid and edit mode. Stage B: real volume, mute,
//! sound output name, brightness, laptop battery and Energy saver state (`sys`). Stage D: the
//! toggles read and switch Windows (`sys::toggles`). See docs/plans/2026-11-29-controls-native.md.
mod actions;
mod apps;
mod layout;
#[cfg(test)]
mod tests;
pub(crate) mod sys;
pub use sys::Com;

/// The same on this thread, and without a word in the log: an address can name an account.
#[cfg(not(test))]
pub(crate) fn open_quietly(uri: &str) -> bool {
    actions::open(uri)
}

/// Opens a URI such as `ms-settings:sound` with its registered handler.
/// On a thread of its own: Windows can handle messages of this app before it returns, in the middle of a click.
pub fn open_uri(uri: &str) {
    let uri = uri.to_owned();
    std::thread::spawn(move || {
        if !actions::open(&uri) {
            eprintln!("[nubi] could not open {uri}");
        }
    });
}

use crate::{ControlDevice, ControlTile, ControlsData, NotchWindow, ToolsData};
use layout::{Layout, CATALOG};
use slint::{ComponentHandle, Model, VecModel};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};
use sys::toggles::{self, Toggle};

/// The tab's index in the notch, and the Tools tab some tiles open.
const TAB: i32 = 4;
const TOOLS_TAB: i32 = 6;
/// How often the toggles are read again while the tab is open.
const TOGGLE_POLL: Duration = Duration::from_secs(2);
/// How long a tapped toggle shows the chosen state while Windows is still switching.
const PENDING: Duration = Duration::from_secs(6);
/// How long a tile says why a tap failed.
const PROBLEM: Duration = Duration::from_secs(10);

/// Tiles that open one of Nubi's own tools, and the tool's index in the Tools tab.
fn tool(id: &str) -> Option<i32> {
    match id {
        "clip" => Some(0),
        "calc" => Some(1),
        "timer" => Some(2),
        _ => None,
    }
}

/// Slider levels, read from `sys` and moved ahead of it while the user drags.
struct Levels {
    values: BTreeMap<&'static str, f32>,
    muted: bool,
}

/// Windows lets apps read these but not switch them, so a tap opens the page that can.
fn settings_page(id: &str) -> Option<&'static str> {
    match id {
        "saver" => Some("ms-settings:powersleep"),
        "rotate" => Some("ms-settings:display"),
        "filter" => Some("ms-settings:easeofaccess-colorfilter"),
        "mono" => Some("ms-settings:easeofaccess-audio"),
        _ => None,
    }
}

/// Second line of a one-tap tile.
fn action_sub(id: &str) -> &'static str {
    match id {
        "lock" | "sleep" => "Right away",
        "shot" => "Pick an area",
        "record" => "Pick an area",
        "clip" => "History",
        "emoji" => "Pick one",
        "captions" => "Start or stop",
        "settings" | "camera" | "calc" | "timer" => "Open",
        _ => "",
    }
}

pub struct Controls {
    layout: Layout,
    /// Layout shown while a move or resize drag is in progress.
    preview: Option<Layout>,
    levels: Levels,
    /// Real on/off state, by tile. Empty until the first read.
    toggles: BTreeMap<&'static str, Toggle>,
    /// Taps Windows has not confirmed yet: the chosen state and when it was tapped.
    pending: BTreeMap<&'static str, (bool, Instant)>,
    /// Why the last tap on a tile did nothing, shown for a while or until the next tap on it.
    failed: BTreeMap<String, (String, Instant)>,
    /// The person's own apps and their pictures, in the order they came. One that is removed stays here
    /// until Nubi closes, so it can be added again and no other tile changes its row.
    apps: Vec<(String, slint::Image)>,
    app_events: std::sync::mpsc::Sender<apps::Event>,
    /// Layouts before each change of this edit, newest last.
    history: Vec<Layout>,
    toggle_commands: std::sync::mpsc::Sender<toggles::Command>,
    next_read: Instant,
    /// Keep awake belongs to the Tools tab: on or off, and the time left.
    awake: (bool, slint::SharedString),
    tiles: Rc<VecModel<ControlTile>>,
    /// Last state read from Windows, and the channel for changes the user makes.
    system: sys::State,
    commands: std::sync::mpsc::Sender<sys::Command>,
    /// The open list ("wifi", "bt" or "output") and the tile it hangs under.
    list: (&'static str, String),
    news: News,
}

/// What the workers send: only changes.
struct News {
    states: std::sync::mpsc::Receiver<sys::State>,
    toggles: std::sync::mpsc::Receiver<toggles::State>,
    apps: std::sync::mpsc::Receiver<apps::Event>,
}

impl Controls {
    pub fn connect(ui: &NotchWindow) -> Rc<RefCell<Self>> {
        let sys::Sys { commands, states } = sys::start();
        let toggles::Toggles { commands: toggle_commands, states: toggle_states } = toggles::start();
        let (app_events, app_found) = std::sync::mpsc::channel();
        let layout = layout::load(sys::power::read().0.is_some());
        let own: Vec<String> = layout.items.iter().filter(|item| apps::parts(&item.id).is_some()).map(|item| item.id.clone()).collect();
        apps::icons(own.clone(), app_events.clone());
        let this = Rc::new(RefCell::new(Self {
            layout,
            apps: own.into_iter().map(|id| (id, Default::default())).collect(),
            app_events,
            preview: None,
            levels: Levels { values: [("bri", 0.), ("vol", 0.)].into(), muted: false },
            toggles: BTreeMap::new(),
            pending: BTreeMap::new(),
            failed: BTreeMap::new(),
            history: Vec::new(),
            toggle_commands,
            next_read: Instant::now(),
            awake: Default::default(),
            tiles: Rc::new(VecModel::default()),
            system: sys::State::default(),
            commands,
            list: Default::default(),
            news: News { states, toggles: toggle_states, apps: app_found },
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
                        let before = $this.layout.clone();
                        // A closure, so a callback body can `return` early.
                        #[allow(clippy::redundant_closure_call)]
                        let save: bool = (|| -> bool { $body })();
                        if save && before != $this.layout {
                            $this.history.push(before);
                            if let Err(error) = layout::save(&$this.layout) {
                                eprintln!("[nubi] controls layout not saved: {error}");
                            }
                        }
                        $this.update(&ui);
                    }
                });
            }};
        }
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_toggle(move |id| {
            let Some(ui) = weak.upgrade() else { return };
            if apps::parts(&id).is_some() {
                let mut this = owner.borrow_mut();
                this.failed.remove(id.as_str());
                apps::open(id.into(), this.app_events.clone());
                this.update(&ui);
                return;
            }
            // Other tabs' callbacks run here, so Controls must not stay borrowed.
            if let Some(tool) = tool(&id) {
                ui.global::<ToolsData>().set_selected(tool);
                ui.set_tab(TOOLS_TAB);
                ui.invoke_tab_selected(TOOLS_TAB);
            } else if id == "awake" {
                let tools = ui.global::<ToolsData>();
                tools.invoke_awake_start(if tools.get_awake_active() { 0 } else { -1 });
            } else if let Some(page) = settings_page(&id) {
                open_uri(page);
            } else if actions::is_action(&id) {
                if !actions::run(&id) {
                    eprintln!("[nubi] control {id} did not run");
                }
            } else if let Some(tile) = layout::tile(&id) {
                let mut this = owner.borrow_mut();
                this.switch(tile.id);
                this.update(&ui);
            }
        });
        on!(on_toggle_mute, |this| {
            this.levels.muted = !this.levels.muted;
            let _ = this.commands.send(sys::Command::Mute(this.levels.muted));
            false
        });
        on!(on_set_value, |this, id: slint::SharedString, value: f32| {
            if let Some(slot) = this.levels.values.get_mut(id.as_str()) {
                *slot = value.clamp(0., 100.);
                if id == "vol" {
                    let _ = this.commands.send(sys::Command::Volume(*slot));
                    if this.levels.muted {
                        this.levels.muted = false;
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
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_pick_app(move || {
            let window = weak.upgrade().and_then(|ui| crate::ui::hwnd(ui.window()));
            apps::pick(window, owner.borrow().app_events.clone());
        });
        on!(on_reset, |this| {
            this.layout = Layout::starter(this.system.battery.is_some());
            true
        });
        on!(on_undo, |this| {
            if let Some(before) = this.history.pop() {
                this.layout = before;
                if let Err(error) = layout::save(&this.layout) {
                    eprintln!("[nubi] controls layout not saved: {error}");
                }
            }
            false
        });
        on!(on_open_list, |this, kind: slint::SharedString, tile: slint::SharedString| {
            this.open_list(["wifi", "bt", "output"].into_iter().find(|known| kind == *known).unwrap_or(""), &tile);
            false
        });
        on!(on_choose, |this, id: slint::SharedString| {
            let saved = this.system.list.as_ref().and_then(|list| list.items.iter().find(|item| id == item.id.as_str())).map(|item| (item.saved, item.on));
            match (this.list.0, saved) {
                ("wifi", Some((_, true))) => {}
                ("wifi", Some((true, _))) => {
                    let _ = this.commands.send(sys::Command::Join(id.to_string()));
                }
                // Windows asks for the password, and only Windows can connect a Bluetooth device.
                ("wifi", _) => open_uri("ms-availablenetworks:"),
                _ => open_uri("ms-settings:bluetooth"),
            }
            false
        });
        on!(on_list_settings, |this| {
            open_uri(match this.list.0 {
                "wifi" => "ms-settings:network-wifi",
                "bt" => "ms-settings:bluetooth",
                _ => "ms-settings:sound",
            });
            false
        });
        on!(on_done_editing, |this| {
            this.history.clear();
            false
        });
        this.borrow().update(ui);
        this
    }

    /// From the main loop: shows what the workers read from Windows.
    pub fn poll(&mut self, ui: &NotchWindow) {
        let mut changed = self.follow(ui);
        if let Some(latest) = self.news.states.try_iter().last() {
            self.apply(latest);
            changed = true;
        }
        let toggles: Vec<_> = self.news.toggles.try_iter().collect();
        for state in toggles {
            self.apply_toggles(state);
            changed = true;
        }
        let apps: Vec<_> = self.news.apps.try_iter().collect();
        for event in apps {
            self.app(event);
            changed = true;
        }
        if changed {
            self.update(ui);
        }
    }

    fn apply(&mut self, state: sys::State) {
        if let Some(volume) = state.volume {
            self.levels.values.insert("vol", volume);
        }
        if let Some(level) = state.brightness {
            self.levels.values.insert("bri", level);
        }
        self.levels.muted = state.muted;
        self.system = state;
    }

    fn app(&mut self, event: apps::Event) {
        match event {
            apps::Event::Picked(id) => {
                if !self.apps.iter().any(|(known, _)| *known == id) {
                    self.apps.push((id.clone(), Default::default()));
                    apps::icons(vec![id.clone()], self.app_events.clone());
                }
                let before = self.layout.clone();
                self.layout.add(&id);
                if before != self.layout {
                    self.history.push(before);
                    if let Err(error) = layout::save(&self.layout) {
                        eprintln!("[nubi] controls layout not saved: {error}");
                    }
                }
            }
            apps::Event::Icon(id, icon) => {
                if let Some((_, picture)) = self.apps.iter_mut().find(|(known, _)| *known == id) {
                    *picture = apps::image(&icon);
                }
            }
            apps::Event::Failed(id) => {
                self.failed.insert(id, ("Did not open".into(), Instant::now()));
            }
        }
    }

    fn open_list(&mut self, kind: &'static str, tile: &str) {
        self.list = (kind, tile.into());
        self.system.list = None;
        let _ = self.commands.send(sys::Command::List(if kind == "output" { "" } else { kind }));
    }

    /// Work that depends on what is on screen: reads the toggles while the tab is open, and
    /// mirrors Keep awake. True when a tile changed.
    fn follow(&mut self, ui: &NotchWindow) -> bool {
        let now = Instant::now();
        if ui.get_opened() && ui.get_tab() == TAB {
            if now >= self.next_read {
                self.next_read = now + TOGGLE_POLL;
                let _ = self.toggle_commands.send(toggles::Command::Refresh);
            }
        } else {
            // Read at once when the tab opens again.
            self.next_read = now;
            if !self.list.0.is_empty() {
                self.open_list("", "");
                return true;
            }
        }
        let before = self.pending.len() + self.failed.len();
        self.pending.retain(|_, (_, since)| now.duration_since(*since) < PENDING);
        self.failed.retain(|_, (_, since)| now.duration_since(*since) < PROBLEM);
        let tools = ui.global::<ToolsData>();
        let awake = (tools.get_awake_active(), tools.get_awake_text());
        let changed = awake != self.awake;
        self.awake = awake;
        changed || self.pending.len() + self.failed.len() != before
    }

    fn switch(&mut self, id: &'static str) {
        if !self.available(id) {
            return;
        }
        self.failed.remove(id);
        let command = if id == "project" {
            toggles::Command::Project
        } else {
            let on = !self.on(id);
            self.pending.insert(id, (on, Instant::now()));
            toggles::Command::Set(id, on)
        };
        let _ = self.toggle_commands.send(command);
    }

    fn apply_toggles(&mut self, state: toggles::State) {
        for (id, reason) in state.failed {
            self.pending.remove(id);
            self.failed.insert(id.into(), (reason, Instant::now()));
        }
        // The real state takes over as soon as it matches the tap.
        self.pending.retain(|id, (on, _)| state.toggles.get(id).is_some_and(|toggle| toggle.on != *on));
        self.toggles = state.toggles;
    }

    fn on(&self, id: &str) -> bool {
        match id {
            "awake" => self.awake.0,
            "saver" => self.system.saver,
            _ => self.pending.get(id).map_or_else(|| self.toggles.get(id).is_some_and(|toggle| toggle.on), |(on, _)| *on),
        }
    }

    /// Whether a tap does something. Tiles stay enabled until the first read says otherwise.
    fn available(&self, id: &str) -> bool {
        settings_page(id).is_some() || self.toggles.get(id).is_none_or(|toggle| toggle.available)
    }

    /// Second line of a tile. Sliders use it only to say they cannot be changed.
    fn sub(&self, id: &str) -> String {
        if let Some((reason, _)) = self.failed.get(id) {
            return reason.clone();
        }
        let on = self.on(id);
        let state = || if on { "On" } else { "Off" }.to_string();
        match id {
            "bri" if self.system.brightness.is_none() => "Can't dim".into(),
            "vol" if self.system.volume.is_none() => "No speakers".into(),
            "bri" | "vol" => String::new(),
            "awake" if on => self.awake.1.to_string(),
            _ if settings_page(id).is_some() => state(),
            _ if self.toggles.get(id).is_some_and(|toggle| toggle.note.is_some()) => self.toggles[id].note.clone().unwrap_or_default(),
            "wifi" if on => self.system.network.clone().unwrap_or_else(|| "Not connected".into()),
            "bt" if on => self.system.bluetooth.clone().unwrap_or_else(state),
            "micmute" => if on { "Muted" } else { "Others can hear you" }.into(),
            _ if apps::parts(id).is_some() => "Open".into(),
            _ if actions::is_action(id) || tool(id).is_some() => action_sub(id).into(),
            _ => state(),
        }
    }

    /// What a tap does when the name does not say it, or why it cannot do it. Empty when it is plain.
    fn hint(&self, id: &str, small: bool) -> String {
        let on = self.on(id);
        let note = self.toggles.get(id).and_then(|toggle| toggle.note.as_deref()).unwrap_or_default();
        if let Some((reason, _)) = self.failed.get(id) {
            return match reason.as_str() {
                "Did not open" => "Windows could not open it. It may be gone from this PC",
                "Wi-Fi is off" => "Turn on Wi-Fi first",
                "One screen" => "Connect a second screen first",
                "No microphone" => "Connect a microphone first",
                _ => "Windows did not allow it. Try it in Windows Settings",
            }
            .into();
        }
        if !self.available(id) {
            return match id {
                "wifi" | "bt" if note == "Off by hardware" => "Turned off by a key or switch on this PC",
                "wifi" => "This PC has no Wi-Fi",
                "bt" => "This PC has no Bluetooth",
                "air" => "This PC has no Wi-Fi or Bluetooth",
                "hot" if note == "No internet" => "Connect to the internet first",
                "hot" => "This PC cannot share its internet",
                "night" => "Turn on Night light once in Windows Settings, then it works here",
                "micmute" => "Connect a microphone first",
                "project" => "Connect a second screen first",
                _ => "Windows does not let apps change this",
            }
            .into();
        }
        match id {
            "bri" if self.system.brightness.is_none() => "Windows cannot dim this screen. Use the buttons on it",
            "vol" if self.system.volume.is_none() => "Connect speakers or headphones first",
            "bri" if small => "Click for the next step, scroll for any level",
            "vol" if small => "Click to mute, scroll to change",
            "batt" => return self.system.battery.map_or_else(|| "This PC has no battery".into(), |battery| battery.detail()),
            "wifi" if on => return self.system.network.as_ref().map(|name| format!("Connected to {name}")).unwrap_or_default(),
            "bt" if on => return self.system.bluetooth.as_ref().map(|name| format!("Connected to {name}")).unwrap_or_default(),
            "air" => if on { "Turns Wi-Fi and Bluetooth back on" } else { "Turns off Wi-Fi and Bluetooth" },
            "hot" if !note.is_empty() => return note.into(),
            "hot" if !on => "Lets a phone use this PC's internet",
            "share" => if on { "Your other PCs can send files here" } else { "Lets your other PCs send files here" },
            "project" => match note {
                "PC screen only" => "Click to show the same on both screens",
                "Duplicate" => "Click to use both screens as one large one",
                _ => "Click to use only this screen",
            },
            "focus" => if on { "Windows notifications are silent" } else { "Silences Windows notifications" },
            "micmute" => if on { "No app can hear you" } else { "No app will hear you" },
            "awake" if !on => "Stops this PC from going to sleep",
            "captions" => "Shows words for any sound on this PC",
            "shot" => "Pick what to capture",
            "settings" => "Opens Windows Settings",
            "sleep" => "Puts this PC to sleep right away",
            // A long name is cut on the tile.
            _ if apps::parts(id).is_some() => return apps::parts(id).map(|(name, _)| format!("Opens {name}")).unwrap_or_default(),
            _ if settings_page(id).is_some() => "Changes in Windows Settings. Click to open it",
            _ => "",
        }
        .into()
    }

    fn update(&self, ui: &NotchWindow) {
        let layout = self.preview.as_ref().unwrap_or(&self.layout);
        let cells = layout.pack();
        let folded = Layout::fold(&cells);
        // The gallery lists what can be added first; its order holds still while it is open.
        let sorted = !ui.global::<ControlsData>().get_gallery();
        let own = self.apps.iter().filter_map(|(id, picture)| Some((id.as_str(), apps::parts(id)?.0, layout::tile(id)?, Some(picture))));
        let all: Vec<_> = CATALOG.iter().map(|tile| (tile.id, tile.name, tile, None)).chain(own).collect();
        let shown = all.iter().filter(|(id, ..)| layout.items.iter().any(|item| item.id == *id)).count();
        let mut slots = (0i32, (all.len() - shown) as i32);
        for (index, (id, name, tile, picture)) in all.into_iter().enumerate() {
            let placed = layout.items.iter().position(|item| item.id == id);
            let cell = placed.map(|index| cells[index]);
            let fold = placed.map(|index| folded[index]);
            let previous = self.tiles.row_data(index);
            let slot = if placed.is_some() { &mut slots.1 } else { &mut slots.0 };
            let free = *slot;
            *slot += 1;
            let row = ControlTile {
                id: id.into(),
                name: name.into(),
                app: picture.is_some(),
                picture: picture.cloned().unwrap_or_default(),
                icon: tile.icon.into(),
                section: tile.section.into(),
                shown: cell.is_some(),
                toggle: tile.toggle,
                on: self.on(id),
                available: self.available(id),
                sub: self.sub(id).into(),
                hint: self.hint(id, cell.is_some_and(|cell| cell.w == 1 && cell.h == 1)).into(),
                problem: self.failed.contains_key(id),
                // A removed tile keeps its last cell so it does not fly in from the corner when re-added.
                col: cell.map_or_else(|| previous.as_ref().map_or(0, |row| row.col), |cell| i32::from(cell.col)),
                row: cell.map_or_else(|| previous.as_ref().map_or(0, |row| row.row), |cell| i32::from(cell.row)),
                w: cell.map_or_else(|| previous.as_ref().map_or(1, |row| row.w), |cell| i32::from(cell.w)),
                h: cell.map_or_else(|| previous.as_ref().map_or(1, |row| row.h), |cell| i32::from(cell.h)),
                fold_col: fold.map_or_else(|| previous.as_ref().map_or(0, |row| row.fold_col), |cell| i32::from(cell.col)),
                fold_row: fold.map_or_else(|| previous.as_ref().map_or(0, |row| row.fold_row), |cell| i32::from(cell.row)),
                fold_w: fold.map_or_else(|| previous.as_ref().map_or(1, |row| row.fold_w), |cell| i32::from(cell.w)),
                slot: previous.as_ref().filter(|_| !sorted).map_or(free, |row| row.slot),
                value: self.levels.values.get(id).copied().unwrap_or(0.),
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
        let (first, cols) = layout::columns(&cells);
        data.set_rows(layout::rows(&cells));
        data.set_first_col(first);
        data.set_cols(cols);
        data.set_fold_rows(layout::rows(&folded));
        data.set_muted(self.levels.muted);
        // Under the tile it belongs to, or at the end when that tile is gone.
        let under = |cells: &[layout::Cell]| {
            let row = layout.items.iter().position(|item| item.id == self.list.1).map(|index| i32::from(cells[index].row) + i32::from(cells[index].h));
            row.map_or_else(|| layout::rows(cells), |row| Layout::seam(cells, row))
        };
        data.set_list_row(under(&cells));
        data.set_fold_list_row(under(&folded));
        data.set_list(self.list.0.into());
        data.set_list_tile(self.list.1.as_str().into());
        let listed = self.system.list.as_ref().filter(|list| list.kind == self.list.0);
        let on = (0..self.tiles.row_count()).filter_map(|index| self.tiles.row_data(index)).any(|row| row.id == self.list.0 && row.on);
        data.set_list_note(match (self.list.0, on, listed) {
            ("wifi", false, _) => "Wi-Fi is off",
            ("bt", false, Some(list)) if list.items.is_empty() => "Bluetooth is off",
            (_, _, Some(list)) => list.note,
            ("wifi", ..) => "Looking for networks…",
            _ => "Looking for devices…",
        }.into());
        let choices: Vec<crate::OutputDevice> = listed
            .map(|list| &list.items[..])
            .unwrap_or_default()
            .iter()
            .map(|item| crate::OutputDevice { id: item.id.as_str().into(), name: item.name.as_str().into(), detail: item.detail.as_str().into(), icon: self.list.0.into(), default: item.on })
            .collect();
        let model = data.get_choices();
        // In place, so that a press on a row survives a refresh.
        match model.as_any().downcast_ref::<VecModel<crate::OutputDevice>>() {
            Some(rows) => crate::notch::models::sync(rows, choices),
            None => data.set_choices(Rc::new(VecModel::from(choices)).into()),
        }
        let output = self.system.output.as_deref().map(crate::media::describe);
        data.set_output_icon(output.as_ref().map_or("airplay", |output| output.icon).into());
        data.set_output_name(output.map_or_else(|| "No speakers".into(), |output| output.name).into());
        data.set_undoable(!self.history.is_empty());
        data.set_volume(self.levels.values.get("vol").copied().unwrap_or(0.));
        data.set_volume_known(self.system.volume.is_some());
        let devices: Vec<ControlDevice> = self
            .system
            .battery
            .map(|battery| ControlDevice { icon: "batt".into(), name: "Battery".into(), detail: battery.detail().into(), percent: i32::from(battery.percent), charging: battery.charging })
            .into_iter()
            .collect();
        let model = data.get_devices();
        let same = model.row_count() == devices.len() && devices.iter().enumerate().all(|(index, device)| model.row_data(index).as_ref() == Some(device));
        if !same {
            data.set_devices(Rc::new(VecModel::from(devices)).into());
        }
    }
}
