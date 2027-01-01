//! Starts an agent for the phone, and stops one.
//!
//! The task is never part of a command line. It is typed as a message, and only into the session that runs in the
//! terminal opened for it: the command of that terminal ends in a comment that no other one has.
use super::permitted;
use crate::host::{alert_source, NativeHost};
use nubi_core::host::{with, Host};
use nubi_core::protocol::HookMsg;
use nubi_core::state::{now_ms, Alert, Inner};
use nubi_core::{activity, folders, session_actions, settings::data_dir};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

pub const ACTIONS: &[&str] = &["start", "trust", "forget-start", "stop"];
pub const SLOW: &[&str] = &["start", "trust", "stop"];

const WAIT: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(200);
/// The phone opens the new agent in this time; then it is one of the agents.
const SHOW_RUNNING: Duration = Duration::from_secs(60);
const MAX_CHARS: usize = 4000;
/// How long the order of the folders is good for.
const ORDER_LIVES: Duration = Duration::from_secs(60);
/// How many days of notes tell which folder was used last.
const ORDER_DAYS: u64 = 14;

#[derive(Clone, Debug, PartialEq)]
enum State {
    Starting,
    Running(String),
    Failed(String),
}

struct Start {
    id: u64,
    folder: String,
    who: String,
    state: State,
    since: Instant,
}

/// What the phones started, and the folders they may use.
#[derive(Default)]
pub struct Starts {
    last: u64,
    all: Vec<Start>,
    /// Folders that exist, last used first.
    folders: Vec<String>,
    /// What `folders` was made from, and when.
    asked: Option<(Vec<String>, Instant)>,
    looking: bool,
}

impl Starts {
    fn begin(&mut self, folder: String, who: &str) -> Result<u64, String> {
        if self.all.iter().any(|start| start.state == State::Starting) {
            return Err("Another agent is starting. Wait until it is ready.".into());
        }
        self.last += 1;
        self.all.push(Start { id: self.last, folder, who: who.into(), state: State::Starting, since: Instant::now() });
        Ok(self.last)
    }

    fn set(&mut self, id: u64, state: State) {
        if let Some(start) = self.all.iter_mut().find(|start| start.id == id) {
            (start.state, start.since) = (state, Instant::now());
        }
    }

    fn forget(&mut self, id: u64) -> Result<(), String> {
        if self.all.iter().any(|start| start.id == id && start.state == State::Starting) {
            return Err("It is still starting".into());
        }
        self.all.retain(|start| start.id != id);
        Ok(())
    }

    fn shown(&mut self, now: Instant) -> Value {
        self.all.retain(|start| !matches!(start.state, State::Running(_)) || now.saturating_duration_since(start.since) < SHOW_RUNNING);
        self.all.iter().map(|start| {
            let (state, why, key) = match &start.state {
                State::Starting => ("starting", "", None),
                State::Running(key) => ("running", "", Some(key)),
                State::Failed(why) => ("failed", why.as_str(), None),
            };
            json!({ "id": start.id, "folder": start.folder, "who": start.who, "state": state, "why": why, "key": key })
        }).collect()
    }
}

/// The name of a folder for the phone. Made from the path, not from its place in a list, which can change before the tap.
fn id_of(folder: &str) -> String {
    let mut hash = std::hash::DefaultHasher::new();
    folder.replace('/', "\\").to_lowercase().hash(&mut hash);
    format!("f{:016x}", hash.finish())
}

/// Adds `folders` and `starts`.
pub fn view(host: &NativeHost, view: &mut Value) {
    let allowed = with(host, |state| state.settings.phone_folders.clone());
    let (shown, starts, look) = {
        let mut status = host.phone.status();
        let starts = &mut status.starts;
        let old = starts.asked.as_ref().is_none_or(|(from, at)| *from != allowed || at.elapsed() > ORDER_LIVES);
        let look = old && !starts.looking;
        starts.looking |= look;
        // One that was just turned off is gone at once.
        let shown: Vec<_> = starts.folders.iter().filter(|folder| allowed.contains(folder)).cloned().collect();
        (shown, starts.shown(Instant::now()), look)
    };
    view["folders"] = shown.iter().map(|folder| json!({ "id": id_of(folder), "name": folders::name(folder), "path": folder })).collect();
    view["starts"] = starts;
    if look {
        let host = host.clone();
        // Files and drives can be slow, and this is asked all the time.
        std::thread::spawn(move || {
            let used = last_used(&host);
            let found = in_order(allowed.iter().filter(|folder| std::path::Path::new(folder).is_dir()).cloned().collect(), &used);
            let mut status = host.phone.status();
            status.starts.folders = found;
            status.starts.asked = Some((allowed, Instant::now()));
            status.starts.looking = false;
        });
    }
}

/// Where agents worked, and when.
fn last_used(host: &NativeHost) -> Vec<(String, u64)> {
    let mut used: Vec<_> = with(host, |state| state.sessions.values().filter_map(|s| Some((s.cwd.clone()?, s.last_event_ms))).collect());
    for days in 0..ORDER_DAYS {
        let day = activity::local_date(now_ms().saturating_sub(days * 86_400_000));
        used.extend(activity::read(&data_dir(), day).into_iter().map(|entry| (entry.folder, entry.ended_ms)));
    }
    used
}

/// Last used first; those not used lately by name.
fn in_order(mut all: Vec<String>, used: &[(String, u64)]) -> Vec<String> {
    all.sort_by_cached_key(|folder| {
        let last = used.iter().filter(|(other, _)| folders::same(other, folder)).map(|(_, at)| *at).max().unwrap_or(0);
        (std::cmp::Reverse(last), folders::name(folder).to_lowercase())
    });
    all
}

/// The switches were asked before. The text is for "What it did today".
pub fn act(host: &NativeHost, _phone: &str, action: &Value) -> Result<(Value, Option<String>), String> {
    match action["do"].as_str().unwrap_or_default() {
        "start" => start(host, action),
        "stop" => stop(host, action["key"].as_str().unwrap_or_default()),
        "forget-start" => {
            host.phone.status().starts.forget(action["start"].as_u64().ok_or("Which start?")?)?;
            Ok((Value::Null, None))
        }
        // Nubi cannot see that question, so it never says that a start waits for it.
        _ => Err("Nubi cannot answer this from the phone. Answer it in the terminal on the PC.".into()),
    }
}

struct Wanted {
    folder: String,
    who: &'static str,
    text: String,
}

/// Only a folder that is allowed now, one of the two programs, and a text that fits.
fn wanted(state: &Inner, action: &Value) -> Result<Wanted, String> {
    let who = match action["who"].as_str() {
        Some("claude") => "claude",
        Some("codex") => "codex",
        _ => return Err("Choose Claude or Codex".into()),
    };
    let text = action["text"].as_str().unwrap_or_default().trim();
    if text.is_empty() {
        return Err("Say what it should do".into());
    }
    if text.chars().count() > MAX_CHARS {
        return Err(format!("This is too long. Keep it under {MAX_CHARS} characters."));
    }
    let id = action["folder"].as_str().unwrap_or_default();
    let folder = state.settings.phone_folders.iter().find(|folder| id_of(folder) == id).ok_or("This folder is not turned on at the PC")?;
    if !state.settings.wants(who) || state.hooks.get(who) == Some(&false) {
        return Err(format!("Nubi is not connected to {} on this PC. Turn it on there under Connections.", alert_source(who)));
    }
    Ok(Wanted { folder: folder.clone(), who, text: text.into() })
}

fn start(host: &NativeHost, action: &Value) -> Result<(Value, Option<String>), String> {
    let (wanted, before) = with(host, |state| Ok::<_, String>((wanted(state, action)?, state.sessions.keys().cloned().collect::<HashSet<_>>())))?;
    let id = host.phone.status().starts.begin(id_of(&wanted.folder), wanted.who)?;
    let mark = format!("nubi-{}-{}-{id}-", std::process::id(), now_ms());
    // "#" makes the rest a comment for PowerShell.
    if let Err(error) = session_actions::open_terminal(&wanted.folder, Some(&format!("{} #{mark}", wanted.who))) {
        host.phone.status().starts.all.retain(|start| start.id != id);
        return Err(error);
    }
    let (name, folder) = (alert_source(wanted.who), folders::name(&wanted.folder));
    host.alert(Alert {
        ts: now_ms(), provider: "nubi".into(), kind: "info".into(), title: format!("Your phone started {name}"), body: format!("In {folder}"), session_key: None, queued: false,
    });
    let host = host.clone();
    std::thread::spawn(move || {
        let state = follow(&host, &wanted, &before, WAIT, |pid| command_line(pid).is_some_and(|line| line.contains(&mark)));
        host.phone.status().starts.set(id, state);
        host.emit_state();
    });
    Ok((json!({ "start": id }), Some(format!("Started {name} in {folder}"))))
}

/// Waits for the session in the opened terminal and gives it the task.
fn follow(host: &NativeHost, wanted: &Wanted, before: &HashSet<String>, wait: Duration, ours: impl Fn(u32) -> bool) -> State {
    let until = Instant::now() + wait;
    while Instant::now() < until {
        // Asking Windows about processes happens outside the lock.
        let fresh = with(host, |state| fresh(state, wanted, before));
        if let Some((key, _)) = fresh.into_iter().find(|(_, pids)| pids.iter().any(|pid| ours(*pid))) {
            let told = with(host, |state| {
                permitted(&state.settings.phone_can, "start")?;
                if !state.settings.phone_folders.contains(&wanted.folder) {
                    return Err("This folder was turned off on the PC".into());
                }
                state.tell(&key, &wanted.text)
            });
            return told.map_or_else(State::Failed, |()| State::Running(key));
        }
        std::thread::sleep(LOOK);
    }
    State::Failed(silent(wanted))
}

/// Sessions that came after the request, of this program and in this folder, that Nubi can type into.
fn fresh(state: &Inner, wanted: &Wanted, before: &HashSet<String>) -> Vec<(String, Vec<u32>)> {
    state.sessions.values()
        .filter(|s| s.provider == wanted.who && s.action_target.is_some() && !before.contains(&s.key))
        .filter(|s| s.cwd.as_deref().is_some_and(|cwd| folders::same(cwd, &wanted.folder)))
        .map(|s| (s.key.clone(), s.pids.clone()))
        .collect()
}

fn silent(wanted: &Wanted) -> String {
    let folder = folders::name(&wanted.folder);
    if wanted.who == "codex" {
        // Codex runs its start hook with the first turn, not when it opens.
        return format!("Codex was opened in {folder}, but it may not answer Nubi before its first message. Give it the task in its terminal on the PC.");
    }
    format!("Claude was opened in {folder} but did not answer. It may ask in its terminal on the PC if you trust this folder. Answer there, then try again.")
}

/// The command line of a process of this person.
fn command_line(pid: u32) -> Option<String> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    /// `ProcessCommandLineInformation`: a UNICODE_STRING and its text behind it.
    const COMMAND_LINE: i32 = 60;
    // As large as the longest command line, in u64 so that the structure is aligned.
    let mut buffer = vec![0u64; 9 * 1024];
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut size = 0;
        if NtQueryInformationProcess(process.as_raw_handle(), COMMAND_LINE, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut size) < 0 {
            return None;
        }
        let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
        if text.Buffer.is_null() {
            return None;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2)))
    }
}

/// The agent's process and its name, only while it works.
fn working(state: &Inner, key: &str) -> Result<(session_actions::Target, String, u64), String> {
    let session = state.sessions.get(key).ok_or("This session has ended")?;
    if session.state == "waiting" || state.pending.values().any(|request| request.session_key == key) {
        return Err("It waits for an answer. Answer or deny that instead.".into());
    }
    if session.state != "working" {
        return Err("It is not working right now".into());
    }
    let target = session.action_target.clone().ok_or("Nubi cannot find this agent's process. Stop it in its terminal.")?;
    Ok((target, if session.name.is_empty() { session.folder.clone() } else { session.name.clone() }, session.turn.started_ms))
}

fn stop(host: &NativeHost, key: &str) -> Result<(Value, Option<String>), String> {
    let (target, name, turn) = with(host, |state| working(state, key))?;
    target.interrupt()?;
    // What the stopped step still reports comes first.
    std::thread::sleep(Duration::from_millis(700));
    with(host, |state| stopped(state, key, turn));
    Ok((Value::Null, Some(format!("Stopped {name}"))))
}

/// Claude does not report an interruption, so Nubi notes it. Not when it already works on something new.
fn stopped(state: &mut Inner, key: &str, turn: u64) {
    if working(state, key).is_ok_and(|(_, _, now)| now == turn) {
        let session = &state.sessions[key];
        let message = HookMsg { provider: session.provider.clone(), session_id: session.session_id.clone(), event: "Interrupt".into(), ..Default::default() };
        state.on_event(&message);
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
