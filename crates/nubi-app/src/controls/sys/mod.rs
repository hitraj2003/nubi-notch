//! Windows back ends for the Controls tab (stage B): volume, mute and output name (Core Audio),
//! brightness (WMI for built-in panels, DDC/CI for an external primary monitor), and laptop
//! battery and Energy saver state (`GetSystemPowerStatus`).
//!
//! Everything runs on one worker thread with COM in the multithreaded apartment, so slow calls
//! (WMI, DDC/CI) never stall the UI. The UI sends commands; the worker polls and sends back a
//! full `State` whenever something changed.
pub(crate) mod audio;
pub use audio::Com;
mod brightness;
pub mod net;
pub mod power;
pub mod toggles;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    /// On mains power, charging or full.
    pub plugged: bool,
    /// Time left on battery, rounded down so it does not change on every read.
    pub minutes: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    /// 0..100, or `None` when there is no output device.
    pub volume: Option<f32>,
    pub muted: bool,
    pub output: Option<String>,
    /// 0..100, or `None` when the screen brightness cannot be changed.
    pub brightness: Option<f32>,
    /// `None` on a PC without a battery.
    pub battery: Option<Battery>,
    pub saver: bool,
    /// Connected Wi-Fi network and Bluetooth device names.
    pub network: Option<String>,
    pub bluetooth: Option<String>,
    /// The networks or devices under the open tile.
    pub list: Option<net::List>,
}

pub enum Command {
    Volume(f32),
    Mute(bool),
    Brightness(f32),
    /// Keep the list of "wifi" or "bt" up to date. Empty: no list is open.
    List(&'static str),
    /// Join a saved network, by the name of its profile.
    Join(String),
}

pub struct Sys {
    pub commands: Sender<Command>,
    pub states: Receiver<State>,
}

/// How often the worker reads the system state when no command arrives.
const POLL: Duration = Duration::from_millis(400);
/// Brightness reads are slow (WMI, DDC/CI), so they run less often.
const BRIGHTNESS_POLL: Duration = Duration::from_secs(2);
/// After a change, keep reporting the value the user chose for this long, so a slow back end
/// does not pull a slider back while it is being dragged.
const HOLD: Duration = Duration::from_millis(1200);
/// A network that is not joined by then will not be.
const JOIN: Duration = Duration::from_secs(12);

pub fn start() -> Sys {
    let (commands, command_rx) = mpsc::channel();
    let (state_tx, states) = mpsc::channel();
    if let Err(error) = std::thread::Builder::new().name("nubi-controls".into()).spawn(move || run(&command_rx, &state_tx)) {
        eprintln!("[nubi] controls worker not started: {error}");
    }
    Sys { commands, states }
}

fn run(commands: &Receiver<Command>, states: &Sender<State>) {
    let _com = audio::Com::init();
    let mut sound = audio::Audio::default();
    let mut screen = brightness::Brightness::default();
    let mut last: Option<State> = None;
    let mut held_volume: Option<(f32, Instant)> = None;
    let mut held_brightness: Option<Instant> = None;
    let mut brightness = None;
    let (mut network, mut bluetooth) = (None, None);
    let mut next_brightness = Instant::now();
    let (mut open, mut list, mut next_list) = ("", None::<net::List>, Instant::now());
    // The network that is being joined, and whether Windows refused at once.
    let mut joining: Option<(String, Instant, bool)> = None;
    loop {
        let first = match commands.recv_timeout(POLL) {
            Ok(command) => Some(command),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Coalesce a burst of commands (slider drags, wheel spins) into the last value of each kind.
        let (mut volume, mut mute, mut level) = (None, None, None);
        for command in first.into_iter().chain(commands.try_iter()) {
            match command {
                Command::Volume(value) => volume = Some(value),
                Command::Mute(value) => mute = Some(value),
                Command::Brightness(value) => level = Some(value),
                Command::List(kind) => {
                    (open, list, next_list) = (kind, None, Instant::now());
                    if kind == "wifi" {
                        net::scan();
                    }
                }
                Command::Join(profile) => {
                    let refused = !net::join(&profile);
                    joining = Some((profile, Instant::now(), refused));
                    next_list = Instant::now();
                }
            }
        }
        let now = Instant::now();
        if let Some(value) = volume {
            sound.set_volume(value);
            held_volume = Some((value, now));
        }
        if let Some(value) = mute {
            sound.set_mute(value);
        }
        if let Some(value) = level {
            screen.set(value);
            brightness = Some(value);
            held_brightness = Some(now);
        }

        let held = held_brightness.is_some_and(|at| now.duration_since(at) < HOLD);
        if !held && now >= next_brightness {
            brightness = screen.get();
            network = net::wifi();
            bluetooth = net::bluetooth();
            next_brightness = now + BRIGHTNESS_POLL;
        }
        if open.is_empty() {
            joining = None;
        } else if now >= next_list {
            let mut latest = if open == "wifi" { net::networks() } else { net::devices() };
            joining = joining.filter(|(_, since, _)| now.duration_since(*since) < JOIN * 2);
            if let Some((profile, since, refused)) = &joining {
                if let Some(item) = latest.items.iter_mut().find(|item| item.id == *profile && !item.on) {
                    item.detail = if *refused || now.duration_since(*since) > JOIN { "Could not connect" } else { "Connecting…" }.into();
                }
            }
            // Rows keep their place while the list is open, or a click could join the wrong network. New ones go to the end.
            if let Some(before) = &list {
                latest.items.sort_by_key(|item| before.items.iter().position(|old| old.id == item.id).unwrap_or(usize::MAX));
            }
            list = Some(latest);
            next_list = now + BRIGHTNESS_POLL;
        }
        let reading = sound.read();
        let (battery, saver) = power::read();
        let mut state = State {
            volume: reading.as_ref().map(|reading| reading.volume),
            muted: reading.as_ref().is_some_and(|reading| reading.muted),
            output: reading.map(|reading| reading.name),
            brightness,
            battery,
            saver,
            network: network.clone(),
            bluetooth: bluetooth.clone(),
            list: list.clone(),
        };
        if let Some((value, at)) = held_volume {
            if now.duration_since(at) < HOLD {
                state.volume = state.volume.map(|_| value);
            } else {
                held_volume = None;
            }
        }
        if last.as_ref() != Some(&state) {
            if states.send(state.clone()).is_err() {
                return;
            }
            last = Some(state);
        }
    }
}
