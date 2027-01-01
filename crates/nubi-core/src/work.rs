//! What an agent did in a turn, whether it is stuck, and the tasks waiting for it.
use crate::protocol::HookMsg;
use crate::session_actions::Target;
use crate::state::{now_ms, Alert, Inner, Session};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_TASKS: usize = 20;
const MAX_TASK_CHARS: usize = 4000;
/// Silence that is not normal: while the agent thinks or writes, and while a tool runs.
const QUIET_MS: u64 = 8 * 60_000;
const QUIET_TOOL_MS: u64 = 15 * 60_000;
/// Typed text must start a turn within this time.
const START_MS: u64 = 10_000;
/// From here on, a limit is kept for the person.
const NEARLY_OUT: f64 = 95.;

/// The turn that is running.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Turn {
    pub started_ms: u64,
    /// The request, in its first line.
    pub asked: String,
    /// What it finished, with the result. Oldest first.
    pub story: Vec<Step>,
    pub files: Vec<String>,
    /// The last test run, if nothing was edited after it.
    pub tests: Option<bool>,
    /// Failures per step: in this turn, and since the last edit.
    #[serde(skip)]
    failures: BTreeMap<String, (u32, u32)>,
}

/// One line of the story: "Ran the tests, 2 failed, 6 min ago".
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub at_ms: u64,
    /// "Ran the tests". For edits it is empty: `files` says it.
    pub text: String,
    /// "2 failed", "passed". Empty when there is nothing to add.
    pub result: String,
    pub failed: bool,
    pub files: Vec<String>,
    /// Which step it was and how often in a row, so that a repeat stays one line.
    #[serde(skip)]
    same: String,
    #[serde(skip)]
    times: u32,
}
impl Step {
    /// "Changed cart.rs and pay.rs", "Changed 6 files".
    pub fn words(&self) -> String {
        let name = |file: &String| file.rsplit(['/', '\\']).next().unwrap_or(file).to_owned();
        match self.files.as_slice() {
            [] => self.text.clone(),
            [one] => format!("Changed {}", name(one)),
            [one, two] => format!("Changed {} and {}", name(one), name(two)),
            files => format!("Changed {} files", files.len()),
        }
    }
}
const MAX_STORY: usize = 12;

/// The turn that ended last.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Done {
    pub ended_ms: u64,
    pub took_ms: u64,
    pub files: Vec<String>,
    pub tests: Option<bool>,
    pub message: String,
    /// It ended early, because of an error.
    pub failed: bool,
    pub asked: String,
    pub story: Vec<Step>,
}
impl Done {
    /// "12 min, 6 files changed, tests passed". Empty when there is nothing worth saying.
    pub fn facts(&self) -> String {
        [
            (self.took_ms >= 60_000).then(|| duration(self.took_ms)),
            match self.files.len() {
                0 => None,
                1 => Some("1 file changed".into()),
                count => Some(format!("{count} files changed")),
            },
            self.tests.map(|passed| if passed { "tests passed" } else { "tests failed" }.into()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<String>>()
        .join(", ")
    }
}

/// "12 min", "1 h 35 min".
pub fn duration(ms: u64) -> String {
    match (ms / 3_600_000, ms / 60_000 % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Task {
    pub id: u64,
    pub text: String,
    /// The person asked for it now: no need to wait for a finished turn.
    pub now: bool,
}

/// Tasks of a session that ended, for the next one in the same process (`/clear` does this).
pub struct Carry {
    target: Target,
    tasks: Vec<Task>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AwayRow {
    pub key: String,
    pub provider: String,
    pub name: String,
    /// "waiting" | "stuck" | "failed" | "done"
    pub kind: &'static str,
    pub text: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Away {
    pub from_ms: u64,
    pub to_ms: u64,
    pub rows: Vec<AwayRow>,
}

/// Which step this was, so that the same one can be recognised when it fails again.
fn step(m: &HookMsg) -> String {
    let input = m.tool_input.as_ref();
    let subject = input.and_then(crate::protocol::command).or_else(|| {
        ["file_path", "notebook_path", "path"].iter().find_map(|key| input?.get(*key)?.as_str()).map(|path| {
            format!("{} {}", m.tool_name.as_deref().unwrap_or("Editing"), path.rsplit(['/', '\\']).next().unwrap_or(path))
        })
    });
    subject.unwrap_or_else(|| m.tool_name.clone().unwrap_or_else(|| "a tool".into())).trim().into()
}

/// Files a finished call changed.
fn edited(m: &HookMsg) -> Vec<String> {
    let Some(input) = m.tool_input.as_ref().filter(|_| m.failed != Some(true)) else {
        return vec![];
    };
    match m.tool_name.as_deref() {
        Some("Edit" | "MultiEdit" | "Write" | "NotebookEdit") => ["file_path", "notebook_path"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(|path| vec![path.to_owned()])
            .unwrap_or_default(),
        Some("apply_patch") => crate::protocol::command(input)
            .map(|patch| crate::protocol::patch_files(&patch).into_iter().map(Into::into).collect())
            .unwrap_or_default(),
        _ => vec![],
    }
}

/// Commands that only look. They tell nothing about the work.
const LOOKS: &[&str] = &[
    "ls", "dir", "cat", "type", "head", "tail", "pwd", "echo", "rg", "grep", "find", "fd", "wc", "tree", "which", "where", "sed -n", "stat", "file", "date", "whoami", "sleep", "ps",
    "git status", "git diff", "git log", "git show", "git branch", "git rev-parse", "git ls-files", "git remote", "gh pr view", "gh pr list", "gh run view", "gh run list",
    "get-content", "get-childitem", "get-item", "get-location", "select-string", "test-path", "write-output", "write-host", "gc", "gci",
];
/// "Run the migration" is what the agent plans; "Ran the migration" is what it did.
const DID: &[(&str, &str)] = &[
    ("run", "Ran"), ("rerun", "Ran"), ("build", "Built"), ("rebuild", "Built"), ("compile", "Compiled"), ("install", "Installed"), ("create", "Created"), ("add", "Added"), ("remove", "Removed"),
    ("delete", "Deleted"), ("commit", "Committed"), ("push", "Pushed"), ("start", "Started"), ("restart", "Restarted"), ("stop", "Stopped"), ("test", "Tested"), ("fix", "Fixed"), ("update", "Updated"),
    ("copy", "Copied"), ("move", "Moved"), ("rename", "Renamed"), ("format", "Formatted"), ("verify", "Verified"), ("generate", "Generated"), ("deploy", "Deployed"), ("download", "Downloaded"), ("check", "Checked"),
];

/// A finished call in the story. None for reading, searching and planning.
fn told(m: &HookMsg) -> Option<String> {
    let input = m.tool_input.as_ref();
    let field = |key: &str| input?.get(key)?.as_str().map(str::trim).filter(|text| !text.is_empty());
    let tool = m.tool_name.as_deref()?;
    match tool {
        "Bash" | "PowerShell" | "shell" | "local_shell" | "exec_command" => {
            if m.tests.is_some() {
                return Some("Ran the tests".into());
            }
            let command = input.and_then(crate::protocol::command)?;
            // The folder it runs in is not the step.
            let main = command.split(['\n', ';', '|', '&']).map(str::trim).find(|part| !part.is_empty() && !part.starts_with("cd ") && !part.to_ascii_lowercase().starts_with("set-location "))?;
            let low = main.to_ascii_lowercase();
            if LOOKS.iter().any(|look| low.strip_prefix(look).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))) {
                return None;
            }
            let did = field("description").and_then(|text| {
                let (verb, rest) = text.split_once(' ')?;
                let (_, did) = DID.iter().find(|(plan, _)| verb.eq_ignore_ascii_case(plan))?;
                Some(format!("{did} {rest}"))
            });
            Some(crate::state::headline(&did.unwrap_or_else(|| format!("Ran {main}"))))
        }
        "Task" | "Agent" => Some(field("description").map_or_else(|| "A helper finished".into(), |text| crate::state::headline(&format!("A helper finished: {text}")))),
        _ => {
            let (_, action) = tool.strip_prefix("mcp__")?.split_once("__")?;
            Some(format!("Used {}", action.replace(['_', '-'], " ")))
        }
    }
}

/// Adds a finished call to the story. Edits in a row are one line, and so is a step that is tried again.
fn tell_step(turn: &mut Turn, m: &HookMsg, files: &[String], now: u64) {
    let last = turn.story.last_mut();
    if !files.is_empty() {
        let fresh = |known: &[String]| files.iter().filter(|file| !known.iter().any(|old| old.eq_ignore_ascii_case(file))).cloned().collect::<Vec<_>>();
        match last.filter(|step| !step.files.is_empty()) {
            Some(step) => {
                let new = fresh(&step.files);
                step.files.extend(new);
                step.at_ms = now;
            }
            None => turn.story.push(Step { at_ms: now, files: files.to_vec(), ..Default::default() }),
        }
    } else if let Some(text) = told(m) {
        let failed = m.failed == Some(true) || m.tests == Some(false);
        let same = step(m);
        let times = last.as_ref().filter(|step| step.same == same && step.failed && failed).map_or(1, |step| step.times + 1);
        let result = match (m.tests, m.tests_failed) {
            (Some(true), _) => "passed".into(),
            (_, Some(count)) => format!("{count} failed"),
            _ if failed && times > 1 => format!("failed {times} times"),
            _ if failed => "failed".into(),
            _ => String::new(),
        };
        let line = Step { at_ms: now, text, result, failed, files: vec![], same, times };
        match last.filter(|step| step.same == line.same) {
            Some(step) => *step = line,
            None => turn.story.push(line),
        }
    }
    if turn.story.len() > MAX_STORY {
        turn.story.remove(0);
    }
}

/// Follows a hook event. Returns what to warn about, if the agent got stuck by it.
pub(crate) fn follow(session: &mut Session, m: &HookMsg, now: u64) -> Option<String> {
    if session.silent {
        session.silent = false;
        session.stuck.clear();
    }
    let turn = &mut session.turn;
    match m.event.as_str() {
        "UserPromptSubmit" => {
            *turn = Turn { started_ms: now, asked: crate::state::headline(m.message.as_deref().unwrap_or("")), ..Default::default() };
            session.stuck.clear();
            session.sending = None;
            session.held = false;
        }
        "PostToolUse" => {
            if turn.started_ms == 0 {
                turn.started_ms = now;
            }
            let files = edited(m);
            tell_step(turn, m, &files, now);
            if !files.is_empty() {
                turn.tests = None;
                session.stuck.clear();
                turn.failures.values_mut().for_each(|(_, since_edit)| *since_edit = 0);
                for file in files {
                    if !turn.files.iter().any(|known| known.eq_ignore_ascii_case(&file)) {
                        turn.files.push(file);
                    }
                }
            }
            if m.tests.is_some() {
                turn.tests = m.tests;
            }
            let step = step(m);
            if m.failed == Some(false) && turn.failures.remove(&step).is_some() && session.stuck.ends_with(&format!(": {}", crate::state::headline(&step))) {
                session.stuck.clear();
            }
            if m.failed == Some(true) {
                let (total, since_edit) = turn.failures.entry(step.clone()).or_default();
                *total += 1;
                *since_edit += 1;
                if *since_edit == 3 || *total == 6 {
                    session.stuck = format!("Failed {total} times: {}", crate::state::headline(&step));
                    return Some(session.stuck.clone());
                }
            }
        }
        "PreToolUse" | "PreModelRequest" if turn.started_ms == 0 => turn.started_ms = now,
        "Stop" | "StopFailure" => {
            let turn = std::mem::take(turn);
            session.stuck.clear();
            session.done = Some(Done {
                ended_ms: now,
                took_ms: if turn.started_ms == 0 { 0 } else { now.saturating_sub(turn.started_ms) },
                files: turn.files,
                tests: turn.tests,
                message: String::new(),
                failed: m.event == "StopFailure",
                asked: turn.asked,
                story: turn.story,
            });
        }
        "Interrupt" => session.stuck.clear(),
        _ => {}
    }
    None
}

/// Why a turn ended early, in words.
pub(crate) fn failure(reason: Option<&str>) -> String {
    match reason.unwrap_or("") {
        "rate_limit" => "Stopped: the usage limit is reached".into(),
        "authentication_failed" | "oauth_org_not_allowed" => "Stopped: sign in again".into(),
        "billing_error" => "Stopped: a billing problem".into(),
        "overloaded" | "server_error" => "Stopped: the service did not answer".into(),
        _ => "Stopped by an error".into(),
    }
}

fn clean(text: &str) -> String {
    // A control character could press a key in the terminal. Only line breaks stay.
    text.replace("\r\n", "\n").chars().filter(|c| *c == '\n' || !c.is_control()).collect::<String>().trim().into()
}

impl Inner {
    /// Gives a session its next task. It goes out at once when the agent is free.
    pub fn tell(&mut self, key: &str, text: &str) -> Result<(), String> {
        let text = clean(text);
        if text.is_empty() {
            return Err("Type something first".into());
        }
        if text.chars().count() > MAX_TASK_CHARS {
            return Err(format!("Too long to type for you. Keep it under {MAX_TASK_CHARS} characters."));
        }
        self.next_id += 1;
        let id = self.next_id;
        let paused = self.queue_note(key).is_some();
        let session = self.sessions.get_mut(key).ok_or("This session has ended")?;
        if session.action_target.is_none() {
            return Err("Nubi cannot find this agent's process. Answer in its terminal.".into());
        }
        if session.queue.len() >= MAX_TASKS {
            return Err(format!("{MAX_TASKS} tasks are waiting already"));
        }
        let now = (session.queue.is_empty() || paused) && session.sending.is_none() && session.free();
        session.action_error = None;
        // What the person says to a paused agent is its answer. It goes before the tasks.
        let place = if now { 0 } else { session.queue.len() };
        session.queue.insert(place, Task { id, text, now });
        Ok(())
    }

    pub fn untell(&mut self, key: &str, id: u64) {
        if let Some(session) = self.sessions.get_mut(key) {
            session.queue.retain(|task| task.id != id);
        }
    }

    /// "Send next": the person looked, and wants the queue to go on.
    pub fn send_next(&mut self, key: &str) {
        if let Some(session) = self.sessions.get_mut(key) {
            session.held = false;
            session.action_error = None;
            if let Some(task) = session.queue.first_mut() {
                task.now = true;
            }
        }
    }

    fn nearly_out(&self, session: &Session) -> bool {
        let now = (now_ms() / 1000) as i64;
        self.usage.get(&crate::accounts::key(&session.provider, &session.account)).is_some_and(|usage| {
            usage.windows.iter().any(|window| window.used_percent >= NEARLY_OUT && window.resets_at.is_some_and(|at| at > now))
        })
    }

    /// Why the queue does not go on by itself. None while it runs or is empty.
    pub fn queue_note(&self, key: &str) -> Option<&'static str> {
        let session = self.sessions.get(key)?;
        let first = session.queue.first()?;
        if first.now || session.sending.is_some() || !session.free() {
            return None;
        }
        if session.held {
            return Some("Paused: the last task did not start");
        }
        match &session.done {
            _ if self.nearly_out(session) => Some("Paused: the limit is nearly used up"),
            Some(done) if done.failed => Some("Paused: it stopped with an error"),
            Some(done) if session.state == "done" && done.message.trim_end().ends_with('?') => Some("Paused: it asked you something"),
            _ if session.state != "done" => Some("Paused: it did not finish the last task"),
            _ => None,
        }
    }

    /// The text to type now, if this session is ready for it. The caller types it and reports back.
    pub fn next_task(&mut self, key: &str, now: u64) -> Option<(Target, Task)> {
        // The text would answer an open request.
        if self.pending.values().any(|pending| pending.session_key == key) || self.queue_note(key).is_some() {
            return None;
        }
        let session = self.sessions.get_mut(key)?;
        if !session.free() || session.compact_queued || session.sending.is_some() || now.saturating_sub(session.last_event_ms) < 500 {
            return None;
        }
        let target = session.action_target.clone()?;
        if session.queue.is_empty() {
            return None;
        }
        let task = session.queue.remove(0);
        session.sending = Some((task.text.clone(), now));
        Some((target, task))
    }

    pub fn task_typed(&mut self, key: &str, mut task: Task, result: Result<(), String>) {
        let Some(session) = self.sessions.get_mut(key) else {
            return;
        };
        if let Err(error) = result {
            session.sending = None;
            session.held = true;
            session.action_error = Some(error);
            task.now = false;
            session.queue.insert(0, task);
        }
    }

    /// Typed, but no turn began. Commands such as `/clear` never start one.
    pub fn check_typed(&mut self, now: u64) -> bool {
        let mut changed = false;
        for session in self.sessions.values_mut() {
            let Some((text, at)) = &session.sending else { continue };
            if now.saturating_sub(*at) < START_MS {
                continue;
            }
            if !text.starts_with('/') {
                session.held = true;
                session.action_error = Some("Nubi typed it, but the agent did not start. Look at its terminal.".into());
            }
            session.sending = None;
            changed = true;
        }
        changed
    }

    /// Keeps the tasks when a session is replaced by another one in the same process.
    pub(crate) fn leave_tasks(&mut self, key: &str) {
        if let Some(session) = self.sessions.get_mut(key) {
            // A command from the queue ended it, so the queue goes on.
            let ours = session.sending.as_ref().is_some_and(|(text, _)| text.starts_with('/'));
            let mut tasks = std::mem::take(&mut session.queue);
            if let (Some(target), Some(first)) = (session.action_target.clone(), tasks.first_mut()) {
                first.now |= ours;
                self.carry = Some(Carry { target, tasks });
            }
        }
    }
    /// One process has one conversation: tasks and the process move to the session that is there now.
    pub fn take_tasks(&mut self, key: &str) {
        let Some(target) = self.sessions.get(key).and_then(|session| session.action_target.clone()) else {
            return;
        };
        let replaced: Vec<String> = self.sessions.values().filter(|other| other.key != key && other.action_target.as_ref() == Some(&target)).map(|other| other.key.clone()).collect();
        for other in replaced {
            self.leave_tasks(&other);
            if let Some(other) = self.sessions.get_mut(&other) {
                other.action_target = None;
                other.compact_queued = false;
                other.sending = None;
            }
        }
        if self.carry.as_ref().is_some_and(|carry| carry.target == target) {
            let mut tasks = self.carry.take().unwrap().tasks;
            let session = self.sessions.get_mut(key).unwrap();
            tasks.append(&mut session.queue);
            session.queue = tasks;
        }
    }

    /// Sessions that went silent while working. `awake_ms`: since when the PC has been awake.
    pub fn check_silence(&mut self, now: u64, awake_ms: u64) -> Vec<Alert> {
        let mut alerts = vec![];
        let asked: Vec<String> = self.pending.values().map(|pending| pending.session_key.clone()).collect();
        for session in self.sessions.values_mut() {
            if session.state != "working" || !session.stuck.is_empty() || asked.contains(&session.key) {
                continue;
            }
            let quiet = now.saturating_sub(session.last_event_ms.max(awake_ms));
            let tool = session.last_event == "PreToolUse";
            if quiet < if tool { QUIET_TOOL_MS } else { QUIET_MS } {
                continue;
            }
            // The terminal was closed: nothing is stuck, it is over.
            if session.action_target.as_ref().is_some_and(|target| !target.available()) {
                session.state = "stale".into();
                continue;
            }
            let minutes = quiet / 60_000;
            session.silent = true;
            session.stuck = if tool && !session.activity.is_empty() {
                format!("{minutes} min on one step: {}", session.activity)
            } else {
                format!("Nothing new for {minutes} min")
            };
            alerts.push(stuck_alert(session, now));
        }
        alerts
    }

    /// What happened between two moments, most urgent first.
    pub fn away(&self, from_ms: u64, to_ms: u64) -> Option<Away> {
        let mut rows: Vec<AwayRow> = self
            .sessions
            .values()
            .filter(|session| self.settings.wants(&session.provider) && (session.last_event_ms >= from_ms || !session.stuck.is_empty()))
            // These have a card of their own in the same place.
            .filter(|session| !self.missed.iter().any(|missed| missed.session_key == session.key) && !self.pending.values().any(|pending| pending.session_key == session.key))
            .filter_map(|session| {
                let ended = session.done.as_ref().filter(|done| done.ended_ms >= from_ms);
                let (kind, text) = if session.state == "waiting" {
                    ("waiting", session.activity.clone())
                } else if !session.stuck.is_empty() {
                    ("stuck", session.stuck.clone())
                } else if session.state == "working" {
                    return None;
                } else {
                    let done = ended?;
                    let facts = done.facts();
                    if done.failed {
                        ("failed", session.activity.clone())
                    } else {
                        ("done", if facts.is_empty() { session.activity.clone() } else { facts })
                    }
                };
                Some(AwayRow {
                    key: session.key.clone(),
                    provider: session.provider.clone(),
                    name: session.label(),
                    kind,
                    text,
                })
            })
            .collect();
        let rank = |kind: &str| ["waiting", "stuck", "failed", "done"].iter().position(|known| *known == kind);
        rows.sort_by_key(|row| rank(row.kind));
        (!rows.is_empty()).then_some(Away { from_ms, to_ms, rows })
    }
}

pub(crate) fn stuck_alert(session: &Session, now: u64) -> Alert {
    Alert {
        ts: now,
        provider: session.provider.clone(),
        kind: "stuck".into(),
        title: "May be stuck".into(),
        body: session.stuck.clone(),
        session_key: Some(session.key.clone()),
        queued: false,
    }
}

impl Session {
    /// What the person asked for and what was done, in the turn that runs or in the last one.
    pub fn story(&self) -> (&str, &[Step]) {
        match &self.done {
            Some(done) if self.free() => (&done.asked, &done.story),
            _ => (&self.turn.asked, &self.turn.story),
        }
    }
    /// What the person answered is part of the story.
    pub fn answered(&mut self, text: &str, now: u64) {
        self.turn.story.push(Step { at_ms: now, text: text.into(), ..Default::default() });
    }
    /// The agent waits for the next prompt, so text typed now becomes one.
    pub fn free(&self) -> bool {
        matches!(self.state.as_str(), "idle" | "done" | "stale")
    }
    /// Changed in the turn that runs, or in the last one.
    pub fn files(&self) -> &[String] {
        match &self.done {
            Some(done) if self.free() => &done.files,
            _ => &self.turn.files,
        }
    }
    pub fn label(&self) -> String {
        if self.name.is_empty() { &self.folder } else { &self.name }.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Usage, Window};
    use serde_json::json;

    fn msg(event: &str) -> HookMsg {
        HookMsg { provider: "claude".into(), event: event.into(), session_id: "s1".into(), cwd: Some("C:\\work\\shop".into()), ..Default::default() }
    }
    fn ran(command: &str, failed: bool) -> HookMsg {
        HookMsg { tool_name: Some("Bash".into()), tool_input: Some(json!({"command": command})), failed: Some(failed), ..msg("PostToolUse") }
    }
    fn wrote(file: &str) -> HookMsg {
        HookMsg { tool_name: Some("Edit".into()), tool_input: Some(json!({"file_path": file})), failed: Some(false), ..msg("PostToolUse") }
    }
    fn target() -> Target {
        Target { pid: 1, born: 2, provider: "claude".into() }
    }
    const KEY: &str = "claude:s1";
    /// A session with a process, after a finished turn. Time is moved back so the queue may run.
    fn finished(message: &str) -> Inner {
        let mut state = Inner::default();
        state.on_event(&msg("UserPromptSubmit"));
        state.sessions.get_mut(KEY).unwrap().action_target = Some(target());
        state.on_event(&HookMsg { message: Some(message.into()), ..msg("Stop") });
        state
    }
    fn next(state: &mut Inner) -> Option<String> {
        state.next_task(KEY, now_ms() + 1000).map(|(_, task)| task.text)
    }

    #[test]
    fn a_finished_turn_says_what_changed() {
        let mut state = Inner::default();
        state.on_event(&msg("UserPromptSubmit"));
        state.sessions.get_mut(KEY).unwrap().turn.started_ms -= 12 * 60_000;
        state.on_event(&wrote("C:\\work\\shop\\a.rs"));
        state.on_event(&HookMsg { tests: Some(true), ..ran("cargo test", false) });
        state.on_event(&wrote("c:\\work\\shop\\A.rs"));
        assert_eq!(state.sessions[KEY].turn.tests, None, "an edit after the tests makes them old");
        state.on_event(&HookMsg { tests: Some(true), ..ran("cargo test", false) });
        state.on_event(&HookMsg { tool_name: Some("apply_patch".into()), tool_input: Some(json!({"command": "*** Update File: b.rs"})), ..msg("PostToolUse") });
        state.on_event(&HookMsg { failed: Some(true), ..wrote("C:\\never.rs") });
        state.on_event(&HookMsg { tests: Some(false), ..ran("cargo test", true) });
        state.on_event(&HookMsg { message: Some("All good.\n\nShip it?".into()), ..msg("Stop") });
        let done = state.sessions[KEY].done.clone().unwrap();
        assert_eq!(done.facts(), "12 min, 2 files changed, tests failed");
        assert_eq!(done.message, "All good.\n\nShip it?");
        assert_eq!(Done { took_ms: 125 * 60_000, files: vec!["a".into()], ..Default::default() }.facts(), "2 h 5 min, 1 file changed");
        assert_eq!(Done::default().facts(), "");
    }

    #[test]
    fn the_same_failure_again_and_again_is_stuck() {
        let mut state = Inner::default();
        state.on_event(&msg("UserPromptSubmit"));
        let mut warned = |m: HookMsg| state.on_event(&m).map(|alert| (alert.kind, alert.body));
        assert_eq!(warned(ran("npm run build", true)), None);
        assert_eq!(warned(ran("ls", false)), None);
        assert_eq!(warned(ran("npm run build", true)), None);
        assert_eq!(warned(ran("npm run build", true)), Some(("stuck".into(), "Failed 3 times: npm run build".into())));
        assert_eq!(warned(ran("npm run build", true)), None, "one warning is enough");
        // Editing between the runs is work, up to a point.
        assert_eq!(warned(wrote("a.rs")), None);
        assert_eq!(warned(ran("npm run build", true)), None);
        assert_eq!(warned(wrote("a.rs")), None);
        assert_eq!(warned(ran("npm run build", true)).unwrap().1, "Failed 6 times: npm run build");
        assert_eq!(warned(ran("npm run build", false)), None);
        assert_eq!(state.sessions[KEY].stuck, "");
    }

    #[test]
    fn silence_counts_only_while_working_and_awake() {
        let mut state = Inner::default();
        state.on_event(&msg("UserPromptSubmit"));
        let start = now_ms();
        let minutes = |count: u64| start + count * 60_000;
        assert!(state.check_silence(minutes(7), 0).is_empty());
        assert!(state.check_silence(minutes(60), minutes(58)).is_empty(), "the PC slept");
        assert_eq!(state.check_silence(minutes(9), 0)[0].body, "Nothing new for 9 min");
        assert!(state.check_silence(minutes(10), 0).is_empty(), "said once");
        state.on_event(&HookMsg { tool_name: Some("Bash".into()), tool_input: Some(json!({"command": "cargo test"})), ..msg("PreToolUse") });
        assert_eq!(state.sessions[KEY].stuck, "", "a sign of life");
        assert!(state.check_silence(minutes(14), 0).is_empty(), "a tool may take longer");
        assert_eq!(state.check_silence(minutes(16) + 1_000, 0)[0].body, "16 min on one step: Running cargo test");
        state.on_event(&msg("Stop"));
        assert!(state.check_silence(minutes(90), 0).is_empty());
        // The process is gone: over, not stuck.
        state.on_event(&msg("UserPromptSubmit"));
        state.sessions.get_mut(KEY).unwrap().action_target = Some(target());
        assert!(state.check_silence(minutes(90), 0).is_empty());
        assert_eq!(state.sessions[KEY].state, "stale");
    }

    #[test]
    fn a_reply_goes_out_when_the_agent_is_free_and_the_queue_after_each_finish() {
        let mut state = finished("Done.");
        assert!(state.tell(KEY, " \u{1b}\r\n ").is_err());
        assert!(state.tell(KEY, &"x".repeat(MAX_TASK_CHARS + 1)).is_err());
        state.tell(KEY, "fix\u{1b}[A it\r\nnow\u{7}").unwrap();
        state.tell(KEY, "then this").unwrap();
        assert_eq!(state.next_task(KEY, now_ms()), None, "the prompt needs a moment to appear");
        assert_eq!(next(&mut state).as_deref(), Some("fix[A it\nnow"), "no key presses inside the text");
        assert_eq!(next(&mut state), None, "one at a time");
        state.on_event(&msg("UserPromptSubmit"));
        assert_eq!(next(&mut state), None, "it is working");
        state.on_event(&HookMsg { message: Some("Fixed.".into()), ..msg("Stop") });
        assert_eq!(next(&mut state).as_deref(), Some("then this"));
        assert!(state.tell("claude:gone", "x").is_err());
        state.sessions.get_mut(KEY).unwrap().action_target = None;
        assert!(state.tell(KEY, "x").is_err());
    }

    #[test]
    fn the_queue_pauses_when_the_person_should_look() {
        let queued = |message: &str| {
            let mut state = finished("Done.");
            state.on_event(&msg("UserPromptSubmit"));
            state.tell(KEY, "next").unwrap();
            state.on_event(&HookMsg { message: Some(message.into()), ..msg("Stop") });
            state
        };
        assert_eq!(next(&mut queued("Done.")).as_deref(), Some("next"));

        let mut asked = queued("Two ways.\nWhich one do you want?");
        assert_eq!(asked.queue_note(KEY), Some("Paused: it asked you something"));
        assert_eq!(next(&mut asked), None);
        let mut answered = queued("Which one?");
        answered.tell(KEY, "the first").unwrap();
        assert_eq!(next(&mut answered).as_deref(), Some("the first"), "an answer goes before the tasks");
        answered.on_event(&msg("UserPromptSubmit"));
        answered.on_event(&HookMsg { message: Some("Done.".into()), ..msg("Stop") });
        assert_eq!(next(&mut answered).as_deref(), Some("next"));
        let mut long = queued(&crate::protocol::shorten(&("word ".repeat(900) + "Which one?")));
        assert_eq!(next(&mut long), None, "a long message keeps its question");
        asked.send_next(KEY);
        assert_eq!(asked.queue_note(KEY), None);
        assert_eq!(next(&mut asked).as_deref(), Some("next"));

        let mut limited = queued("Done.");
        limited.usage.insert("claude".into(), Usage { windows: vec![Window { used_percent: 96., resets_at: Some(i64::MAX), ..Default::default() }], ..Default::default() });
        assert_eq!(next(&mut limited), None);
        limited.usage.get_mut("claude").unwrap().windows[0].resets_at = Some(1);
        assert_eq!(next(&mut limited).as_deref(), Some("next"), "the limit has started over");

        // Escape in the terminal: Claude only says that it is idle, a minute later.
        let mut stopped = queued("Done.");
        stopped.on_event(&msg("UserPromptSubmit"));
        stopped.on_event(&HookMsg { notification_type: Some("idle_prompt".into()), ..msg("Notification") });
        assert_eq!(next(&mut stopped), None);
        assert!(stopped.queue_note(KEY).is_some());

        let mut failed = queued("Done.");
        failed.on_event(&msg("UserPromptSubmit"));
        let alert = failed.on_event(&HookMsg { message: Some("rate_limit".into()), ..msg("StopFailure") }).unwrap();
        assert_eq!(alert.kind, "stopped");
        assert_eq!(failed.sessions[KEY].activity, "Stopped: the usage limit is reached");
        assert_eq!(failed.queue_note(KEY), Some("Paused: it stopped with an error"));

        // An open request must never be answered by a task.
        let mut waiting = queued("Done.");
        let (tx, _rx) = tokio::sync::oneshot::channel();
        waiting.add_pending(&msg("PermissionRequest"), tx, 60_000);
        waiting.send_next(KEY);
        assert_eq!(next(&mut waiting), None);
        waiting.pending.clear();
        waiting.on_event(&msg("PermissionRequest"));
        waiting.send_next(KEY);
        assert_eq!(next(&mut waiting), None);
    }

    #[test]
    fn text_that_did_not_arrive_holds_the_queue_and_is_not_sent_twice() {
        let mut state = finished("Done.");
        state.tell(KEY, "one").unwrap();
        state.tell(KEY, "two").unwrap();
        let (_, task) = state.next_task(KEY, now_ms() + 1000).unwrap();
        state.task_typed(KEY, task, Err("No console".into()));
        assert_eq!(state.sessions[KEY].queue.len(), 2);
        assert_eq!(next(&mut state), None);
        state.send_next(KEY);
        assert_eq!(next(&mut state).as_deref(), Some("one"));
        assert!(!state.check_typed(now_ms()));
        assert!(state.check_typed(now_ms() + 60_000));
        assert!(state.sessions[KEY].action_error.is_some());
        assert_eq!(state.sessions[KEY].queue.len(), 1, "it may have arrived, so it is not sent again");
        assert_eq!(next(&mut state), None);
        state.untell(KEY, state.sessions[KEY].queue[0].id);
        assert!(state.sessions[KEY].queue.is_empty());
        // A command starts no turn, and that is fine.
        state.tell(KEY, "/clear").unwrap();
        state.sessions.get_mut(KEY).unwrap().held = false;
        assert_eq!(next(&mut state).as_deref(), Some("/clear"));
        state.check_typed(now_ms() + 60_000);
        assert_eq!(state.sessions[KEY].action_error, None);
    }

    #[test]
    fn clearing_the_conversation_keeps_the_tasks() {
        for ends in [true, false] {
            let mut state = finished("Done.");
            state.tell(KEY, "/clear").unwrap();
            state.tell(KEY, "after").unwrap();
            assert_eq!(next(&mut state).as_deref(), Some("/clear"));
            if ends {
                state.on_event(&msg("SessionEnd"));
            }
            let fresh = HookMsg { session_id: "s2".into(), ..msg("SessionStart") };
            state.on_event(&fresh);
            state.sessions.get_mut("claude:s2").unwrap().action_target = Some(target());
            state.take_tasks("claude:s2");
            assert_eq!(state.next_task("claude:s2", now_ms() + 1000).unwrap().1.text, "after");
        }
    }

    #[test]
    fn the_away_card_lists_what_happened_meanwhile() {
        let mut state = finished("Done.");
        let now = now_ms();
        assert_eq!(state.away(now + 5000, now + 9000), None, "it finished before");
        state.on_event(&HookMsg { session_id: "s2".into(), ..msg("PreToolUse") });
        state.on_event(&HookMsg { session_id: "s3".into(), message: Some("server_error".into()), ..msg("StopFailure") });
        let away = state.away(now - 1000, now + 9000).unwrap();
        let rows: Vec<_> = away.rows.iter().map(|row| (row.key.as_str(), row.kind, row.text.as_str())).collect();
        assert_eq!(rows, [("claude:s3", "failed", "Stopped: the service did not answer"), (KEY, "done", "Done.")]);
        state.settings.providers = "codex".into();
        assert_eq!(state.away(now - 1000, now + 9000), None);
    }

    #[test]
    fn the_story_is_told_in_finished_steps() {
        let mut state = Inner::default();
        state.on_event(&HookMsg { message: Some("Keep the cart when a payment fails\nand push it".into()), ..msg("UserPromptSubmit") });
        for m in [
            HookMsg { tool_name: Some("Read".into()), tool_input: Some(json!({"file_path": "a.rs"})), failed: Some(false), ..msg("PostToolUse") },
            wrote("C:\\work\\shop\\cart.rs"),
            ran("git status", false),
            wrote("C:\\work\\shop\\pay.rs"),
            wrote("c:\\work\\shop\\Cart.rs"),
            HookMsg { tests: Some(false), tests_failed: Some(2), ..ran("cargo test", true) },
            ran("cd web && npm run build", true),
            ran("cd web && npm run build", true),
            HookMsg { tool_input: Some(json!({"command": "sh migrate.sh", "description": "Run the migration"})), ..ran("", false) },
            HookMsg { tests: Some(true), ..ran("cargo test", false) },
        ] {
            state.on_event(&m);
        }
        let told = |session: &Session| session.story().1.iter().map(|step| (step.words(), step.result.clone())).collect::<Vec<_>>();
        let expected = [("Changed cart.rs and pay.rs", ""), ("Ran the tests", "2 failed"), ("Ran npm run build", "failed 2 times"), ("Ran the migration", ""), ("Ran the tests", "passed")].map(|(words, result)| (words.to_string(), result.to_string()));
        assert_eq!(told(&state.sessions[KEY]), expected);
        assert_eq!(state.sessions[KEY].story().0, "Keep the cart when a payment fails");
        state.on_event(&msg("Stop"));
        assert_eq!(told(&state.sessions[KEY]), expected, "a finished turn keeps its story");
    }
}
