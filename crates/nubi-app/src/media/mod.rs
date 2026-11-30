//! Music tab (Controls stage C): the track playing in any app, its controls, and synced lyrics.
//! The tab shows only while an app reports a track (`MediaData.active`).
mod lyrics;
mod output;
mod session;

use crate::{MediaData, MediaLine, NotchWindow, OutputApp, OutputDevice};
use lyrics::{Lyrics, Query};
use session::{Command, Track, Update};
use slint::{ComponentHandle, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

/// `MediaData.lyrics-state` values.
const LOADING: i32 = 0;
const SYNCED: i32 = 1;
const PLAIN: i32 = 2;
const NONE: i32 = 3;
const OFF: i32 = 4;
const INSTRUMENTAL: i32 = 5;

type Found = (Query, Lyrics);

pub struct Music {
    commands: Sender<Command>,
    track: Option<(Track, Instant)>,
    query: Option<Query>,
    lyrics: Lyrics,
    found_tx: Sender<Found>,
    found_rx: Receiver<Found>,
    lines: Rc<VecModel<MediaLine>>,
    output: output::Output,
    output_state: output::State,
    /// Ticks since the last sound output refresh.
    output_age: u32,
    timer: Option<slint::Timer>,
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
            output_state: output::State::default(),
            output_age: 0,
            timer: None,
        }));
        let data = ui.global::<MediaData>();
        data.set_lines(this.borrow().lines.clone().into());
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
        data.on_set_app_volume(move |name, volume| {
            let _ = owner.borrow().output.commands.send(output::Command::SetVolume(name.to_string(), volume));
        });
        let owner = this.clone();
        data.on_set_app_mute(move |name, muted| {
            let _ = owner.borrow().output.commands.send(output::Command::SetMute(name.to_string(), muted));
        });

        let updates = media.updates;
        let owner = this.clone();
        let weak = ui.as_weak();
        let timer = slint::Timer::default();
        // 50 ms keeps the lyric sweep and the progress bar smooth.
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(50), move || {
            let (Some(ui), Ok(mut this)) = (weak.upgrade(), owner.try_borrow_mut()) else { return };
            for update in updates.try_iter() {
                match update {
                    Update::Track(track, at) => this.set_track(&ui, track.map(|track| (track, at))),
                    Update::Art(art) => {
                        let data = ui.global::<MediaData>();
                        match art {
                            Some(art) => {
                                let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(art.width, art.height);
                                buffer.make_mut_bytes().copy_from_slice(&art.rgba);
                                data.set_art(slint::Image::from_rgba8(buffer));
                                data.set_has_art(true);
                            }
                            None => data.set_has_art(false),
                        }
                    }
                }
            }
            let found: Vec<Found> = this.found_rx.try_iter().collect();
            for (query, lyrics) in found {
                if this.query.as_ref() == Some(&query) {
                    this.set_lyrics(&ui, lyrics, false);
                }
            }
            this.tick_output(&ui);
            this.tick(&ui);
        });
        this.borrow_mut().timer = Some(timer);
        this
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

    /// Moves the clock, the current lyric line and its sweep.
    /// Applies sound output updates; refreshes once a second while the panel is open.
    fn tick_output(&mut self, ui: &NotchWindow) {
        let data = ui.global::<MediaData>();
        if let Some(state) = self.output.states.try_iter().last() {
            if state != self.output_state {
                let devices: Vec<OutputDevice> = state
                    .devices
                    .iter()
                    .map(|device| OutputDevice { id: device.id.as_str().into(), name: device.name.as_str().into(), default: device.default })
                    .collect();
                let apps: Vec<OutputApp> = state
                    .apps
                    .iter()
                    .map(|app| OutputApp { name: app.name.as_str().into(), volume: app.volume, muted: app.muted })
                    .collect();
                data.set_devices(Rc::new(VecModel::from(devices)).into());
                data.set_apps(Rc::new(VecModel::from(apps)).into());
                self.output_state = state;
            }
        }
        if !data.get_show_output() || !data.get_active() {
            return;
        }
        self.output_age += 1;
        // 20 ticks of 50 ms.
        if self.output_age >= 20 {
            self.output_age = 0;
            let _ = self.output.commands.send(output::Command::Refresh);
        }
    }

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
    #[test]
    fn app_names() {
        assert_eq!(super::app_name("Spotify.exe"), "Spotify");
        assert_eq!(super::app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(super::app_name("foobar2000.exe"), "foobar2000");
    }
}
