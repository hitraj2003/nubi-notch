//! The Daily summary page and its notch message. Every call that reads or writes runs off the UI thread.
use crate::host::NativeHost;
use crate::{DailyData, DailyGroup, DailyRow, NotchWindow, ParityPanel};
use chrono::{DateTime, Local, NaiveDate};
use nubi_core::daily::{self, Brief, Day, Line, Report};
use nubi_core::host::with;
use nubi_core::state::{now_ms, Notice};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where the page gets its data and who writes. Tests put their own here.
#[derive(Clone)]
pub(crate) struct Env {
    pub data: PathBuf,
    pub brief: Arc<dyn Fn(NaiveDate) -> Brief + Send + Sync>,
    pub writers: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// (agent, prompt)
    pub ask: Arc<dyn Fn(&str, &str) -> Result<String, String> + Send + Sync>,
}
impl Default for Env {
    #[cfg(not(test))]
    fn default() -> Self {
        Self {
            data: nubi_core::settings::data_dir(),
            brief: Arc::new(|date| daily::brief(&Default::default(), date)),
            writers: Arc::new(daily::writers),
            ask: Arc::new(daily::ask),
        }
    }
    /// Tests never read real sessions or start a real program.
    #[cfg(test)]
    fn default() -> Self {
        Self {
            data: std::env::temp_dir().join(format!("daily-page-{}-{:?}", std::process::id(), std::thread::current().id())),
            brief: Arc::new(|_| Brief::default()),
            writers: Arc::new(Vec::new),
            ask: Arc::new(|_, _| Err("no writer".into())),
        }
    }
}

#[derive(Default)]
struct Page {
    env: Env,
    /// Both show the same day: the page in the Nubi window and the tool in the notch.
    panel: slint::Weak<ParityPanel>,
    notch: slint::Weak<NotchWindow>,
    date: Option<NaiveDate>,
    brief: Brief,
    day: Day,
    loaded: bool,
    loading: bool,
    writing: bool,
    error: String,
    writers: Vec<String>,
    /// The agent whose work stays out: "", "claude" or "codex".
    without: String,
    /// The message that shows how the person writes.
    style: String,
    /// One of `daily::FORMATS`.
    format: String,
    /// The text on show, when it is not the newest.
    at: Option<usize>,
    /// An answer to an older request is dropped.
    request: u64,
    /// Typed into the text and not yet kept.
    typed: Option<String>,
    groups: Rc<VecModel<DailyGroup>>,
    rows: Vec<(String, Rc<VecModel<DailyRow>>)>,
}

impl Page {
    /// The brief with only the work of the picked agents. Commits and the person's own lines always count.
    fn picked(&self) -> Brief {
        picked(self.brief.clone(), &self.without)
    }
    /// Which text is on show.
    fn on_show(&self) -> Option<usize> {
        let last = self.day.reports.len().checked_sub(1)?;
        Some(self.at.unwrap_or(last).min(last))
    }
    /// The one agent that is picked writes, if it is installed; with both, the first one that is.
    fn writer(&self) -> Option<&String> {
        writer(&self.writers, &self.without)
    }
}

fn picked(mut brief: Brief, without: &str) -> Brief {
    for project in &mut brief.projects {
        match without {
            "claude" => project.lines = std::mem::take(&mut project.only_codex),
            "codex" => project.lines = std::mem::take(&mut project.only_claude),
            _ => {}
        }
    }
    brief
}
fn writer<'a>(writers: &'a [String], without: &str) -> Option<&'a String> {
    writers.iter().find(|w| **w != without).or(writers.first())
}

thread_local! {
    static PAGE: RefCell<Page> = RefCell::default();
    static TYPING: slint::Timer = slint::Timer::default();
}

/// Only one writer of the day files at a time. For each day: the number of the save that was written last.
static SAVING: Mutex<BTreeMap<(PathBuf, String), u64>> = Mutex::new(BTreeMap::new());
static SAVES: AtomicU64 = AtomicU64::new(0);

/// Saves what the person did. That the notch has asked is never taken back.
/// Threads can come out of order: an older `number` than the one written changes nothing.
fn keep(data: &Path, mut day: Day, number: u64) {
    let mut written = SAVING.lock().unwrap_or_else(|p| p.into_inner());
    let last = written.entry((data.into(), day.date.clone())).or_default();
    if number < *last {
        return;
    }
    if let Ok(date) = NaiveDate::parse_from_str(&day.date, "%Y-%m-%d") {
        day.asked |= daily::load(data, &date).asked;
    }
    match daily::save(data, &day) {
        Ok(()) => *last = number,
        Err(error) => eprintln!("[nubi] daily: {error}"),
    }
}

/// Notes that the notch has asked; everything else in the file stays as it is.
fn mark_asked(data: &Path, date: &NaiveDate) {
    let _one = SAVING.lock().unwrap_or_else(|p| p.into_inner());
    let day = Day { asked: true, ..daily::load(data, date) };
    if let Err(error) = daily::save(data, &day) {
        eprintln!("[nubi] daily: {error}");
    }
}

fn save(page: &Page) {
    let (data, day) = (page.env.data.clone(), page.day.clone());
    let number = SAVES.fetch_add(1, Ordering::Relaxed) + 1;
    #[cfg(test)]
    keep(&data, day, number);
    #[cfg(not(test))]
    std::thread::spawn(move || keep(&data, day, number));
}

/// Runs `job` on a thread of its own and hands its answer back to the UI thread.
fn background<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + Send + 'static) {
    #[cfg(test)]
    done(job());
    #[cfg(not(test))]
    std::thread::spawn(move || {
        let answer = job();
        let _ = slint::invoke_from_event_loop(move || done(answer));
    });
}

#[cfg(test)]
pub(crate) fn set_env(env: Env) {
    PAGE.with_borrow_mut(|page| page.env = env);
}

pub(crate) fn bind(panel: &ParityPanel) {
    PAGE.with_borrow_mut(|page| page.panel = panel.as_weak());
    wire(panel.global::<DailyData>());
    let weak = panel.as_weak();
    panel.global::<DailyData>().on_write(move || {
        if let Some(panel) = weak.upgrade() {
            compose(None, panel.global::<DailyData>().get_length() == 1);
        }
    });
}

/// The same day in Tools, inside the notch.
pub(crate) fn bind_notch(ui: &NotchWindow) {
    PAGE.with_borrow_mut(|page| page.notch = ui.as_weak());
    wire(ui.global::<DailyData>());
    let weak = ui.as_weak();
    ui.global::<DailyData>().on_write(move || {
        if let Some(ui) = weak.upgrade() {
            compose(None, ui.global::<DailyData>().get_length() == 1);
        }
    });
}

/// "Look" on the evening message: the tool with today's work, read at once.
pub(crate) fn show_in_notch(ui: &NotchWindow) {
    ui.set_tab(6);
    ui.invoke_tab_selected(6);
    ui.global::<crate::ToolsData>().set_selected(10);
    load(Local::now().date_naive());
}

fn wire(data: DailyData) {
    data.set_groups(PAGE.with_borrow(|page| page.groups.clone()).into());
    data.on_show_today(|| load(Local::now().date_naive()));
    data.on_entered(entered);
    data.on_left(commit);
    data.on_tick(|id| {
        change(|day| {
            let id = id.to_string();
            match day.left_out.iter().position(|out| *out == id) {
                Some(at) => {
                    day.left_out.remove(at);
                }
                None => day.left_out.push(id),
            }
        })
    });
    data.on_pick(|agent| {
        PAGE.with_borrow_mut(|page| {
            // One of the two always stays on.
            if page.without.is_empty() {
                page.without = agent.into();
            } else if page.without == agent.as_str() {
                page.without.clear();
            }
        });
        show();
    });
    data.on_add(|text| {
        let text = text.trim().to_string();
        if !text.is_empty() {
            change(|day| {
                let id = format!("own:{}-{}", now_ms(), day.added.len());
                day.added.push((String::new(), Line { id, text, ..Default::default() }));
            })
        }
    });
    data.on_remove(|id| change(|day| day.added.retain(|(_, line)| line.id != id.as_str())));
    data.on_rewrite(|how| compose(Some(how.into()), false));
    data.on_turn(turn);
    data.on_teach(teach);
    data.on_pick_format(pick_format);
    data.on_make_list(make_list);
    data.on_edited(|text| {
        PAGE.with_borrow_mut(|page| page.typed = Some(text.into()));
        TYPING.with(|timer| timer.start(slint::TimerMode::SingleShot, Duration::from_secs(1), || {
            commit();
            show();
        }));
    });
    show();
}

fn change(edit: impl FnOnce(&mut Day)) {
    PAGE.with_borrow_mut(|page| {
        if page.loaded {
            edit(&mut page.day);
            save(page);
        }
    });
    show();
}

/// The page came into view: yesterday's is forgotten, today's is read again.
fn entered() {
    let today = Local::now().date_naive();
    let again = PAGE.with_borrow_mut(|page| {
        if page.date.is_some_and(|date| date != today) {
            forget(page);
        }
        page.loaded
    });
    if again {
        load(today);
    } else {
        show();
    }
}

fn forget(page: &mut Page) {
    page.date = None;
    page.brief = Brief::default();
    page.day = Day::default();
    page.loaded = false;
    page.loading = false;
    page.writing = false;
    page.error.clear();
    page.typed = None;
    page.at = None;
    page.request += 1;
}

/// The notch message was answered, or "Show today" pressed.
pub(crate) fn load(date: NaiveDate) {
    let (env, request) = PAGE.with_borrow_mut(|page| {
        if page.date != Some(date) {
            forget(page);
            page.date = Some(date);
        }
        page.loading = true;
        (page.env.clone(), page.request)
    });
    show();
    background(
        move || {
            let style = daily::load_style(&env.data);
            let format = daily::load_format(&env.data, &style);
            ((env.brief)(date), daily::load(&env.data, &date), (env.writers)(), style, format)
        },
        move |(brief, day, writers, style, format)| arrived(request, brief, day, writers, style, format),
    );
}

fn arrived(request: u64, brief: Brief, day: Day, writers: Vec<String>, style: String, format: String) {
    PAGE.with_borrow_mut(|page| {
        if request != page.request {
            return;
        }
        page.writers = writers;
        if page.loaded {
            merge(&mut page.brief, brief);
        } else {
            // What the person did on this page is newer than the file: it is read once.
            page.brief = brief;
            page.day = day;
            page.style = style;
            page.format = format;
            page.loaded = true;
        }
        page.loading = false;
    });
    show();
}

/// Rows stay where they are; new ones go to the end of their project.
fn merge(old: &mut Brief, mut new: Brief) {
    fn lines(old: &mut Vec<Line>, new: Vec<Line>) {
        old.retain(|line| new.iter().any(|l| l.id == line.id));
        for line in new {
            match old.iter_mut().find(|l| l.id == line.id) {
                Some(known) => *known = line,
                None => old.push(line),
            }
        }
    }
    for project in &mut old.projects {
        let now = new.projects.iter().position(|p| p.folder == project.folder).map(|at| new.projects.remove(at)).unwrap_or_default();
        if !now.name.is_empty() {
            project.name = now.name;
        }
        lines(&mut project.lines, now.lines);
        lines(&mut project.only_claude, now.only_claude);
        lines(&mut project.only_codex, now.only_codex);
    }
    old.projects.extend(new.projects);
}

/// Asks for a summary of the day, or with `how` for another version of the text on show.
fn compose(how: Option<String>, long: bool) {
    commit();
    let job = PAGE.with_borrow_mut(|page| {
        let agent = page.writer()?.clone();
        let brief = page.picked();
        if page.writing {
            return None;
        }
        let (prompt, long) = match how {
            Some(how) => {
                let report = &page.day.reports[page.on_show()?];
                (daily::rewrite(&report.text, &how, &brief, &page.day, &page.style)?, report.long)
            }
            None if daily::chosen(&brief, &page.day).is_empty() => return None,
            None => (daily::prompt(&brief, &page.day, long, &page.format, &page.style), long),
        };
        page.writing = true;
        page.error.clear();
        // The signs of Markdown go, unless the person writes with them.
        let marks = page.style.contains("**");
        Some((page.env.ask.clone(), agent, prompt, long, marks, page.request))
    });
    show();
    let Some((ask, agent, prompt, long, marks, request)) = job else { return };
    let by = agent.clone();
    background(
        move || ask(&agent, &prompt).map(|text| if marks { text } else { text.replace("**", "") }),
        move |answer| written(request, by, long, answer),
    );
}

/// To an earlier or a later text.
fn turn(by: i32) {
    commit();
    PAGE.with_borrow_mut(|page| {
        if let Some(at) = page.on_show() {
            let next = at.saturating_add_signed(by as isize);
            page.at = (next + 1 < page.day.reports.len()).then_some(next);
        }
    });
    show();
}

fn teach(style: SharedString) {
    PAGE.with_borrow_mut(|page| match daily::save_style(&page.env.data, &style) {
        Ok(()) => page.style = style.trim().into(),
        Err(error) => page.error = error,
    });
    // A new style is there to be used; without one there is nothing to follow.
    pick_format(if style.trim().is_empty() { 0 } else { daily::FORMATS.len() as i32 - 1 });
}

fn pick_format(index: i32) {
    let Some((key, _)) = daily::FORMATS.get(index as usize) else { return };
    PAGE.with_borrow_mut(|page| {
        page.format = key.to_string();
        if let Err(error) = daily::save_format(&page.env.data, key) {
            page.error = error;
        }
    });
    show();
}

fn written(request: u64, by: String, long: bool, answer: Result<String, String>) {
    if PAGE.with_borrow(|page| page.request != request) {
        return;
    }
    commit(); // Words typed while it was writing come first.
    PAGE.with_borrow_mut(|page| {
        page.writing = false;
        match answer {
            Ok(text) => {
                page.day.reports.push(Report { made_ms: now_ms(), by, long, text });
                page.at = None;
                save(page);
            }
            Err(error) => page.error = format!("The summary could not be written: {error}"),
        }
    });
    show();
}

fn make_list() {
    commit();
    PAGE.with_borrow_mut(|page| {
        let text = daily::plain(&page.picked(), &page.day);
        if !text.is_empty() {
            page.error.clear();
            page.day.reports.push(Report { made_ms: now_ms(), by: "plain".into(), long: false, text });
            page.at = None;
            save(page);
        }
    });
    show();
}

/// Keeps what was typed. A text made by a program is never changed: the person's version comes after it.
fn commit() {
    PAGE.with_borrow_mut(|page| {
        let Some(text) = page.typed.take() else { return };
        let Some(at) = page.on_show() else { return };
        let newest = at + 1 == page.day.reports.len();
        let shown = &mut page.day.reports[at];
        if shown.text == text {
            return;
        }
        if newest && shown.by == "you" {
            shown.text = text;
            shown.made_ms = now_ms();
        } else {
            let long = shown.long;
            page.day.reports.push(Report { made_ms: now_ms(), by: "you".into(), long, text });
            page.at = None;
        }
        save(page);
    });
}

/// The names of `daily::FORMATS`, as `DailyData.formats` has them.
const NAMES: [&str; daily::FORMATS.len()] = ["Bullets", "Paragraphs", "Standup", "Team chat", "Email", "My style"];

/// Today for a phone, with the ticks of the page.
pub(crate) struct ForPhone {
    env: Env,
    date: NaiveDate,
    without: String,
    /// None: the page has not read it.
    day: Option<Day>,
}

/// On the UI thread. The rest of the work is not done there.
pub(crate) fn for_phone() -> ForPhone {
    let date = Local::now().date_naive();
    PAGE.with_borrow(|page| ForPhone { env: page.env.clone(), date, without: page.without.clone(), day: (page.loaded && page.date == Some(date)).then(|| page.day.clone()) })
}

impl ForPhone {
    fn read(&mut self) -> (Brief, Day) {
        let day = self.day.take().unwrap_or_else(|| daily::load(&self.env.data, &self.date));
        (picked((self.env.brief)(self.date), &self.without), day)
    }

    pub(crate) fn lines(mut self) -> serde_json::Value {
        let (brief, day) = self.read();
        let style = daily::load_style(&self.env.data);
        let format = daily::load_format(&self.env.data, &style);
        let lines: Vec<_> = daily::chosen(&brief, &day).into_iter().flat_map(|(project, lines)| lines.into_iter().map(move |line| {
            let start = [line.kind.as_str(), project.as_str()].into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" in ");
            // Said as in the plain list: the phone makes its own from these words.
            let end = match line.state.as_str() { "failed" => " - failed", "unfinished" => " - not finished", _ => "" };
            let text = if start.is_empty() { format!("{}{end}", line.text) } else { format!("{start}: {}{end}", line.text) };
            serde_json::json!({ "id": line.id, "text": text })
        })).collect();
        // The phone starts with the first one: that is the one picked here.
        let mut formats: Vec<_> = daily::FORMATS.iter().zip(NAMES).filter(|((key, _), _)| *key != "style" || !style.trim().is_empty()).collect();
        formats.sort_by_key(|((key, _), _)| *key != format);
        serde_json::json!({ "lines": lines, "formats": formats.into_iter().map(|(_, name)| name).collect::<Vec<_>>() })
    }

    /// Asks the person's own Claude or Codex. Only the lines with these ids are told.
    pub(crate) fn write(mut self, format: &str, ids: &[&str]) -> Result<(NaiveDate, Report), String> {
        let at = NAMES.iter().position(|name| *name == format).ok_or("The PC does not know this format")?;
        let style = daily::load_style(&self.env.data);
        let (brief, mut day) = self.read();
        let all: Vec<Line> = daily::chosen(&brief, &day).into_iter().flat_map(|(_, lines)| lines).collect();
        if !all.iter().any(|line| ids.contains(&line.id.as_str())) {
            return Err("Choose at least one line".into());
        }
        day.left_out.extend(all.into_iter().map(|line| line.id).filter(|id| !ids.contains(&id.as_str())));
        let writers = (self.env.writers)();
        let by = writer(&writers, &self.without).ok_or("Claude or Codex is needed on the PC to write this")?;
        let prompt = daily::prompt(&brief, &day, false, daily::FORMATS[at].0, &style);
        let text = (self.env.ask)(by, &prompt).map_err(|error| format!("The summary could not be written: {error}"))?;
        let text = if style.contains("**") { text } else { text.replace("**", "") };
        Ok((self.date, Report { made_ms: now_ms(), by: by.clone(), long: false, text }))
    }
}

/// On the UI thread: a text a phone asked for joins the others of its day.
pub(crate) fn add_report(date: NaiveDate, report: Report) {
    commit();
    let elsewhere = PAGE.with_borrow_mut(|page| {
        if !page.loaded || page.date != Some(date) {
            return Some((page.env.data.clone(), report));
        }
        page.day.reports.push(report);
        page.at = None;
        save(page);
        None
    });
    match elsewhere {
        Some((data, report)) => background(move || append(&data, &date, report), |()| {}),
        None => show(),
    }
}
fn append(data: &Path, date: &NaiveDate, report: Report) {
    let _one = SAVING.lock().unwrap_or_else(|p| p.into_inner());
    let mut day = daily::load(data, date);
    day.reports.push(report);
    if let Err(error) = daily::save(data, &day) {
        eprintln!("[nubi] daily: {error}");
    }
}

/// Changes a model in place, so that rows keep their focus and a half-done click.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, target: Vec<T>, key: impl Fn(&T) -> SharedString) {
    let keys: Vec<SharedString> = target.iter().map(&key).collect();
    let count = target.len();
    for (at, item) in target.into_iter().enumerate() {
        loop {
            match model.row_data(at) {
                None => model.push(item),
                Some(old) if key(&old) == keys[at] => {
                    if old != item {
                        model.set_row_data(at, item);
                    }
                }
                Some(old) if !keys.contains(&key(&old)) => {
                    model.remove(at);
                    continue;
                }
                Some(_) => model.insert(at, item),
            }
            break;
        }
    }
    while model.row_count() > count {
        model.remove(count);
    }
}

fn row(line: &Line, day: &Day, own: bool) -> DailyRow {
    DailyRow {
        id: line.id.as_str().into(),
        kind: line.kind.as_str().into(),
        text: line.text.as_str().into(),
        detail: line.detail.as_str().into(),
        state: match line.state.as_str() {
            "failed" => "Failed",
            "unfinished" => "Not finished",
            _ => "",
        }
        .into(),
        ticked: !day.left_out.contains(&line.id),
        own,
    }
}

/// Puts the state on the page.
fn show() {
    PAGE.with_borrow_mut(|page| {
        let brief = page.picked();
        let mut wanted: Vec<(String, String, Vec<DailyRow>)> = brief
            .projects
            .iter()
            .filter(|p| !p.lines.is_empty())
            .map(|p| (p.folder.clone(), p.name.clone(), p.lines.iter().map(|l| row(l, &page.day, false)).collect()))
            .collect();
        if !page.day.added.is_empty() {
            let own = page.day.added.iter().map(|(_, l)| row(l, &page.day, true)).collect();
            wanted.push(("+".into(), "Added by you".into(), own));
        }
        let mut groups = vec![];
        for (key, name, rows) in wanted {
            let model = match page.rows.iter().find(|(known, _)| *known == key) {
                Some((_, model)) => model.clone(),
                None => {
                    let model = Rc::new(VecModel::default());
                    page.rows.push((key.clone(), model.clone()));
                    model
                }
            };
            sync(&model, rows, |row| row.id.clone());
            groups.push(DailyGroup { key: key.into(), name: name.into(), rows: ModelRc::from(model) });
        }
        let stage = match (page.loaded, page.loading) {
            (false, false) => "idle",
            (false, true) => "loading",
            _ if page.brief.projects.iter().all(|p| p.lines.is_empty()) && page.day.added.is_empty() && page.day.reports.is_empty() => "empty",
            _ => "brief",
        };
        sync(&page.groups, groups, |group| group.key.clone());
        if let Some(panel) = page.panel.upgrade() {
            fill(panel.global::<DailyData>(), page, &brief, stage);
        }
        if let Some(ui) = page.notch.upgrade() {
            fill(ui.global::<DailyData>(), page, &brief, stage);
        }
    });
}

fn fill(data: DailyData, page: &Page, brief: &Brief, stage: &str) {
    data.set_stage(stage.into());
    data.set_date(page.date.unwrap_or_else(|| Local::now().date_naive()).format("%A %-d %B").to_string().into());
    data.set_any_ticked(!daily::chosen(brief, &page.day).is_empty());
    data.set_own_count(page.day.added.len() as i32);
    data.set_without(page.without.as_str().into());
    data.set_writer(page.writer().map_or("", |w| if w == "codex" { "Codex" } else { "Claude" }).into());
    data.set_writing(page.writing);
    data.set_error(page.error.as_str().into());
    data.set_written(!page.day.reports.is_empty());
    let at = page.on_show();
    data.set_place(at.map_or(0, |at| at as i32 + 1));
    data.set_places(page.day.reports.len() as i32);
    data.set_style(page.style.as_str().into());
    data.set_format(daily::FORMATS.iter().position(|(key, _)| *key == page.format).unwrap_or(0) as i32);
    if page.typed.is_none() {
        data.set_text(at.map_or("", |at| page.day.reports[at].text.as_str()).into());
    }
}

/// Watches for the picked time and puts the question under the notch.
#[derive(Default)]
pub(crate) struct Watch {
    /// The day of the question that is up.
    shown: Option<NaiveDate>,
}

impl Watch {
    pub(crate) fn tick(&mut self, host: &NativeHost, env: &Env, now: DateTime<Local>) {
        let at = with(host, |state| state.settings.daily_at.clone());
        let today = now.date_naive();
        if self.shown.is_some_and(|day| day != today || at.is_empty()) {
            crate::notch::notice::withdraw(host, "daily");
            self.shown = None;
        }
        if at.is_empty() || !daily::due(now, &at, daily::load(&env.data, &today).asked) {
            return;
        }
        let brief = (env.brief)(today);
        let day = daily::load(&env.data, &today);
        if brief.projects.iter().any(|p| !p.lines.is_empty()) || !day.added.is_empty() {
            // Do not disturb is the card's business: the question waits there.
            crate::notch::notice::ask(host, Notice {
                id: "daily".into(),
                title: "Your day is ready to look at".into(),
                yes: "Look".into(),
                no: "Not now".into(),
            });
            self.shown = Some(today);
        }
        mark_asked(&env.data, &today);
    }
}

pub(crate) fn start(host: NativeHost) {
    std::thread::spawn(move || {
        let (env, mut watch) = (Env::default(), Watch::default());
        loop {
            watch.tick(&host, &env, Local::now());
            std::thread::sleep(Duration::from_secs(20));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_older_save_changes_nothing_and_asked_stays() {
        let data = std::env::temp_dir().join(format!("daily-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let date = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let day = |out: &str| Day { date: "2026-12-28".into(), left_out: vec![out.into()], ..Default::default() };
        keep(&data, day("new"), 2);
        keep(&data, day("old"), 1);
        mark_asked(&data, &date);
        assert_eq!((daily::load(&data, &date).left_out, daily::load(&data, &date).asked), (vec!["new".to_string()], true));
        keep(&data, day("newest"), 3);
        assert_eq!((daily::load(&data, &date).left_out, daily::load(&data, &date).asked), (vec!["newest".to_string()], true));
        let _ = std::fs::remove_dir_all(data);
    }
}
