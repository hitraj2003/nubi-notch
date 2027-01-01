//! Music, sound outputs and lyrics for a phone.
use super::{output, session, Lyrics, Music, LOADING};
use crate::host::{NativeHost, Stage, BUSY};
use crate::{MediaData, OutputDevice};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

const READ: Duration = Duration::from_secs(5);
/// The phone counts on by itself: less than this apart is no jump.
const JUMP_MS: u64 = 2_000;
/// Live streams get longer all the time.
const LONGER_MS: u64 = 5_000;
/// The notch looks the words up at the start of a song; this long a phone waits for them.
const PATIENCE: Duration = Duration::from_secs(20);

/// What the phone was told last.
#[derive(Clone, PartialEq)]
pub(super) struct Told {
    title: String,
    artist: String,
    playing: bool,
    pos_ms: u64,
    len_ms: u64,
    at_ms: u64,
    art: String,
}
impl Told {
    /// Whether the phone comes to the same by counting on.
    fn still(&self, new: &Told) -> bool {
        let pos = self.pos_ms + if self.playing { new.at_ms.saturating_sub(self.at_ms) } else { 0 };
        // The phone stops at the end by itself.
        let pos = if self.len_ms > 0 { pos.min(self.len_ms) } else { pos };
        (&self.title, &self.artist, self.playing, &self.art) == (&new.title, &new.artist, new.playing, &new.art)
            && pos.abs_diff(new.pos_ms) <= JUMP_MS
            && self.len_ms.abs_diff(new.len_ms) <= LONGER_MS
    }
}

/// A word that is the same for the same picture.
pub(super) fn word(art: &session::Art) -> String {
    let mut hash = DefaultHasher::new();
    (art.width, &art.rgba).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

impl Music {
    /// None while nothing plays.
    pub(crate) fn show_phone(&mut self, now_ms: u64) -> Option<Value> {
        let Some((track, at)) = &self.track else {
            self.told = None;
            return None;
        };
        let ms = |seconds: f32| (f64::from(seconds.max(0.)) * 1000.) as u64;
        let new = Told {
            title: track.title.clone(),
            artist: track.artist.clone(),
            playing: track.playing,
            pos_ms: ms(track.position_after(at.elapsed().as_secs_f32())),
            len_ms: ms(track.duration),
            at_ms: now_ms,
            art: self.art.as_ref().map(|(word, _)| word.clone()).unwrap_or_default(),
        };
        if self.told.as_ref().is_none_or(|old| !old.still(&new)) {
            self.told = Some(new);
        }
        self.told.as_ref().map(|told| json!({ "title": told.title, "artist": told.artist, "playing": told.playing, "pos_ms": told.pos_ms, "len_ms": told.len_ms, "at_ms": told.at_ms, "art": told.art }))
    }

    pub(crate) fn outputs(&mut self) -> Vec<Value> {
        let now = Instant::now();
        if now >= self.phone_read {
            self.phone_read = now + READ;
            let _ = self.output.commands.send(output::Command::Refresh);
        }
        let devices: Vec<OutputDevice> = self.devices.iter().collect();
        devices.iter().map(|device| json!({ "id": device.id.as_str(), "name": super::label(device, &devices).as_str(), "on": device.default })).collect()
    }

    /// The picture with this word, if it is still the one of the song.
    pub(crate) fn cover(&self, art: &str) -> Option<image::RgbaImage> {
        let (_, art) = self.art.as_ref().filter(|(word, _)| word == art)?;
        image::RgbaImage::from_raw(art.width, art.height, art.rgba.clone())
    }
}

/// `output`, `play`, `skip` and `seek`.
pub(crate) fn act(stage: &Stage, action: &Value) -> Result<Option<String>, String> {
    if action["do"] == "output" {
        let id = action["output"].as_str().unwrap_or_default();
        let name = {
            let music = stage.music.try_borrow().map_err(|_| BUSY)?;
            let devices: Vec<OutputDevice> = music.devices.iter().collect();
            let device = devices.iter().find(|device| device.id == id).ok_or("This sound output is gone")?;
            super::label(device, &devices)
        };
        stage.ui.global::<MediaData>().invoke_set_default_device(id.into());
        return Ok(Some(format!("Sound now comes from {name}")));
    }
    let music = stage.music.try_borrow().map_err(|_| BUSY)?;
    let (track, _) = music.track.as_ref().ok_or("Nothing is playing")?;
    let command = match action["do"].as_str().unwrap_or_default() {
        // Not "the other one": a second tap can come before the first has shown.
        "play" => session::Command::Play(action["on"].as_bool().ok_or("Play or pause?")?),
        "skip" => match action["by"].as_i64() {
            Some(1) => session::Command::Next,
            Some(-1) => session::Command::Previous,
            _ => return Err("Which song?".into()),
        },
        "seek" => {
            let seconds = action["pos_ms"].as_f64().ok_or("To where?")?.max(0.) as f32 / 1000.;
            session::Command::Seek(if track.duration > 0. { seconds.min(track.duration) } else { seconds })
        }
        _ => return Err("The PC does not know that".into()),
    };
    music.commands.send(command).map_err(|_| "Windows does not let Nubi control the music")?;
    Ok(None)
}

/// The words the notch has found. Slow: it waits for them, off the UI thread. It never looks them up itself.
pub(crate) fn lyrics(host: &NativeHost) -> Result<Value, String> {
    let until = Instant::now() + PATIENCE;
    loop {
        let (loading, words) = host.on_ui(|stage| {
            let music = stage.music.try_borrow().map_err(|_| BUSY)?;
            let loading = music.track.is_some() && stage.ui.global::<MediaData>().get_lyrics_state() == LOADING;
            Ok::<_, String>((loading, timed(&music.lyrics)))
        })??;
        if !loading || Instant::now() >= until {
            return Ok(words);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Lines without a time are left out: the phone moves through them by it.
fn timed(lyrics: &Lyrics) -> Value {
    match lyrics {
        Lyrics::Synced(lines) => lines.iter().map(|line| json!({ "at_ms": (f64::from(line.at) * 1000.).round() as u64, "text": line.text })).collect(),
        _ => json!([]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::*;
    use super::*;
    pub(crate) use super::super::{output::Command as Sound, session::Command as Key};

    impl Music {
        pub(crate) fn stop_for_test(&mut self) {
            self.track = None;
        }
    }

    /// A Music that never reaches Windows. What it would do comes out of the two receivers.
    pub(crate) fn offline() -> (Music, Receiver<Command>, Receiver<output::Command>) {
        let (commands, done) = mpsc::channel();
        let (sound, sound_done) = mpsc::channel();
        let (found_tx, found_rx) = mpsc::channel();
        let device = |id: &str, default| OutputDevice { id: id.into(), name: "WH-1000XM5".into(), detail: id.into(), default, ..Default::default() };
        let music = Music {
            commands,
            track: Some((Track { title: "Night Ferry".into(), artist: "Mira Holt".into(), playing: true, rate: 1., position: 10., duration: 200., ..Default::default() }, Instant::now())),
            query: None,
            lyrics: Lyrics::None,
            found_tx,
            found_rx,
            lines: Default::default(),
            output: output::Output { commands: sound, states: mpsc::channel().1 },
            devices: Rc::new(VecModel::from(vec![device("Headphones", true), device("Headset", false)])),
            apps: Default::default(),
            app_set: None,
            output_age: 0,
            updates: mpsc::channel().1,
            art: None,
            told: None,
            phone_read: Instant::now(),
        };
        (music, done, sound_done)
    }

    #[test]
    fn the_position_is_told_again_only_when_it_jumps() {
        let (mut music, _done, _sound) = offline();
        let first = music.show_phone(1_000_000).unwrap();
        assert_eq!((first["at_ms"].as_u64(), first["len_ms"].as_u64(), first["art"].as_str()), (Some(1_000_000), Some(200_000), Some("")));
        let at = |music: &mut Music, position: f32| music.track.as_mut().unwrap().0.position = position;
        at(&mut music, 40.);
        assert_eq!(music.show_phone(1_030_000).unwrap(), first, "30 seconds later it is 30 seconds further");
        at(&mut music, 90.);
        let jumped = music.show_phone(1_031_000).unwrap();
        assert!(jumped["pos_ms"].as_u64().unwrap() >= 90_000 && jumped["at_ms"] == 1_031_000);
        music.track.as_mut().unwrap().0.playing = false;
        let paused = music.show_phone(1_032_000).unwrap();
        assert_eq!((paused["playing"].as_bool(), music.show_phone(1_099_000).unwrap()), (Some(false), paused.clone()));
        let art = session::Art { width: 1, height: 1, rgba: vec![1, 2, 3, 255] };
        let word = word(&art);
        music.art = Some((word.clone(), art));
        assert_eq!(music.show_phone(1_099_000).unwrap()["art"], word.as_str());
        assert!(music.cover(&word).is_some() && music.cover("old").is_none());
        music.track = None;
        assert!(music.show_phone(1_100_000).is_none());
    }

    #[test]
    fn outputs_with_one_name_are_told_apart() {
        let (mut music, _done, sound) = offline();
        let outputs = music.outputs();
        assert_eq!(outputs[1], json!({ "id": "Headset", "name": "WH-1000XM5 (Headset)", "on": false }));
        assert_eq!(music.outputs(), outputs);
        assert_eq!(sound.try_iter().count(), 1, "read now, and not again at once");
    }

    #[test]
    fn lyrics_need_a_time() {
        let words = timed(&Lyrics::Synced(lyrics::parse("[00:01.50]a\n[00:20]b")));
        assert_eq!(words, json!([{ "at_ms": 1500, "text": "a" }, { "at_ms": 20000, "text": "b" }]));
        assert_eq!(timed(&Lyrics::Plain(vec!["a".into()])), json!([]));
    }
}
