//! The "Today" tab: meetings, mail and messages that wait, and a short to-do list. Reads Gmail and Slack on a thread of
//! its own, only while one of them is connected. What was read stays in memory; keys and to-dos are encrypted files.
use crate::{host::NativeHost, NotchWindow, PanelData, ParityPanel, TodayData, TodayMeeting, TodayRow, TodayTodo};
use chrono::{DateTime, Local};
use nubi_core::host::{with, Host};
use nubi_core::inbox::{gmail, keys::{self, Key}, may_open, oauth::{self, Service}, slack, Batch, Fault, Meeting, Net, Todo, Web};
use nubi_core::state::{now_ms, Alert, Notice};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);
const SOON_MS: i64 = 5 * 60_000;
const SHOWN: usize = 8;
const DAY_MS: i64 = 24 * 3_600_000;

/// Outside this part: the internet, the browser and the folder. Tests put their own here.
#[derive(Clone)]
pub(crate) struct Env {
    pub data: PathBuf,
    pub net: Arc<dyn Net>,
    pub open: fn(&str) -> bool,
    pub client: fn(Service) -> Option<String>,
}
impl Default for Env {
    fn default() -> Self {
        Self {
            data: if cfg!(test) { std::env::temp_dir().join("nubi-today-unused") } else { nubi_core::settings::data_dir().join("inbox") },
            net: Arc::new(Web::default()),
            #[cfg(test)]
            open: |_| false,
            #[cfg(not(test))]
            open: crate::controls::open_quietly,
            client: Service::client,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) enum Stage {
    #[default]
    Off,
    /// The browser is open.
    Signing,
    On,
    /// The sign-in ran out.
    Again,
}

#[derive(Default)]
struct Place {
    stage: Stage,
    key: Key,
    error: String,
    batch: Batch,
    /// Read again after this moment.
    next: Option<Instant>,
    /// Goes up with every connect and disconnect: an answer to an older one is dropped.
    turn: u64,
}

#[derive(Default)]
struct Book {
    env: Env,
    places: [Place; 2],
    todos: Vec<Todo>,
    /// Meetings that were announced.
    told: HashSet<String>,
    /// The meeting of the card under the notch.
    card: Option<Meeting>,
    /// A mail is on its way to the browser; why it did not get there; it is there.
    mailing: bool,
    mail_error: String,
    mailed: bool,
}

impl Book {
    fn place(&mut self, service: Service) -> &mut Place {
        &mut self.places[(service == Service::Slack) as usize]
    }
    /// Meetings that are not over, the next one first. One that both a mail and a message name counts once.
    fn meetings(&self, now: i64) -> Vec<Meeting> {
        let mut all: Vec<Meeting> = self.places.iter().flat_map(|place| place.batch.meetings.iter().cloned()).filter(|m| m.end_ms > now && m.start_ms < now + 7 * DAY_MS).collect();
        all.sort_by_key(|m| m.start_ms);
        let mut seen = HashSet::new();
        all.retain(|m| m.join.is_empty() || seen.insert((m.join.clone(), m.start_ms)));
        all
    }
    fn save_todos(&self) {
        if let Err(error) = keys::save(&self.env.data, "todos", &self.todos) {
            eprintln!("[nubi] to-do list: {error}");
        }
    }
}

/// Shared by the notch, the Nubi window and the reading thread.
#[derive(Clone, Default)]
pub struct Today(Arc<Mutex<Book>>);

impl Today {
    fn book(&self) -> MutexGuard<'_, Book> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }
    #[cfg(test)]
    pub(crate) fn set_env(&self, env: Env) {
        self.book().env = env;
    }

    /// Keys and to-dos of the last time.
    pub(crate) fn load(&self) {
        let mut book = self.book();
        let data = book.env.data.clone();
        book.todos = keys::load(&data, "todos").unwrap_or_default();
        for service in Service::ALL {
            if let Some(key) = keys::load::<Key>(&data, service.id()) {
                let place = book.place(service);
                (place.key, place.stage) = (key, Stage::On);
            }
        }
    }

    pub(crate) fn connect(&self, host: &NativeHost, service: Service) {
        let (env, turn) = {
            let mut book = self.book();
            let env = book.env.clone();
            let place = book.place(service);
            if place.stage == Stage::Signing {
                return;
            }
            place.turn += 1;
            place.error.clear();
            place.stage = Stage::Signing;
            (env, place.turn)
        };
        host.emit_state();
        let (this, host) = (self.clone(), host.clone());
        let job = move || {
            let result = match (env.client)(service) {
                None => Err(Fault::Other(format!("This version of Nubi is not registered with {} yet.", service.name()))),
                Some(client) => {
                    let stop = || this.book().place(service).turn != turn;
                    let open = |url: &str| if (env.open)(url) { Ok(()) } else { Err("The browser did not open".to_string()) };
                    oauth::sign_in(env.net.as_ref(), service, &client, &open, &stop, now_ms() as i64 / 1000).and_then(|mut key| {
                        if service == Service::Gmail {
                            key.account = gmail::account(env.net.as_ref(), &key.access)?;
                        }
                        Ok(key)
                    })
                }
            };
            this.signed(service, turn, &env, result);
            host.emit_state();
        };
        #[cfg(test)]
        job();
        #[cfg(not(test))]
        std::thread::spawn(job);
    }

    fn signed(&self, service: Service, turn: u64, env: &Env, result: Result<Key, Fault>) {
        let mut book = self.book();
        let place = book.place(service);
        if place.turn != turn {
            // Cancelled while the key was on its way: it must not stay valid.
            drop(book);
            if let Ok(key) = result {
                oauth::revoke(env.net.as_ref(), service, &key);
            }
            return;
        }
        match result.and_then(|key| keys::save(&env.data, service.id(), &key).map_err(Fault::Other).map(|()| key)) {
            Ok(key) => *place = Place { key, stage: Stage::On, turn, ..Default::default() },
            Err(fault) => {
                // The old sign-in is still kept: the next start would find it too.
                place.stage = if place.key.access.is_empty() { Stage::Off } else { Stage::Again };
                place.error = match fault { Fault::Other(text) => text, _ => format!("{} did not accept the sign-in.", service.name()) };
            }
        }
    }

    /// Also cancels a sign-in that is under way.
    pub(crate) fn disconnect(&self, host: &NativeHost, service: Service) {
        let (env, old, error) = {
            let mut book = self.book();
            let env = book.env.clone();
            let place = book.place(service);
            let old = std::mem::replace(place, Place { turn: place.turn + 1, ..Default::default() }).key;
            let error = keys::remove(&env.data, service.id()).err();
            if let Some(error) = &error {
                place.error = format!("The sign-in file could not be deleted: {error}");
            }
            if book.card.as_ref().is_some_and(|card| card.source == service.id()) {
                book.card = None;
                drop(book);
                crate::notch::notice::withdraw(host, "meeting");
            }
            (env, old, error)
        };
        if let Some(error) = error {
            eprintln!("[nubi] {}: {error}", service.name());
        }
        host.emit_state();
        if !old.access.is_empty() {
            let job = move || oauth::revoke(env.net.as_ref(), service, &old);
            #[cfg(test)]
            job();
            #[cfg(not(test))]
            std::thread::spawn(job);
        }
    }

    pub(crate) fn add(&self, text: &str, open: &str) {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return;
        }
        let mut book = self.book();
        if !open.is_empty() && book.todos.iter().any(|todo| todo.open == open) {
            return;
        }
        let id = book.todos.iter().map(|todo| todo.id).max().unwrap_or(0) + 1;
        book.todos.push(Todo { id, text: text.chars().take(300).collect(), open: open.into() });
        book.save_todos();
    }
    fn done(&self, id: &str) {
        let mut book = self.book();
        book.todos.retain(|todo| todo.id.to_string() != id);
        book.save_todos();
    }
    /// Only addresses that Nubi knows: the text of a mail never decides what is opened.
    fn open(&self, url: &str) -> bool {
        if !may_open(url) {
            return false;
        }
        let (open, url) = (self.book().env.open, url.to_owned());
        #[cfg(test)]
        return open(&url);
        // Windows can handle messages of this app before it returns, in the middle of a click.
        #[cfg(not(test))]
        std::thread::spawn(move || {
            if !open(&url) {
                eprintln!("[nubi] a link of Today did not open");
            }
        });
        #[cfg(not(test))]
        true
    }
    /// "Join" on the card under the notch.
    pub(crate) fn join(&self) {
        let card = self.book().card.take();
        if let Some(card) = card {
            self.open(&card.join);
        }
    }

    /// One turn of the reading thread.
    pub(crate) fn tick(&self, host: &NativeHost, readers: &mut Readers, now: i64) {
        for service in Service::ALL {
            self.read(service, readers, now);
        }
        self.remind(host, now);
    }

    /// The key, renewed when it is about to run out.
    fn usable(&self, env: &Env, service: Service, key: Key, turn: u64, now: i64) -> Result<Key, Fault> {
        let (key, new) = oauth::fresh(env.net.as_ref(), service, &(env.client)(service).unwrap_or_default(), &key, now / 1000)?;
        if new {
            let mut book = self.book();
            let place = book.place(service);
            if place.turn != turn {
                return Err(Fault::Other(String::new()));
            }
            // Slack takes each renewal word once: the new one is kept before it is used.
            place.key = key.clone();
            keys::save(&env.data, service.id(), &key).map_err(Fault::Other)?;
        }
        Ok(key)
    }

    /// Opens Gmail where a mail is written, with everything filled in. The person presses Send; Nubi cannot.
    /// True: the text was too long for that and has to be pasted.
    fn write(&self, host: &NativeHost, to: &str, subject: &str, body: &str) -> bool {
        let (open, page) = {
            let mut book = self.book();
            // A second click while the browser opens would open a second page.
            if book.mailing {
                return false;
            }
            let account = book.places[0].key.account.clone();
            let page = gmail::compose(&account, to, subject, body);
            book.mailing = page.is_ok();
            book.mail_error = page.as_ref().err().cloned().unwrap_or_default();
            (book.env.open, page)
        };
        host.emit_state();
        let Ok((url, cut)) = page else { return false };
        let (this, host) = (self.clone(), host.clone());
        let job = move || {
            // Windows may cut an address of more than about 2,000 signs.
            let opened = if url.len() < 2000 { open(&url) } else { oauth::hand_over(&url, &open, Duration::from_secs(if cfg!(test) { 0 } else { 20 })) };
            let mut book = this.book();
            book.mailing = false;
            // The words stay until they are in Gmail; those to be pasted stay in the notch too.
            book.mailed = opened && !cut;
            book.mail_error = match (opened, cut) {
                (false, _) => "The browser did not open. Try again.".into(),
                (_, true) => "This mail is too long to fill in. Its text is copied: press Ctrl+V in Gmail.".into(),
                _ => String::new(),
            };
            drop(book);
            host.emit_state();
        };
        #[cfg(test)]
        job();
        #[cfg(not(test))]
        std::thread::spawn(job);
        cut
    }

    fn read(&self, service: Service, readers: &mut Readers, now: i64) {
        let (env, key, turn) = {
            let mut book = self.book();
            let env = book.env.clone();
            let place = book.place(service);
            if place.stage != Stage::On || place.next.is_some_and(|next| Instant::now() < next) {
                return;
            }
            (env, place.key.clone(), place.turn)
        };
        // Someone else signed in: nothing of the old account may stay.
        let slot = (service == Service::Slack) as usize;
        if readers.turns[slot] != turn {
            readers.turns[slot] = turn;
            match service {
                Service::Gmail => readers.gmail = Default::default(),
                Service::Slack => readers.slack = Default::default(),
            }
        }
        let net = env.net.as_ref();
        let result = self.usable(&env, service, key, turn, now).and_then(|key| match service {
            Service::Gmail => readers.gmail.read(net, &key.access, &key.account),
            Service::Slack => readers.slack.read(net, &key.access, &key.user),
        });
        let mut book = self.book();
        let place = book.place(service);
        if place.turn != turn {
            return;
        }
        let mut pause = EVERY;
        place.error = match result {
            Ok(batch) => {
                place.batch = batch;
                String::new()
            }
            Err(Fault::SignedOut) => {
                place.stage = Stage::Again;
                place.batch = Batch::default();
                format!("The sign-in to {} ran out. Connect it again in Connections.", service.name())
            }
            Err(Fault::Wait(seconds)) => {
                pause = Duration::from_secs(seconds.clamp(60, 3600));
                format!("{} asked Nubi to wait a little", service.name())
            }
            // The last answer stays on show.
            Err(Fault::Other(text)) => format!("{}: {text}", service.name()),
        };
        place.next = Some(Instant::now() + pause);
    }

    /// Five minutes before a meeting: a message, and a card with Join that stays until it is answered.
    fn remind(&self, host: &NativeHost, now: i64) {
        let (new, over) = {
            let mut book = self.book();
            let meetings = book.meetings(now);
            // Moved or cancelled, or ten minutes in: nobody needs the card.
            let over = book.card.as_ref().is_some_and(|card| now > card.start_ms + 2 * SOON_MS || !meetings.iter().any(|m| m.id == card.id && m.start_ms == card.start_ms));
            if over {
                book.card = None;
            }
            let new = meetings.into_iter().find(|m| m.start_ms - now <= SOON_MS && now < m.start_ms + SOON_MS && !book.told.contains(&format!("{} {}", m.id, m.start_ms)));
            if let Some(new) = &new {
                book.told.insert(format!("{} {}", new.id, new.start_ms));
                if !new.join.is_empty() {
                    book.card = Some(new.clone());
                }
            }
            (new, over)
        };
        if over {
            crate::notch::notice::withdraw(host, "meeting");
        }
        let Some(new) = new else { return };
        let title = short(&new.title, 32);
        host.alert(Alert { ts: now_ms(), provider: "nubi".into(), kind: "info".into(), title: format!("{title} {}", starts(&new, now)), body: new.from.clone(), session_key: None, queued: false });
        if !new.join.is_empty() {
            crate::notch::notice::ask(host, Notice { id: "meeting".into(), title: format!("{title} at {}", crate::tools::time_of_day(local(new.start_ms))), yes: "Join".into(), no: "Not now".into() });
        }
    }

    /// "off" | "signing" | "on" | "again", and what stands under the name.
    fn state(&self, service: Service) -> (&'static str, String) {
        let mut book = self.book();
        let known = (book.env.client)(service).is_some();
        let place = book.place(service);
        let or = |text: &str| if place.error.is_empty() { text.to_string() } else { place.error.clone() };
        match place.stage {
            Stage::Signing => ("signing", "Finish in your browser".into()),
            Stage::On => ("on", or(&place.key.account)),
            Stage::Again => ("again", or("The sign-in ran out")),
            Stage::Off if !known => ("missing", "Not ready in this version yet".into()),
            Stage::Off => ("off", or(match service {
                Service::Gmail => "Off. Shows unread mail and the meetings in it.",
                Service::Slack => "Off. Shows unread direct messages and the meetings in them.",
            })),
        }
    }

    /// Puts the tab in the notch up to date.
    pub(crate) fn show(&self, ui: &NotchWindow) {
        let data = ui.global::<TodayData>();
        let now = now_ms() as i64;
        let mut book = self.book();
        if std::mem::take(&mut book.mailed) {
            data.invoke_mail_done();
        }
        data.set_mail_busy(book.mailing);
        data.set_mail_error(book.mail_error.as_str().into());
        let connected = book.places.iter().any(|place| matches!(place.stage, Stage::On | Stage::Again));
        data.set_on(connected || !book.todos.is_empty());
        data.set_connected(connected);
        let mut waiting: Vec<_> = book.places.iter().flat_map(|place| &place.batch.items).collect();
        waiting.sort_by_key(|item| std::cmp::Reverse(item.at_ms));
        data.set_more(waiting.len().saturating_sub(SHOWN) as i32);
        data.set_count(waiting.len() as i32);
        let kept = |open: &str| book.todos.iter().any(|todo| todo.open == open);
        put(data.get_waiting(), waiting.iter().take(SHOWN).map(|item| TodayRow {
            id: item.id.as_str().into(),
            from: item.from.as_str().into(),
            text: item.text.as_str().into(),
            detail: format!("{}, {}", source(&item.source), crate::notch::models::ago((now - item.at_ms).max(0) as u64)).into(),
            open: item.open.as_str().into(),
            kept: kept(&item.open),
            to: item.reply.as_ref().map(|reply| reply.to.as_str()).unwrap_or("").into(),
            subject: item.reply.as_ref().map(|reply| gmail::answer_subject(&reply.subject)).unwrap_or_default().into(),
        }).collect(), |rows| data.set_waiting(rows));
        put(data.get_meetings(), book.meetings(now).iter().take(3).map(|m| TodayMeeting {
            id: m.id.as_str().into(),
            title: m.title.as_str().into(),
            when: when(m.start_ms, now).into(),
            detail: if m.title.ends_with(&m.from) { source(&m.source).into() } else { format!("{}, {}", m.from, source(&m.source)).into() },
            join: m.join.as_str().into(),
            open: m.open.as_str().into(),
            soon: m.start_ms - now <= SOON_MS,
        }).collect(), |rows| data.set_meetings(rows));
        put(data.get_todos(), book.todos.iter().map(|todo| TodayTodo { id: todo.id.to_string().into(), text: todo.text.as_str().into(), open: todo.open.as_str().into() }).collect(), |rows| data.set_todos(rows));
        // An empty list is only good news once it was read.
        data.set_read(book.places.iter().any(|place| place.next.is_some()));
        let trouble = book.places.iter().filter(|place| place.stage != Stage::Off && place.stage != Stage::Signing).map(|place| place.error.as_str()).find(|error| !error.is_empty()).unwrap_or("");
        data.set_trouble(trouble.into());
    }

    pub(crate) fn bind(&self, ui: &NotchWindow, host: &NativeHost) {
        let data = ui.global::<TodayData>();
        let this = self.clone();
        data.on_open(move |url| { this.open(&url); });
        let (this, owner) = (self.clone(), host.clone());
        data.on_add(move |text, open| { this.add(&text, &open); owner.emit_state(); });
        let (this, owner) = (self.clone(), host.clone());
        data.on_done(move |id| { this.done(&id); owner.emit_state(); });
        let (this, owner) = (self.clone(), host.clone());
        let weak = ui.as_weak();
        data.on_mail(move |to, subject, body| {
            if this.write(&owner, &to, &subject, &body) {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<crate::ToolsData>().invoke_copy_text("mail".into(), body);
                }
            }
        });
        let this = self.clone();
        data.on_mail_calm(move || this.book().mail_error.clear());
    }

    /// The rows in Connections.
    pub(crate) fn show_panel(&self, panel: &ParityPanel) {
        let data = panel.global::<PanelData>();
        let (state, detail) = self.state(Service::Gmail);
        data.set_gmail_state(state.into());
        data.set_gmail_detail(detail.into());
        let (state, detail) = self.state(Service::Slack);
        data.set_slack_state(state.into());
        data.set_slack_detail(detail.into());
    }
}

#[derive(Default)]
pub(crate) struct Readers { gmail: gmail::Reader, slack: slack::Reader, turns: [u64; 2] }

/// Changes only what is new, so a row keeps the focus and its place.
fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, rows: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    match old.as_any().downcast_ref::<VecModel<T>>() {
        Some(model) => crate::notch::models::sync(model, rows),
        None => set(Rc::new(VecModel::from(rows)).into()),
    }
}
fn local(ms: i64) -> DateTime<Local> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&Local)
}
fn source(id: &str) -> &'static str {
    Service::from_id(id).map_or("", Service::name)
}
fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most { text.into() } else { format!("{}…", text.chars().take(most - 1).collect::<String>().trim_end()) }
}
fn starts(meeting: &Meeting, now: i64) -> String {
    match (meeting.start_ms - now + 59_999) / 60_000 {
        minutes if minutes > 0 => format!("starts in {minutes} min"),
        _ => "has started".into(),
    }
}
/// "Now", "in 12 min", "4:00 PM", "Tomorrow 9:00 AM", "Fri 9:00 AM".
fn when(start: i64, now: i64) -> String {
    let left = start - now;
    if left <= 0 {
        return "Now".into();
    }
    if left < 60 * 60_000 {
        return format!("in {} min", (left + 59_999) / 60_000);
    }
    let (at, today) = (local(start), local(now).date_naive());
    let time = crate::tools::time_of_day(at);
    match (at.date_naive() - today).num_days() {
        0 => time,
        1 => format!("Tomorrow {time}"),
        _ => format!("{} {time}", at.format("%a")),
    }
}

pub(crate) fn start(host: NativeHost) {
    std::thread::spawn(move || {
        host.today.load();
        host.emit_state();
        let mut readers = Readers::default();
        let mut shown = String::new();
        loop {
            let now = now_ms() as i64;
            host.today.tick(&host, &mut readers, now);
            // The notch is drawn again only when something it says is new, or a minute has gone.
            let seen = {
                let book = host.today.book();
                let on = book.places.iter().any(|place| place.stage == Stage::On);
                if on { format!("{} {:?}", now / 60_000, book.places.iter().map(|p| (p.stage, &p.error, &p.batch)).collect::<Vec<_>>()) } else { String::new() }
            };
            if seen != shown {
                shown = seen;
                host.emit_state();
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

/// `connect`, `disconnect` from the Nubi window.
pub(crate) fn action(host: &NativeHost, service: &str, on: bool) -> Result<(), String> {
    let service = Service::from_id(service).ok_or("Unknown connection")?;
    // The lock of the state is not held here: both take it on their own.
    debug_assert!(with(host, |_| true));
    if on { host.today.connect(host, service) } else { host.today.disconnect(host, service) }
    Ok(())
}

#[cfg(test)]
#[path = "today_tests.rs"]
pub(crate) mod tests;
