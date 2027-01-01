//! What a paired phone sees and may do. The connection itself is the crate `nubi-phone`.
//! Everything goes through the same functions as the notch: `Inner::tell`, `untell` and `answer`.
use crate::host::NativeHost;
use nubi_core::host::{with, Host};
use nubi_core::protocol::Reply;
use nubi_core::state::{now_ms, Inner};
use nubi_core::{activity::local_date, folders, keys, settings::{data_dir, PhoneCan, Settings}};
use chrono::TimeZone;
use nubi_phone::{Keep, Pc, Phone, Server};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use slint::ComponentHandle;
use std::sync::{Arc, Mutex, MutexGuard};

mod notify;
mod parts;
mod start;
pub(crate) mod terminal;

const FILE: &str = "phone";
/// What the phones did today.
const DAY: &str = "phone-day.json";
const DAY_MAX: usize = 50;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Did {
    ms: u64,
    text: String,
}

/// The way in from the same network, through the Windows firewall.
#[derive(Default, Clone, Copy, PartialEq)]
enum Wifi {
    /// Not looked at yet, or open: nothing to say.
    #[default]
    Fine,
    Closed,
    /// Windows shows its question.
    Asking,
}

#[derive(Default)]
struct Status {
    on: bool,
    /// Counts the switching, so that a slow start does not undo a later "off".
    turn: u64,
    server: Option<Arc<Server>>,
    error: String,
    wifi: Wifi,
    wifi_error: String,
    /// Folders where an agent worked before. Read when the page opens.
    folders: Vec<String>,
    folder_error: String,
    /// None: not read from disk yet.
    day: Option<Vec<Did>>,
    starts: start::Starts,
    terminals: terminal::Terminals,
}

/// The connection, as the app holds it.
#[derive(Clone, Default)]
pub struct Link(Arc<Mutex<Status>>);

/// Call it inside the runtime of the services.
pub fn start(host: &NativeHost) {
    notify::start(host.clone());
    if with(host, |state| state.settings.phone) {
        host.phone.turn(host, &tokio::runtime::Handle::current(), true);
    }
}

pub fn switch(host: &NativeHost, runtime: &tokio::runtime::Handle, on: bool) -> Result<(), String> {
    if with(host, |state| state.settings.phone) != on {
        change_settings(host, |settings| settings.phone = on)?;
    }
    if !on {
        terminal::close_all(host);
    }
    host.phone.turn(host, runtime, on);
    Ok(())
}

pub fn change_settings(host: &NativeHost, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let mut settings = with(host, |state| state.settings.clone());
    change(&mut settings);
    host.save_settings(settings)
}

pub fn switch_folder(host: &NativeHost, folder: &str) -> Result<(), String> {
    change_settings(host, |settings| {
        let before = settings.phone_folders.len();
        settings.phone_folders.retain(|other| !folders::same(other, folder));
        if settings.phone_folders.len() == before {
            settings.phone_folders.push(folder.into());
        }
    })
}

/// One of the switches on the Phone page.
pub fn switch_can(host: &NativeHost, which: &str) -> Result<(), String> {
    change_settings(host, |settings| {
        let can = &mut settings.phone_can;
        match which {
            "allow" => can.allow = !can.allow,
            "start" => can.start = !can.start,
            "terminal" => can.terminal = !can.terminal,
            _ => {}
        }
    })?;
    if !with(host, |state| state.settings.phone_can.terminal) {
        terminal::close_all(host);
    }
    Ok(())
}

/// Windows' own dialog, on a thread of its own because it waits.
pub fn browse(host: &NativeHost, owner: Option<isize>) {
    let host = host.clone();
    std::thread::spawn(move || {
        let Some(folder) = crate::controls::apps::pick_folder(owner) else { return };
        let known = with(&host, |state| state.settings.phone_folders.iter().any(|other| folders::same(other, &folder)));
        let result = if std::path::Path::new(&folder).parent().is_none() {
            Err("Choose a folder, not a whole drive.".into())
        } else if known {
            Ok(())
        } else {
            switch_folder(&host, &folder)
        };
        host.phone.status().folder_error = result.err().unwrap_or_default();
        host.emit_state();
    });
}

impl Link {
    fn status(&self) -> MutexGuard<'_, Status> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn turn(&self, host: &NativeHost, runtime: &tokio::runtime::Handle, on: bool) {
        let (turn, old) = {
            let mut status = self.status();
            status.turn += 1;
            status.on = on;
            status.error.clear();
            (status.turn, status.server.take())
        };
        let (link, host) = (self.clone(), host.clone());
        host.emit_state();
        runtime.spawn(async move {
            if let Some(old) = old {
                old.close().await;
            }
            if !on {
                return;
            }
            let result = match load() {
                Ok(keep) => Server::start(keep, Desk(host.clone()), true).await.map_err(|error| error.to_string()),
                Err(error) => Err(error),
            };
            let late = {
                let mut status = link.status();
                match result {
                    Ok(server) if status.turn == turn => {
                        status.server = Some(Arc::new(server));
                        let (link, host) = (link.clone(), host.clone());
                        std::thread::spawn(move || link.look_at_wifi(&host));
                        None
                    }
                    Ok(server) => Some(server),
                    Err(error) => {
                        if status.turn == turn {
                            status.error = error;
                        }
                        None
                    }
                }
            };
            if let Some(server) = late {
                server.close().await;
            }
            host.emit_state();
        });
    }

    /// A request then waits as long as the agent allows, instead of going to the terminal after some seconds:
    /// the PC is locked, so only the phone can answer, or someone is looking at the app.
    pub fn waits(&self) -> bool {
        self.server().is_some_and(|server| server.watched() || (!server.phones().is_empty() && nubi_core::winutil::session_locked()))
    }

    fn look_at_wifi(&self, host: &NativeHost) {
        let open = crate::firewall::open();
        {
            let mut status = self.status();
            if status.wifi != Wifi::Asking {
                status.wifi = if open { Wifi::Fine } else { Wifi::Closed };
            }
        }
        host.emit_state();
    }

    pub fn allow_wifi(&self, host: &NativeHost) {
        {
            let mut status = self.status();
            if status.wifi != Wifi::Closed {
                return;
            }
            status.wifi = Wifi::Asking;
            status.wifi_error.clear();
        }
        host.emit_state();
        let (link, host) = (self.clone(), host.clone());
        std::thread::spawn(move || {
            let result = crate::firewall::allow();
            {
                let mut status = link.status();
                status.wifi = if result.is_ok() { Wifi::Fine } else { Wifi::Closed };
                status.wifi_error = result.err().unwrap_or_default();
            }
            host.emit_state();
        });
    }

    pub fn look_for_folders(&self, host: &NativeHost) {
        self.status().folder_error.clear();
        let (link, host) = (self.clone(), host.clone());
        std::thread::spawn(move || {
            let known = folders::known();
            link.status().folders = known;
            host.emit_state();
        });
    }

    /// For "What it did today". A failure to store it only loses it at the next start.
    fn note(&self, text: String) {
        let mut status = self.status();
        let mut day = status.day.take().unwrap_or_else(load_day);
        day.push(Did { ms: now_ms(), text });
        today(&mut day);
        _ = std::fs::write(data_dir().join(DAY), serde_json::to_vec(&day).unwrap_or_default());
        status.day = Some(day);
    }

    pub(crate) fn server(&self) -> Option<Arc<Server>> {
        self.status().server.clone()
    }

    pub fn code(&self, host: &NativeHost, runtime: &tokio::runtime::Handle, wanted: bool) {
        let Some(server) = self.server() else { return };
        if wanted {
            server.new_code();
            let host = host.clone();
            // The picture goes away when it no longer works.
            runtime.spawn(async move {
                tokio::time::sleep(nubi_phone::CODE_LIVES + std::time::Duration::from_millis(200)).await;
                host.emit_state();
            });
        } else {
            server.no_code();
        }
        host.emit_state();
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        self.server().map_or(Ok(()), |server| server.remove(id))
    }

    /// The row in Connections, the Phone page and its folders.
    pub(crate) fn show_panel(&self, panel: &crate::ParityPanel, host: &NativeHost) {
        let data = panel.global::<crate::PanelData>();
        let (on, server, error) = {
            let status = self.status();
            (status.on, status.server.clone(), status.error.clone())
        };
        let phones = server.as_ref().map(|server| server.phones()).unwrap_or_default();
        let (state, detail) = match (&server, on) {
            (_, false) => ("off", "Off. Your phone cannot reach this PC.".into()),
            (Some(_), _) if phones.is_empty() => ("on", "Add your phone to see and answer your agents from anywhere".into()),
            (Some(_), _) => ("on", "On, from anywhere".into()),
            _ if error.is_empty() => ("starting", "Starting…".into()),
            _ => ("failed", format!("Could not start: {error}")),
        };
        data.set_phone_state(state.into());
        data.set_phone_detail(detail.into());
        let online = |id: &str| server.as_ref().is_some_and(|server| server.online(id));
        let rows = phones.into_iter().map(|phone| crate::PanelPhone { detail: used(&phone, online(&phone.id), now_ms()).into(), id: phone.id.into(), name: phone.name.into() }).collect();
        put(data.get_phones(), rows, |model| data.set_phones(model));
        let (can, allowed) = with(host, |state| (state.settings.phone_can, state.settings.phone_folders.clone()));
        let (wifi, wifi_error, known, folder_error, day) = {
            let mut status = self.status();
            let mut day = status.day.take().unwrap_or_else(load_day);
            today(&mut day);
            status.day = Some(day.clone());
            (status.wifi, status.wifi_error.clone(), status.folders.clone(), status.folder_error.clone(), day)
        };
        data.set_phone_allow(can.allow);
        data.set_phone_start(can.start);
        data.set_phone_terminal(can.terminal);
        data.set_phone_terminal_open(terminal::open(host));
        data.set_phone_wifi(match wifi { _ if server.is_none() => "", Wifi::Fine => "", Wifi::Closed => "closed", Wifi::Asking => "asking" }.into());
        data.set_phone_wifi_error(wifi_error.into());
        data.set_phone_folder_error(folder_error.into());
        data.set_phone_folder_names(names(&allowed).into());
        put(data.get_phone_folders(), folder_rows(&known, &allowed), |model| data.set_phone_folders(model));
        let time = if data.get_clock_24() { "%H:%M" } else { "%-I:%M %p" };
        let rows = day.iter().rev().map(|did| crate::PanelDid { text: did.text.as_str().into(), time: chrono::Local.timestamp_millis_opt(did.ms as i64).earliest().map_or_else(String::new, |at| at.format(time).to_string()).into() }).collect();
        put(data.get_phone_did(), rows, |model| data.set_phone_did(model));
        let code = server.and_then(|server| server.code()).unwrap_or_default();
        if data.get_phone_code() != code.as_str() {
            if let Some(picture) = picture(&code) {
                data.set_phone_picture(picture);
            }
            data.set_phone_typed(typed(&code).into());
            data.set_phone_code(code.into());
        }
    }
}

/// The part of a code that is typed on a phone without a camera, in fours.
pub(crate) fn typed(code: &str) -> String {
    let letters: Vec<char> = code.split(':').nth(2).unwrap_or_default().chars().collect();
    letters.chunks(4).map(|four| four.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// Rows that stay are only changed: new ones would take the focus and a half-done click away.
fn put<T: Clone + PartialEq + 'static>(now: slint::ModelRc<T>, rows: Vec<T>, set: impl FnOnce(slint::ModelRc<T>)) {
    match slint::Model::as_any(&now).downcast_ref::<slint::VecModel<T>>() {
        Some(model) => crate::notch::models::sync(model, rows),
        None => set(crate::panel_settings::model(rows)),
    }
}

/// "Used 2 minutes ago, on your Wi-Fi".
fn used(phone: &Phone, online: bool, now: u64) -> String {
    let way = if phone.near { "on your Wi-Fi" } else { "over the internet" };
    if online {
        return format!("Connected now, {way}");
    }
    let many = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    let when = match now.saturating_sub(phone.seen_ms) / 60_000 {
        _ if phone.seen_ms == 0 => return "Not used lately".into(),
        0 => "a moment ago".into(),
        minutes @ 1..60 => many(minutes, "minute"),
        minutes @ 60..1440 => many(minutes / 60, "hour"),
        minutes => many(minutes / 1440, "day"),
    };
    format!("Used {when}, {way}")
}

fn load_day() -> Vec<Did> {
    std::fs::read(data_dir().join(DAY)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn today(day: &mut Vec<Did>) {
    let date = local_date(now_ms());
    day.retain(|did| local_date(did.ms) == date);
    day.drain(..day.len().saturating_sub(DAY_MAX));
}

/// The folders that are on, as a sentence. Three names at most.
fn names(allowed: &[String]) -> String {
    let all: Vec<_> = allowed.iter().map(|folder| folders::name(folder)).collect();
    match all.as_slice() {
        [] => "None yet".into(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, two, three] => format!("{one}, {two} and {three}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
    }
}

/// Known folders and the allowed ones, also those that are gone: they can still be turned off. By name, so a click moves nothing.
fn folder_rows(known: &[String], allowed: &[String]) -> Vec<crate::PanelFolder> {
    let mut all: Vec<_> = known.to_vec();
    all.extend(allowed.iter().filter(|folder| !known.iter().any(|other| folders::same(other, folder))).cloned());
    all.sort_by_key(|folder| (folders::name(folder).to_lowercase(), folder.to_lowercase()));
    all.into_iter()
        .map(|folder| crate::PanelFolder { name: folders::name(&folder).into(), on: allowed.iter().any(|other| folders::same(other, &folder)), path: folder.into() })
        .collect()
}

/// One pixel per square, with the empty border that cameras need.
pub(crate) fn picture(code: &str) -> Option<slint::Image> {
    const BORDER: i32 = 4;
    if code.is_empty() {
        return None;
    }
    let squares = qrcodegen::QrCode::encode_text(code, qrcodegen::QrCodeEcc::Medium).ok()?;
    let size = squares.size() + 2 * BORDER;
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size as u32, size as u32);
    for (at, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (at as i32 % size - BORDER, at as i32 / size - BORDER);
        let shade = if squares.get_module(x, y) { 0 } else { 255 };
        *pixel = slint::Rgb8Pixel { r: shade, g: shade, b: shade };
    }
    Some(slint::Image::from_rgb8(pixels))
}

/// A file that cannot be read is an error, not a new start: that would forget every phone.
fn load() -> Result<Keep, String> {
    let dir = data_dir();
    if let Some(keep) = keys::load(&dir, FILE) {
        return Ok(keep);
    }
    if dir.join(format!("{FILE}.bin")).exists() {
        return Err("the list of phones cannot be read".into());
    }
    let keep = Keep::new();
    // Stored at once: a phone finds this PC by its key.
    keys::save(&dir, FILE, &keep)?;
    Ok(keep)
}

struct Desk(NativeHost);

impl Desk {
    /// Removing a phone, also this one, and where to tell this one what happened.
    fn phones(&self, phone: &str, action: &Value) -> Result<(Value, Option<String>), String> {
        let server = self.0.phone.server().ok_or("The phone connection is off")?;
        if action["do"] == "push" {
            server.set_push(phone, notify::wanted(action)?)?;
            return Ok((Value::Null, None));
        }
        let id = action["phone"].as_str().ok_or("Which phone?")?;
        let name = server.phones().into_iter().find(|p| p.id == id).ok_or("This phone is already gone")?.name;
        server.remove(id)?;
        terminal::gone(&self.0, id);
        Ok((Value::Null, Some(format!("Removed the phone {name}"))))
    }
}

impl Pc for Desk {
    fn view(&self, phone: &str) -> Value {
        let locked = nubi_core::winutil::session_locked();
        let mut view = with(&self.0, |state| agents(state));
        let battery = crate::controls::sys::power::read().0;
        view["pc"] = json!({
            "name": std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()), "locked": locked,
            "battery": battery.as_ref().map(|b| b.percent), "charging": battery.as_ref().is_some_and(|b| b.plugged),
        });
        if let Some(server) = self.0.phone.server() {
            let phones = server.phones();
            view["push"] = json!({ "on": phones.iter().any(|p| p.id == phone && p.push.is_some()) });
            view["phones"] = phones.iter().map(|p| json!({ "id": p.id, "name": p.name, "seen_ms": p.seen_ms - p.seen_ms % 60_000, "this": p.id == phone })).collect();
        }
        start::view(&self.0, &mut view);
        parts::view(&self.0, &mut view);
        view
    }

    fn slow(&self, action: &Value) -> bool {
        action["do"].as_str().is_some_and(|name| [parts::SLOW, start::SLOW, terminal::SLOW].iter().any(|all| all.contains(&name)))
    }

    fn gone(&self, phone: &str) {
        terminal::gone(&self.0, phone);
        self.0.emit_state();
    }

    fn act(&self, phone: &str, action: &Value) -> Result<Value, String> {
        let name = action["do"].as_str().unwrap_or_default();
        with(&self.0, |state| permitted(&state.settings.phone_can, name))?;
        let done = if parts::ACTIONS.contains(&name) {
            Some(parts::act(&self.0, phone, action))
        } else if start::ACTIONS.contains(&name) {
            Some(start::act(&self.0, phone, action))
        } else if terminal::ACTIONS.contains(&name) {
            Some(terminal::act(&self.0, phone, action))
        } else if name == "remove-phone" || name == "push" {
            Some(self.phones(phone, action))
        } else {
            None
        };
        if let Some(done) = done {
            let (value, text) = done?;
            if let Some(text) = text {
                self.0.phone.note(text);
            }
            self.0.emit_state();
            return Ok(value);
        }
        if action["do"] == "chat" {
            return chat(&self.0, action);
        }
        if action["do"] == "lock" {
            let locked = unsafe { windows_sys::Win32::System::Shutdown::LockWorkStation() } != 0;
            if !locked {
                return Err("Windows did not lock".into());
            }
            self.0.phone.note("Locked this PC".into());
            return Ok(Value::Null);
        }
        let (text, result) = with(&self.0, |state| (describe(state, action), change(state, action)));
        if let (Some(text), Ok(())) = (text, &result) {
            self.0.phone.note(text);
        }
        self.0.emit_state();
        result.map(|()| Value::Null)
    }

    fn save(&self, keep: &Keep) -> Result<(), String> {
        keys::save(&data_dir(), FILE, keep)?;
        self.0.emit_state();
        Ok(())
    }
}

/// Only what the phone shows. No settings, no process numbers, no paths of session files.
fn agents(state: &Inner) -> Value {
    let wants = |provider: &str| state.settings.wants(provider);
    let sessions: Vec<_> = state.sessions.values().filter(|s| wants(&s.provider)).map(|s| {
        let request = state.pending.values().filter(|p| p.session_key == s.key).min_by_key(|p| p.created_ms).map(|p| {
            json!({
                "id": p.id, "kind": p.kind, "tool": p.tool_name, "input": p.tool_input, "expires_ms": p.expires_ms, "created_ms": p.created_ms,
            })
        });
        let missed = state.missed.iter().any(|m| m.session_key == s.key);
        json!({
            "key": s.key, "provider": s.provider, "name": s.name, "folder": s.folder, "cwd": s.cwd, "state": s.state, "activity": s.activity,
            "changed_ms": s.last_event_ms, "stuck": s.stuck, "asked": s.turn.asked, "story": s.turn.story, "started_ms": s.turn.started_ms,
            "done": s.done, "queue": s.queue, "error": s.action_error, "can_type": s.action_target.is_some(), "has_chat": s.transcript_path.is_some(),
            "request": request, "in_terminal": missed,
        })
    }).collect();
    json!({ "can": can(&state.settings.phone_can), "agents": sessions, "usage": state.usage.values().filter(|u| wants(&u.provider) && u.account.is_empty()).collect::<Vec<_>>() })
}

/// What an action is called in "What it did today". Asked before it is done: a request is gone afterwards.
fn describe(state: &Inner, action: &Value) -> Option<String> {
    let pending = || state.pending.get(&action["request"].as_u64()?);
    let named = |key: &str| state.sessions.get(key).map(|s| if s.name.is_empty() { s.folder.clone() } else { s.name.clone() });
    let what = || Some(if pending()?.tool_name.as_deref() == Some("Bash") { "a command" } else { "a request" });
    Some(match action["do"].as_str()? {
        "tell" => format!("Sent a message to {}", named(action["key"].as_str()?)?),
        "untell" => format!("Took back a message to {}", named(action["key"].as_str()?)?),
        "allow" => format!("Allowed {} in {}", what()?, named(&pending()?.session_key)?),
        "deny" => format!("Denied {} in {}", what()?, named(&pending()?.session_key)?),
        "answer" => format!("Answered {}", named(&pending()?.session_key)?),
        _ => return None,
    })
}

/// The switches as the phone gets them. One whose feature is not built is left out, and a phone reads that as off.
/// Add `rules` and `unlock` here when they work. Stopping an agent has no switch, because it only interrupts it.
fn can(can: &PhoneCan) -> Value {
    json!({ "allow": can.allow, "start": can.start, "terminal": can.terminal, "stop": true })
}

/// Refuses what is switched off, whatever the phone shows. Also for actions that are still to come, so none is forgotten.
fn permitted(can: &PhoneCan, action: &str) -> Result<(), String> {
    let on = match action {
        "allow" => can.allow,
        "start" | "trust" => can.start,
        "sync-save" => can.rules,
        "unlock" | "enroll" => can.unlock,
        _ if action.starts_with("term") => can.terminal,
        _ => true,
    };
    if on { Ok(()) } else { Err("This is turned off on the PC. Turn it on there under Connections, Phone.".into()) }
}

fn change(state: &mut Inner, action: &Value) -> Result<(), String> {
    // Asked under the same lock as the action, so a switch counts at once.
    permitted(&state.settings.phone_can, action["do"].as_str().unwrap_or_default())?;
    let key = action["key"].as_str().unwrap_or_default();
    let request = || action["request"].as_u64().ok_or("Which request?");
    match action["do"].as_str().unwrap_or_default() {
        "tell" => state.tell(key, action["text"].as_str().unwrap_or_default()),
        "untell" => {
            state.untell(key, action["task"].as_u64().ok_or("Which task?")?);
            Ok(())
        }
        // "Always allow" is not offered on the phone, so it is not accepted either.
        "allow" => reply(state, request()?, "permission", "allow", None),
        "deny" => reply(state, request()?, "permission", "deny", None),
        "answer" => {
            let answers = action["answers"].as_object().filter(|a| !a.is_empty() && a.values().all(Value::is_string)).ok_or("Choose an answer")?;
            reply(state, request()?, "question", "answer", Some(answers.clone()))
        }
        _ => Err("This Nubi does not know that. Update it.".into()),
    }
}

fn reply(state: &mut Inner, id: u64, kind: &str, decision: &str, answers: Option<Map<String, Value>>) -> Result<(), String> {
    // A question must not be "allowed", nor a command "answered".
    if state.pending.get(&id).is_none_or(|p| p.kind != kind) {
        return Err("This has already been answered".into());
    }
    state.answer(id, Reply { decision: decision.into(), message: None, answers })
}

fn chat(host: &NativeHost, action: &Value) -> Result<Value, String> {
    let key = action["key"].as_str().unwrap_or_default();
    let (provider, path) = with(host, |state| state.sessions.get(key).map(|s| (s.provider.clone(), s.transcript_path.clone()))).ok_or("This session has ended")?;
    let page = nubi_core::chat::page(path.ok_or("This chat has no file yet")?.as_ref(), &provider, action["before"].as_u64())?;
    serde_json::to_value(page).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
