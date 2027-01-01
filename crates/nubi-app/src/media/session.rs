//! Now-playing state from Windows media controls (GlobalSystemMediaTransportControls, the same
//! source as the Windows volume flyout). Runs on its own thread; WinRT calls block there.
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub rate: f32,
    /// Seconds at `at`.
    pub position: f32,
    /// Seconds; 0 when the app does not say.
    pub duration: f32,
}

impl Track {
    pub fn position_after(&self, elapsed: f32) -> f32 {
        let position = self.position + if self.playing { elapsed * self.rate } else { 0. };
        if self.duration > 0. { position.clamp(0., self.duration) } else { position.max(0.) }
    }
}

/// Retain a monotonic anchor when a browser repeats an unchanged timeline report.
#[derive(Default)]
struct Clock {
    sample: Option<(f32, i64)>,
    position: f32,
    at: Option<Instant>,
    playing: bool,
    rate: f32,
}
impl Clock {
    fn update(&mut self, raw: f32, updated: i64, now_ticks: i64, now: Instant, playing: bool, rate: f32) -> f32 {
        let elapsed = self.at.map_or(0., |at| now.duration_since(at).as_secs_f32());
        let predicted = self.position + if self.playing { elapsed * self.rate } else { 0. };
        let sample = (raw, updated);
        let position = if self.sample == Some(sample) {
            predicted
        } else {
            let age = (now_ticks.saturating_sub(updated)) as f64 / 10_000_000.;
            raw + if playing && updated > 0 && (0. ..3600.).contains(&age) { age as f32 * rate } else { 0. }
        };
        self.sample = Some(sample);
        self.position = position;
        self.at = Some(now);
        self.playing = playing;
        self.rate = rate;
        position
    }
}

/// Album art as RGBA pixels.
#[derive(Clone)]
pub struct Art {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub enum Update {
    /// `None` when nothing is playing or paused in any app.
    Track(Option<Track>, Instant),
    /// Art for the current track, sent after its `Track`.
    Art(Option<Art>),
}

pub enum Command {
    PlayPause,
    /// Play, or pause.
    Play(bool),
    Next,
    Previous,
    /// Seconds.
    Seek(f32),
}

pub struct Media {
    pub commands: Sender<Command>,
    pub updates: Receiver<Update>,
}

const POLL: Duration = Duration::from_millis(500);
/// 100 ns ticks between 1601-01-01 (Windows time) and 1970-01-01.
const EPOCH_TICKS: i64 = 116_444_736_000_000_000;

pub fn start() -> Media {
    let (commands, command_rx) = mpsc::channel();
    let (update_tx, updates) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new().name("nubi-media".into()).spawn(move || run(&command_rx, &update_tx)) {
        eprintln!("[nubi] media worker not started: {error}");
    }
    Media { commands, updates }
}

fn run(commands: &Receiver<Command>, updates: &Sender<Update>) {
    let _com = crate::controls::Com::init();
    let manager = match Manager::RequestAsync().and_then(|operation| operation.join()) {
        Ok(manager) => manager,
        Err(error) => {
            eprintln!("[nubi] media controls unavailable: {error}");
            return;
        }
    };
    let mut last: Option<Track> = None;
    let mut art_key = String::new();
    let mut clock = Clock::default();
    loop {
        match commands.recv_timeout(POLL) {
            Ok(command) => {
                if let Ok(session) = manager.GetCurrentSession() {
                    let result = match command {
                        Command::PlayPause => session.TryTogglePlayPauseAsync(),
                        Command::Play(true) => session.TryPlayAsync(),
                        Command::Play(false) => session.TryPauseAsync(),
                        Command::Next => session.TrySkipNextAsync(),
                        Command::Previous => session.TrySkipPreviousAsync(),
                        Command::Seek(seconds) => session.TryChangePlaybackPositionAsync((f64::from(seconds) * 10_000_000.) as i64),
                    };
                    let _ = result.and_then(|operation| operation.join());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let session = manager.GetCurrentSession().ok();
        let track = session.as_ref().and_then(|session| read(session, &mut clock, last.as_ref()));
        // Timeline positions only move on their own while playing, so a changed position while
        // paused (a seek) or any other field change is news; a playing clock is extrapolated by the UI.
        let changed = match (&last, &track) {
            (Some(old), Some(new)) => {
                let expected = if old.playing { old.position_after(POLL.as_secs_f32()) } else { old.position };
                Track { position: 0., ..old.clone() } != Track { position: 0., ..new.clone() } || (new.position - expected).abs() > 1.5
            }
            (None, None) => false,
            _ => true,
        };
        if (changed || track.as_ref().is_some_and(|track| track.playing))
            && updates.send(Update::Track(track.clone(), Instant::now())).is_err()
        {
            return;
        }
        let key = track.as_ref().map(|track| format!("{}\n{}\n{}", track.app, track.title, track.artist)).unwrap_or_default();
        if key != art_key {
            art_key = key;
            let art = session.as_ref().filter(|_| track.is_some()).and_then(art);
            if updates.send(Update::Art(art)).is_err() {
                return;
            }
        }
        last = track;
    }
}

fn read(session: &Session, clock: &mut Clock, previous: Option<&Track>) -> Option<Track> {
    let properties = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = properties.Title().ok()?.to_string();
    if title.is_empty() {
        return None;
    }
    let playback = session.GetPlaybackInfo().ok()?;
    let status = playback.PlaybackStatus().ok()?;
    let rate = playback.PlaybackRate().and_then(|rate| rate.Value()).ok()
        .filter(|rate| rate.is_finite() && *rate >= 0.).unwrap_or(1.) as f32;
    let app = session.SourceAppUserModelId().map(|id| id.to_string()).unwrap_or_default();
    let artist = properties.Artist().map(|text| text.to_string()).unwrap_or_default();
    if previous.is_none_or(|old| old.app != app || old.title != title || old.artist != artist) {
        *clock = Clock::default();
    }
    let playing = status == Status::Playing;
    let (mut position, mut duration) = (0., 0.);
    if let Ok(timeline) = session.GetTimelineProperties() {
        let seconds = |ticks: i64| ticks as f32 / 10_000_000.;
        duration = timeline.EndTime().map(|time| seconds(time.Duration)).unwrap_or(0.);
        position = timeline.Position().map(|time| seconds(time.Duration)).unwrap_or(0.);
        let updated = timeline.LastUpdatedTime().map(|time| time.UniversalTime).unwrap_or(0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH)
            .map_or(0, |since| (since.as_nanos() / 100) as i64) + EPOCH_TICKS;
        position = clock.update(position, updated, now, Instant::now(), playing, rate);
        if duration > 0. {
            position = position.clamp(0., duration);
        }
    }
    Some(Track {
        app,
        title,
        artist,
        album: properties.AlbumTitle().map(|text| text.to_string()).unwrap_or_default(),
        playing,
        rate,
        position,
        duration,
    })
}

fn art(session: &Session) -> Option<Art> {
    let properties = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let stream = properties.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = u32::try_from(stream.Size().ok()?).ok().filter(|size| *size > 0 && *size < 16 << 20)?;
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let image = image::load_from_memory(&bytes).ok()?;
    // Spotify and others add letterbox bars to square art; the notch shows it at 112px, so 256px is plenty.
    let image = image.thumbnail(256, 256).to_rgba8();
    Some(Art { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_browser_timeline_advances_at_rate_pauses_and_seeks() {
        let now = Instant::now();
        let mut clock = Clock::default();
        let mut sample = |raw, seconds, playing, rate| clock.update(raw, 0, 0,
            now + Duration::from_secs(seconds), playing, rate);
        assert_eq!(sample(10., 0, true, 2.), 10.);
        assert_eq!(sample(10., 5, true, 2.), 20.);
        assert_eq!(sample(10., 6, false, 2.), 22.);
        assert_eq!(sample(10., 20, false, 2.), 22.);
        assert_eq!(sample(10., 21, true, 0.5), 22.);
        assert_eq!(sample(10., 25, true, 0.5), 24.);
        assert_eq!(sample(50., 26, true, 0.5), 50.);
        let lines = super::super::lyrics::parse("[00:10]a\n[00:20]b\n[00:50]c");
        assert_eq!(super::super::lyrics::current(&lines, sample(50., 28, true, 0.5)), Some(2));
    }

    #[test]
    fn dated_timeline_and_ui_clock_apply_rate_and_duration() {
        let mut clock = Clock::default();
        let position = clock.update(10., EPOCH_TICKS, EPOCH_TICKS + 50_000_000,
            Instant::now(), true, 0.5);
        assert_eq!(position, 12.5);
        let track = Track { position, playing: true, rate: 0.5, duration: 15., ..Track::default() };
        assert_eq!(track.position_after(2.), 13.5);
        assert_eq!(track.position_after(100.), 15.);
        assert_eq!(Track { playing: false, ..track }.position_after(100.), 12.5);
    }
}
