//! Music tab (Controls stage C): the track playing in any app, its controls, and synced lyrics.
//! The tab shows only while an app reports a track (`MediaData.active`).
mod lyrics;
mod output;
pub(crate) mod phone;
mod session;

use crate::{MediaData, MediaLine, NotchWindow, OutputApp, OutputDevice};
use lyrics::{Lyrics, Query};
pub(crate) use output::describe;
use session::{Command, Track, Update};
use slint::{ComponentHandle, Model, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// `MediaData.lyrics-state` values.
const LOADING: i32 = 0;
const SYNCED: i32 = 1;
const PLAIN: i32 = 2;
const NONE: i32 = 3;
const OFF: i32 = 4;
const INSTRUMENTAL: i32 = 5;

/// How long a volume the user just set wins over older readings from Windows.
const HOLD: Duration = Duration::from_millis(1200);

type Found = (Query, Lyrics);

/// Updates a list in place. Replacing the model would rebuild its rows and drop a slider mid-drag.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (index, row) in rows.into_iter().enumerate() {
        match model.row_data(index) {
            None => model.push(row),
            Some(old) if old != row => model.set_row_data(index, row),
            Some(_) => {}
        }
    }
}

pub struct Music {
    commands: Sender<Command>,
    track: Option<(Track, Instant)>,
    query: Option<Query>,
    lyrics: Lyrics,
    found_tx: Sender<Found>,
    found_rx: Receiver<Found>,
    lines: Rc<VecModel<MediaLine>>,
    output: output::Output,
    devices: Rc<VecModel<OutputDevice>>,
    apps: Rc<VecModel<OutputApp>>,
    /// When the user last moved an app volume or mute.
    app_set: Option<Instant>,
    /// Ticks since the last sound output refresh.
    output_age: u32,
    updates: Receiver<Update>,
    /// The cover of the song and the word a phone asks for it with.
    art: Option<(String, session::Art)>,
    told: Option<phone::Told>,
    /// When the outputs are read again for a phone.
    phone_read: Instant,
}

impl Music {
    pub fn connect(ui: &NotchWindow) -> Rc<RefCell<Self>> {
        let media = session::start();
        let (found_tx, found_rx) = mpsc::channel();
        let this = Rc::new(RefCell::new(Self {
            commands: media.commands,
            track: None,
            query: None,
            lyrics: Lyrics::None,
            found_tx,
            found_rx,
            lines: Rc::new(VecModel::default()),
            output: output::start(),
            devices: Rc::new(VecModel::default()),
            apps: Rc::new(VecModel::default()),
            app_set: None,
            output_age: 0,
            updates: media.updates,
            art: None,
            told: None,
            phone_read: Instant::now(),
        }));
        let data = ui.global::<MediaData>();
        data.set_lines(this.borrow().lines.clone().into());
        data.set_devices(this.borrow().devices.clone().into());
        data.set_apps(this.borrow().apps.clone().into());
        let send = |command: fn() -> Command| {
            let this = this.clone();
            move || {
                let _ = this.borrow().commands.send(command());
            }
        };
        data.on_play_pause(send(|| Command::PlayPause));
        data.on_next(send(|| Command::Next));
        data.on_previous(send(|| Command::Previous));
        let owner = this.clone();
        data.on_seek(move |seconds| {
            let _ = owner.borrow().commands.send(Command::Seek(seconds.max(0.)));
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_open_sound_output(move || {
            let Some(ui) = weak.upgrade() else { return };
            let data = ui.global::<MediaData>();
            let open = !data.get_show_output();
            data.set_show_output(open);
            if open {
                data.set_show_lyrics(false);
                let _ = owner.borrow().output.commands.send(output::Command::Refresh);
            }
        });
        data.on_open_sound_settings(|| crate::controls::open_uri("ms-settings:sound"));
        let owner = this.clone();
        data.on_set_default_device(move |id| {
            let _ = owner.borrow().output.commands.send(output::Command::SetDefault(id.to_string()));
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_use_next_device(move || {
            let Some(ui) = weak.upgrade() else { return };
            let this = owner.borrow();
            let mut devices: Vec<OutputDevice> = this.devices.iter().collect();
            let Some(next) = next_device(&devices) else { return };
            for (index, device) in devices.iter_mut().enumerate() {
                device.default = index == next;
            }
            let _ = this.output.commands.send(output::Command::SetDefault(devices[next].id.to_string()));
            show_devices(&ui, &this.devices, devices);
        });
        let owner = this.clone();
        data.on_set_app_volume(move |name, volume| {
            let mut this = owner.borrow_mut();
            this.change_app(&name, |app| app.volume = volume);
            let _ = this.output.commands.send(output::Command::SetVolume(name.to_string(), volume));
        });
        let owner = this.clone();
        data.on_set_app_mute(move |name, muted| {
            let mut this = owner.borrow_mut();
            this.change_app(&name, |app| app.muted = muted);
            let _ = this.output.commands.send(output::Command::SetMute(name.to_string(), muted));
        });

        this
    }

    /// From the main loop: every 50 ms while the notch is open, which keeps the lyric sweep and the progress bar smooth.
    pub fn poll(&mut self, ui: &NotchWindow) {
        let updates: Vec<Update> = self.updates.try_iter().collect();
        for update in updates {
            match update {
                Update::Track(track, at) => self.set_track(ui, track.map(|track| (track, at))),
                Update::Art(art) => {
                    self.art = art.clone().map(|art| (phone::word(&art), art));
                    match art {
                        Some(art) => show_cover(ui, art.width, art.height, art.rgba),
                        None => ui.global::<MediaData>().set_has_art(false),
                    }
                }
            }
        }
        let found: Vec<Found> = self.found_rx.try_iter().collect();
        for (query, lyrics) in found {
            if self.query.as_ref() == Some(&query) {
                self.set_lyrics(ui, lyrics, false);
            }
        }
        self.tick_output(ui);
        self.tick(ui);
    }

    fn set_track(&mut self, ui: &NotchWindow, track: Option<(Track, Instant)>) {
        let data = ui.global::<MediaData>();
        data.set_active(track.is_some());
        if let Some((track, _)) = &track {
            data.set_title(track.title.as_str().into());
            data.set_artist(track.artist.as_str().into());
            data.set_app(app_name(&track.app).into());
            data.set_playing(track.playing);
            data.set_duration(track.duration);
            let query = Query {
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                seconds: track.duration.round() as u32,
            };
            let new_song = self.query.as_ref().is_none_or(|old| old.title != query.title || old.artist != query.artist);
            if new_song {
                self.query = Some(query.clone());
                let online = nubi_core::settings::load().lyrics_online;
                // Browser videos often report no artist; the title alone still finds most songs.
                if online && !query.title.trim().is_empty() {
                    self.set_lyrics(ui, Lyrics::None, true);
                    let sender = self.found_tx.clone();
                    let _ = std::thread::Builder::new().name("nubi-lyrics".into()).spawn(move || {
                        let lyrics = lyrics::fetch(&query);
                        let _ = sender.send((query, lyrics));
                    });
                } else {
                    self.set_lyrics(ui, Lyrics::None, false);
                    if !online {
                        data.set_lyrics_state(OFF);
                    }
                }
            }
        } else {
            self.query = None;
        }
        self.track = track;
    }

    fn set_lyrics(&mut self, ui: &NotchWindow, lyrics: Lyrics, loading: bool) {
        let data = ui.global::<MediaData>();
        let (state, rows): (i32, Vec<MediaLine>) = match &lyrics {
            _ if loading => (LOADING, Vec::new()),
            Lyrics::Synced(lines) => (SYNCED, lines.iter().map(|line| MediaLine { at: line.at, text: line.text.as_str().into() }).collect()),
            Lyrics::Plain(lines) => (PLAIN, lines.iter().map(|text| MediaLine { at: -1., text: text.as_str().into() }).collect()),
            Lyrics::Instrumental => (INSTRUMENTAL, Vec::new()),
            Lyrics::None => (NONE, Vec::new()),
        };
        self.lines.set_vec(rows);
        data.set_lyrics_state(state);
        data.set_current_line(-1);
        data.set_line_progress(0.);
        self.lyrics = lyrics;
    }

    /// Shows an app's new level at once, before Windows confirms it.
    fn change_app(&mut self, name: &str, change: impl FnOnce(&mut OutputApp)) {
        self.app_set = Some(Instant::now());
        let Some((index, mut app)) = self.apps.iter().enumerate().find(|(_, app)| app.name == name) else { return };
        change(&mut app);
        self.apps.set_row_data(index, app);
    }

    /// Applies sound output updates; refreshes while the Music or Controls tab is open.
    fn tick_output(&mut self, ui: &NotchWindow) {
        let data = ui.global::<MediaData>();
        if let Some(state) = self.output.states.try_iter().last() {
            let devices = state.devices.into_iter();
            show_devices(ui, &self.devices, named(devices.map(|device| (device.id, device.name, device.default))));
            if self.app_set.is_none_or(|at| at.elapsed() >= HOLD) {
                let apps = state.apps.into_iter();
                sync(&self.apps, apps.map(|app| OutputApp { name: app.name.into(), volume: app.volume, muted: app.muted }).collect());
            }
        }
        let (shown, list) = match ui.get_tab() {
            4 => (true, ui.global::<crate::ControlsData>().get_list() == "output"),
            5 => (data.get_active(), data.get_show_output()),
            _ => (false, false),
        };
        if !ui.get_opened() || !shown {
            // Read at once when the tab opens.
            self.output_age = u32::MAX;
            return;
        }
        self.output_age = self.output_age.saturating_add(1);
        // Ticks of 50 ms: every second with a list open, else every two.
        if self.output_age >= if list { 20 } else { 40 } {
            self.output_age = 0;
            let _ = self.output.commands.send(output::Command::Refresh);
        }
    }

    /// Moves the clock, the current lyric line and its sweep.
    fn tick(&self, ui: &NotchWindow) {
        let Some((track, at)) = &self.track else { return };
        let data = ui.global::<MediaData>();
        let position = track.position_after(at.elapsed().as_secs_f32());
        data.set_position(position);
        if let Lyrics::Synced(lines) = &self.lyrics {
            let index = lyrics::current(lines, position);
            data.set_current_line(index.map_or(-1, |index| i32::try_from(index).unwrap_or(-1)));
            let progress = index.map_or(0., |index| {
                let start = lines[index].at;
                let end = lines.get(index + 1).map_or(track.duration.max(start + 4.), |next| next.at);
                // The sweep ends a little before the next line, so the line reads complete.
                ((position - start) / ((end - start) * 0.85).max(0.2)).clamp(0., 1.)
            });
            data.set_line_progress(progress);
        }
    }
}

/// Shows a cover at each size the player draws. The software renderer scales roughly and clips
/// square, so the sizes are made here, with round corners.
pub(crate) fn show_cover(ui: &NotchWindow, width: u32, height: u32, rgba: Vec<u8>) {
    let data = ui.global::<MediaData>();
    let Some(cover) = image::RgbaImage::from_raw(width, height, rgba).filter(|_| width > 0 && height > 0) else {
        data.set_has_art(false);
        return;
    };
    let scale = ui.window().scale_factor();
    let sized = |size: f32| rounded(&cover, (size * scale).round().max(1.) as u32);
    data.set_art(sized(132.));
    data.set_art_side(sized(96.));
    data.set_art_small(sized(72.));
    data.set_has_art(true);
}

/// The middle square of `cover`, `size` pixels wide.
fn rounded(cover: &image::RgbaImage, size: u32) -> slint::Image {
    use image::imageops::{crop_imm, resize, FilterType};
    let side = cover.width().min(cover.height());
    let middle = crop_imm(cover, (cover.width() - side) / 2, (cover.height() - side) / 2, side, side).to_image();
    let mut square = resize(&middle, size, size, FilterType::Triangle);
    // 12px on a 64px cover.
    let radius = size as f32 * 12. / 64.;
    // Distance past the start of the corner, from the nearest edge.
    let past = |at: u32| (radius - (at.min(size - 1 - at) as f32 + 0.5)).max(0.);
    for (x, y, pixel) in square.enumerate_pixels_mut() {
        let covered = (radius + 0.5 - past(x).hypot(past(y))).clamp(0., 1.);
        pixel.0[3] = (f32::from(pixel.0[3]) * covered) as u8;
    }
    slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(square.as_raw(), size, size))
}

/// The output a click on "next" picks, or `None` when there is no other one.
fn next_device(devices: &[OutputDevice]) -> Option<usize> {
    let now = devices.iter().position(|device| device.default)?;
    (devices.len() > 1).then(|| (now + 1) % devices.len())
}

/// Rows for the outputs Windows reports: id, Windows name, in use.
fn named(devices: impl Iterator<Item = (String, String, bool)>) -> Vec<OutputDevice> {
    devices
        .map(|(id, full, default)| {
            let said = describe(&full);
            OutputDevice { id: id.into(), name: said.name.into(), detail: said.detail.into(), icon: said.icon.into(), default }
        })
        .collect()
}

/// Headphones for music and for calls can share a name; the detail tells them apart.
fn label(device: &OutputDevice, all: &[OutputDevice]) -> slint::SharedString {
    let shared = all.iter().filter(|other| other.name == device.name).count() > 1;
    if shared && !device.detail.is_empty() { slint::format!("{} ({})", device.name, device.detail) } else { device.name.clone() }
}

fn show_devices(ui: &NotchWindow, model: &VecModel<OutputDevice>, devices: Vec<OutputDevice>) {
    let label = |device: &OutputDevice| label(device, &devices);
    let data = ui.global::<MediaData>();
    let now = devices.iter().find(|device| device.default);
    data.set_device(now.map(label).unwrap_or_default());
    data.set_device_icon(now.map_or_else(|| "airplay".into(), |device| device.icon.clone()));
    data.set_next_device(next_device(&devices).map(|index| label(&devices[index])).unwrap_or_default());
    sync(model, devices);
}

/// Friendly name for an app user model id like `Spotify.exe` or
/// `Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic`.
fn app_name(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    for (needle, name) in [
        ("spotify", "Spotify"),
        ("zunemusic", "Media Player"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("brave", "Brave"),
        ("firefox", "Firefox"),
        ("vlc", "VLC"),
        ("applemusic", "Apple Music"),
        ("itunes", "iTunes"),
        ("tidal", "TIDAL"),
        ("deezer", "Deezer"),
        ("youtube", "YouTube Music"),
    ] {
        if lower.contains(needle) {
            return name.into();
        }
    }
    let base = id.rsplit(['\\', '/', '!']).next().unwrap_or(id);
    base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_volume_follows_the_whole_drag_and_escape_closes_the_panel() {
        use crate::ui_test::*;
        let _window = window(720, 700);
        let ui = NotchWindow::new().unwrap();
        ui.global::<crate::Theme>().set_reduced(true);
        let data = ui.global::<MediaData>();
        data.set_active(true);
        data.set_show_output(true);
        let app = |volume| OutputApp { name: "Player".into(), volume, muted: false };
        let apps = Rc::new(VecModel::from(vec![app(50.)]));
        data.set_apps(apps.clone().into());
        let levels = Rc::new(RefCell::new(Vec::new()));
        let log = levels.clone();
        // Windows reports a fresh list after every change, as the worker does.
        data.on_set_app_volume(move |_, volume| {
            log.borrow_mut().push(volume.round() as i32);
            sync(&apps, vec![app(volume)]);
        });
        ui.set_ready(true);
        ui.set_opened(true);
        ui.set_view_mode(3);
        ui.set_tab(5);
        ui.set_open_height(400.);
        ui.set_along(ui.get_open_width());
        ui.set_depth(400.);
        ui.show().unwrap();
        settle(&ui);
        let (at, width, height) = tab_to(&ui, "Player volume");
        let point = |part: f32| slint::LogicalPosition::new(at.x + width * part, at.y + height / 2.);
        press(&ui, point(0.2));
        for part in [0.4, 0.6, 0.8] {
            drag(&ui, point(part));
        }
        release(&ui, point(0.8));
        let mut seen = levels.take();
        seen.dedup();
        assert_eq!(seen, [20, 40, 60, 80]);
        tab_to(&ui, "Player volume");
        key(&ui, slint::platform::Key::RightArrow);
        assert_eq!(levels.take(), [82]);
        key(&ui, slint::platform::Key::Escape);
        assert!(!data.get_show_output());
        assert_eq!(focused_label(&ui), "Sound output", "focus returns to the opener");
        ui.hide().unwrap();
    }

    #[test]
    fn next_device_wraps_and_needs_another_device() {
        let device = |name: &str, default| OutputDevice { id: name.into(), name: name.into(), default, ..Default::default() };
        assert_eq!(next_device(&[]), None);
        assert_eq!(next_device(&[device("A", true)]), None);
        assert_eq!(next_device(&[device("A", true), device("B", false)]), Some(1));
        assert_eq!(next_device(&[device("A", false), device("B", true)]), Some(0));
        assert_eq!(next_device(&[device("A", false), device("B", false)]), None);
    }

    #[test]
    fn app_names() {
        assert_eq!(super::app_name("Spotify.exe"), "Spotify");
        assert_eq!(super::app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(super::app_name("foobar2000.exe"), "foobar2000");
    }
}
