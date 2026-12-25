//! The opened session, its tasks, and the card for coming back.
use super::*;
use crate::{AwayAgent, NotchDetail, NotchTask, StoryRow};
use nubi_core::state::Session;
use std::path::{Path, PathBuf};

/// "Finished", "May be stuck": for the away card.
fn happened(kind: &str) -> &'static str {
    match kind {
        "waiting" => "Needs you",
        "stuck" => "May be stuck",
        "failed" => "Stopped early",
        _ => "Finished",
    }
}

/// Agents write Markdown; the notch shows plain words.
fn plain(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.replace("**", "").replace('`', "").lines() {
        let line = line.trim_end();
        let words = line.trim_start();
        let line = if words.starts_with('#') {
            words.trim_start_matches('#').trim_start().to_owned()
        } else if let Some(item) = words.strip_prefix("- ").or_else(|| words.strip_prefix("* ")) {
            format!("• {item}")
        } else {
            line.to_owned()
        };
        // One empty line is a pause; more are only space.
        if !(line.is_empty() && out.last().is_none_or(String::is_empty)) {
            out.push(line);
        }
    }
    out.join("\n").trim_end().into()
}

/// Files as people know them: from the project folder on.
fn shown(file: &str, cwd: Option<&str>) -> String {
    let path = file.replace('/', "\\");
    let inside = cwd.map(|cwd| cwd.replace('/', "\\").trim_end_matches('\\').to_owned() + "\\").and_then(|cwd| {
        path.get(..cwd.len()).filter(|head| head.eq_ignore_ascii_case(&cwd)).map(|_| path[cwd.len()..].to_owned())
    });
    inside.unwrap_or(path)
}

pub(crate) fn in_repo(cwd: &str) -> bool {
    Path::new(cwd).is_absolute() && Path::new(cwd).ancestors().any(|folder| folder.join(".git").exists())
}

/// The question at the end, which a cut message must not hide.
fn asks(message: &str) -> &str {
    message.rsplit("\n\n").next().filter(|end| end.ends_with('?')).unwrap_or("")
}

/// What the agent said last. Empty while it is at work or waits: then what it does now stands there.
fn message(session: &Session) -> String {
    match &session.done {
        _ if matches!(session.state.as_str(), "working" | "waiting") => String::new(),
        Some(done) if session.free() && !done.failed && !done.message.is_empty() => plain(&done.message),
        _ => session.activity.clone(),
    }
}

/// The last finished steps, oldest first.
pub(crate) fn story(session: &Session, now: u64, most: usize) -> Vec<StoryRow> {
    let (_, steps) = session.story();
    steps[steps.len().saturating_sub(most)..]
        .iter()
        .map(|step| StoryRow { text: step.words().into(), result: step.result.as_str().into(), bad: step.failed, ago: models::ago(now.saturating_sub(step.at_ms)).into() })
        .collect()
}

/// What an agent is on, for how long, and why it does not get on.
pub(crate) fn current(session: &Session, now: u64) -> (String, String, String) {
    let quiet = now.saturating_sub(session.last_event_ms);
    let lasts = if quiet < 60_000 { String::new() } else { format!("for {}", models::span(quiet)) };
    match session.state.as_str() {
        "waiting" => (session.activity.clone(), lasts, String::new()),
        "working" => {
            // The step is over and no other one began: it thinks. A short gap between two steps is not worth a word.
            let thinks = session.last_event == "PostToolUse" && quiet >= 10_000;
            let doing = if thinks || session.activity.is_empty() { "Thinking".into() } else { session.activity.clone() };
            // The story says it already: "Ran npm run build, failed 3 times".
            let told = session.stuck.starts_with("Failed ") && session.story().1.last().is_some_and(|step| step.failed && step.result.starts_with("failed "));
            let trouble = if session.silent { format!("Nothing has happened for {}", models::span(quiet)) } else if told { String::new() } else { session.stuck.clone() };
            (doing, lasts, trouble)
        }
        _ => Default::default(),
    }
}

pub(super) fn connect(ui: &NotchWindow, owner: &Rc<RefCell<Notch>>) {
    let data = ui.global::<NotchData>();
    data.set_detail_files(owner.borrow().files.clone().into());
    data.set_detail_tasks(owner.borrow().tasks.clone().into());
    data.set_detail_story(owner.borrow().story.clone().into());
    data.set_away(owner.borrow().away.clone().into());
    let (this, weak) = (owner.clone(), ui.as_weak());
    data.on_open_session(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        let mut this = this.borrow_mut();
        // Going on to an agent also ends the news.
        let known = with(&this.host, |state| {
            state.away = None;
            state.sessions.contains_key(key.as_str())
        });
        if !known {
            ui.global::<NotchData>().set_request_error("This session has ended".into());
            return;
        };
        this.opened = key.into();
        // Its alert has done its job.
        if this.alert.as_ref().is_some_and(|(alert, _)| alert.session_key.as_ref() == Some(&this.opened)) {
            this.alert = None;
            this.alert_gap = Some(Instant::now());
        }
        ui.set_tab(1);
        this.update(&ui);
    });
    let this = owner.clone();
    data.on_tell(move |key, text| {
        let host = this.borrow().host.clone();
        let result = with(&host, |state| state.tell(&key, &text));
        host.emit_state();
        result.err().unwrap_or_default().into()
    });
    let host = owner.borrow().host.clone();
    data.on_untell(move |key, id| {
        if let Ok(id) = id.parse() {
            with(&host, |state| state.untell(&key, id));
            host.emit_state();
        }
    });
    let host = owner.borrow().host.clone();
    data.on_send_next(move |key| {
        with(&host, |state| state.send_next(&key));
        host.emit_state();
    });
    let this = owner.clone();
    data.on_draft_edited(move |key, text| {
        let words = &mut this.borrow_mut().words;
        if text.is_empty() {
            words.remove(key.as_str());
        } else {
            words.insert(key.into(), text.into());
        }
    });
    let (host, weak) = (owner.borrow().host.clone(), ui.as_weak());
    data.on_session_run(move |key, action| {
        if let (Err(error), Some(ui)) = (actions::session_action(&host, &key, &action), weak.upgrade()) {
            ui.global::<NotchData>().set_request_error(error.into());
        }
    });
    let (host, weak) = (owner.borrow().host.clone(), ui.as_weak());
    data.on_reveal_file(move |key, index| {
        let file = with(&host, |state| {
            let session = state.sessions.get(key.as_str())?;
            let file = session.files().get(usize::try_from(index).ok()?)?;
            Some(PathBuf::from(session.cwd.as_deref().unwrap_or("")).join(file))
        });
        let result = file.ok_or("This file is not known any more".to_string()).and_then(|file| reveal(&file));
        if let (Err(error), Some(ui)) = (result, weak.upgrade()) {
            ui.global::<NotchData>().set_request_error(error.into());
        }
    });
    let host = owner.borrow().host.clone();
    data.on_away_seen(move || {
        with(&host, |state| state.away = None);
        host.emit_state();
    });
}

/// Selects the file in Explorer. Never opens it: an agent may have written a program.
fn reveal(file: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if !file.is_absolute() || !file.exists() {
        return Err("This file is not there any more".into());
    }
    let path = file.display().to_string().replace('/', "\\").replace('"', "");
    std::process::Command::new("explorer").raw_arg(format!("/select,\"{path}\"")).spawn().map(|_| ()).map_err(|error| error.to_string())
}

/// The opened session, in the notch or in the Agents window.
pub(crate) fn detail(state: &Inner, session: &Session, working: u64, now: u64, repo: bool) -> NotchDetail {
    let (mood, ago, attention) = models::mood(session, working, now);
    let files = session.files();
    let facts = if session.free() {
        session.done.as_ref().map(|done| done.facts()).unwrap_or_default()
    } else {
        // The time is beside the state already.
        nubi_core::work::Done { files: files.to_vec(), tests: session.turn.tests, ..Default::default() }.facts()
    };
    let mut letters = facts.chars();
    let facts = letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default();
    let message = message(session);
    let took = session.done.as_ref().map_or(0, |done| done.took_ms);
    let ago = if mood == "Finished" && took >= 60_000 { format!("in {}", nubi_core::work::duration(took)) } else { ago };
    let (doing, lasts, trouble) = current(session, now);
    // It stands in the request then.
    let asked_here = state.pending.values().any(|pending| pending.session_key == session.key) || state.missed.iter().any(|missed| missed.session_key == session.key);
    NotchDetail {
        folder: if session.folder == session.label() { "" } else { &session.folder }.into(),
        asked: session.story().0.into(),
        now: if asked_here { String::new() } else { doing }.into(),
        lasts: lasts.into(),
        trouble: trouble.into(),
        helpers: match (session.compact_queued, session.subagents) {
            (true, _) => "Its conversation is compacted when it is done".into(),
            (_, 0) => String::new(),
            (_, 1) => "1 helper works for it".into(),
            (_, count) => format!("{count} helpers work for it"),
        }
        .into(),
        waits: session.state == "waiting",
        key: session.key.as_str().into(),
        name: session.label().into(),
        provider: session.provider.as_str().into(),
        state: if session.sending.is_some() { "Sending" } else { mood }.into(),
        ago: if session.sending.is_some() { String::new() } else { ago }.into(),
        attention,
        asks: asks(&message).into(),
        message: message.into(),
        can_diff: repo && !facts.is_empty(),
        facts: facts.into(),
        pause: state.queue_note(&session.key).unwrap_or("").into(),
        error: session.action_error.as_deref().unwrap_or("").into(),
        can_send: session.action_target.is_some(),
        free: session.free() && session.sending.is_none() && (session.queue.is_empty() || state.queue_note(&session.key).is_some()),
    }
}

/// Its files as shown, and the tasks that come next.
pub(crate) fn lists(session: &Session) -> (Vec<slint::SharedString>, Vec<NotchTask>) {
    (
        session.files().iter().map(|file| shown(file, session.cwd.as_deref()).into()).collect(),
        session.queue.iter().map(|task| NotchTask { id: task.id.to_string().into(), text: task.text.replace('\n', " ").into() }).collect(),
    )
}

/// "While you were away" lists the most urgent ones.
pub(super) const AWAY_ROWS: usize = 6;

impl Notch {
    /// No agent is chosen: the most urgent one comes into view.
    pub(super) fn close_session(&mut self, ui: &NotchWindow) {
        self.opened.clear();
        ui.global::<NotchData>().set_input_focused(false);
    }

    /// Called with every state update, so the view follows the agent on show.
    pub(super) fn update_session(&mut self, ui: &NotchWindow, state: &Inner, now: u64) {
        let data = ui.global::<NotchData>();
        self.words.retain(|key, _| state.sessions.contains_key(key));
        let Some(session) = state.sessions.get(&self.opened) else {
            if !data.get_detail().key.is_empty() {
                data.set_input_focused(false);
                data.set_detail(NotchDetail::default());
            }
            return;
        };
        let working = self.working.get(&session.key).copied().unwrap_or(now);
        let (files, tasks) = lists(session);
        sync(&self.files, files);
        sync(&self.tasks, tasks);
        // The buttons of a request stay in view, so its story is shorter. A question stands alone.
        let mut kinds = state.pending.values().filter(|pending| pending.session_key == session.key).map(|pending| pending.kind == "question").peekable();
        let most = if kinds.peek().is_some() { 3 } else if session.free() { 4 } else { 6 };
        let question = kinds.any(|question| question);
        sync(&self.story, if question { vec![] } else { story(session, now, most) });
        let mut detail = detail(state, session, working, now, self.repo.0 == session.key && self.repo.1);
        if question {
            detail.asked = "".into();
        }
        if data.get_detail().key != detail.key {
            data.set_draft(self.words.get(&session.key).cloned().unwrap_or_default().into());
        }
        if data.get_detail() != detail {
            data.set_detail(detail);
        }
    }

    pub(super) fn update_away(&mut self, ui: &NotchWindow, state: &mut Inner, now: u64) {
        // Old news is no news.
        if state.away.as_ref().is_some_and(|away| now.saturating_sub(away.to_ms) > 30 * 60_000) {
            state.away = None;
        }
        let data = ui.global::<NotchData>();
        let Some(away) = &state.away else {
            sync(&self.away, vec![]);
            return;
        };
        sync(
            &self.away,
            away.rows
                .iter()
                .take(AWAY_ROWS)
                .map(|row| AwayAgent {
                    key: row.key.as_str().into(),
                    provider: row.provider.as_str().into(),
                    name: row.name.as_str().into(),
                    state: happened(row.kind).into(),
                    text: row.text.as_str().into(),
                    urgent: row.kind != "done",
                })
                .collect(),
        );
        data.set_away_span(nubi_core::work::duration(away.to_ms.saturating_sub(away.from_ms)).into());
        if self.away_shown != away.to_ms && !models::busy(ui) {
            self.away_shown = away.to_ms;
            if !crate::host::dnd_active(state) {
                ui.invoke_land(ui.get_opened());
                self.close_session(ui);
                ui.set_tab(1);
                self.popup = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_and_paths_read_as_plain_words() {
        assert_eq!(plain("## Done\n\n\n- **Fixed** `a.rs`\n* b\n  keeps this\n\n"), "Done\n\n• Fixed a.rs\n• b\n  keeps this");
        assert_eq!(asks("Done.\n\nShip it?"), "Ship it?");
        assert_eq!(asks("Ready? Yes."), "");
        assert_eq!(shown("c:/work/Shop/src/a.rs", Some("C:\\work\\shop")), "src\\a.rs");
        assert_eq!(shown("C:\\work\\shopping\\a.rs", Some("C:\\work\\shop")), "C:\\work\\shopping\\a.rs");
        assert_eq!(shown("src/é.rs", Some("C:\\é")), "src\\é.rs");
        assert!(reveal(Path::new("C:\\nubi\\no such file.rs")).is_err());
        assert!(reveal(Path::new("relative.rs")).is_err());
    }
}
