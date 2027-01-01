//! In-memory app state: sessions, pending approvals, alerts, usage.
use crate::protocol::{HookMsg, Reply};
use crate::settings::Settings;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use tokio::sync::oneshot;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The event of a session that Nubi found in Claude's own list.
const FOUND: &str = "Found";
const STALE_MS: u64 = 2 * 3600 * 1000;
const DROP_MS: u64 = 12 * 3600 * 1000;
/// Longer than one step of a sub-agent usually takes. It counts again with its next step.
const HELPER_MS: u64 = 15 * 60 * 1000;
const MAX_ALERTS: usize = 50;

#[derive(Serialize, Clone, Debug)]
pub struct Session {
    pub key: String,
    pub provider: String,
    pub session_id: String,
    pub cwd: Option<String>,
    pub folder: String,
    /// Session title: Claude `/rename` or its auto title, Codex thread name. Empty until known.
    pub name: String,
    #[serde(skip)]
    pub name_checked_ms: u64,
    /// The name is its title, not the first words of the request.
    #[serde(skip)]
    pub titled: bool,
    /// "idle" | "working" | "waiting" | "done" | "stale"
    pub state: String,
    pub attention: bool,
    /// What the agent is doing, asking, or last said, in one line. Empty until known.
    pub activity: String,
    pub last_event: String,
    pub last_event_ms: u64,
    pub subagents: i32,
    /// Its sub-agents that can be told apart, and when each was last heard of.
    #[serde(skip)]
    pub helpers: HashMap<String, u64>,
    /// The Claude account it runs with. Empty for the main one.
    pub account: String,
    pub context_tokens: Option<u64>,
    #[serde(skip)]
    pub pids: Vec<u32>,
    #[serde(skip)]
    pub window: u64,
    #[serde(skip)]
    pub action_target: Option<crate::session_actions::Target>,
    /// A Claude background session: it runs without a terminal window.
    #[serde(skip)]
    pub job: Option<String>,
    pub compact_queued: bool,
    pub action_error: Option<String>,
    #[serde(skip)]
    pub transcript_path: Option<String>,
    pub turn: crate::work::Turn,
    pub done: Option<crate::work::Done>,
    /// Why it looks stuck. Empty when it does not.
    pub stuck: String,
    /// It looks stuck only because nothing arrives: any event ends that.
    #[serde(skip)]
    pub silent: bool,
    pub queue: Vec<crate::work::Task>,
    /// Text typed into the terminal, until the agent starts on it.
    #[serde(skip)]
    pub sending: Option<(String, u64)>,
    /// The queue waits for "Send next".
    #[serde(skip)]
    pub held: bool,
}

pub struct Pending {
    pub id: u64,
    /// "permission" | "question"
    pub kind: String,
    pub provider: String,
    pub session_key: String,
    pub folder: String,
    pub name: String,
    pub tool_name: Option<String>,
    pub tool_input: Option<Value>,
    pub created_ms: u64,
    pub expires_ms: u64,
    /// Rules that "Always allow" would save.
    pub always: Vec<Value>,
    /// The pointer is over the card: the countdown is paused.
    pub held: bool,
    pub tx: Option<oneshot::Sender<Reply>>,
}

/// A request the notch held until its takeover time ran out; it now waits in the terminal.
/// Kept so the notch can say so until the user dismisses it or the session moves on.
#[derive(Serialize, Clone, Debug)]
pub struct Missed {
    pub id: u64,
    pub kind: String,
    pub provider: String,
    pub session_key: String,
    pub folder: String,
    pub name: String,
    pub created_ms: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct Alert {
    pub ts: u64,
    pub provider: String,
    /// "done" | "permission" | "question" | "idle" | "info" | "stuck" | "stopped"
    pub kind: String,
    pub title: String,
    pub body: String,
    pub session_key: Option<String>,
    /// Shown while DND was on (queued, no pill/sound).
    pub queued: bool,
}

/// A quiet question under the closed notch. It stays until it is answered.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Notice {
    /// "crash" | "daily". There is one of each at most.
    pub id: String,
    pub title: String,
    pub yes: String,
    pub no: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Window {
    pub id: String,
    pub label: String,
    pub used_percent: f64,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Usage {
    pub provider: String,
    /// The Claude account it belongs to. Empty for the main one.
    pub account: String,
    /// "ok" | "needs_auth" | "unavailable" | "error" | "backoff" | "disabled"
    pub status: String,
    pub message: Option<String>,
    pub windows: Vec<Window>,
    /// Time of the last successful nonempty usage update, not the last attempt.
    pub fetched_ms: Option<u64>,
}

#[derive(Default)]
pub struct Inner {
    pub settings: Settings,
    /// Last time the status line told the usage of an account (ms), by usage key. While recent, the API is not polled.
    pub live_ms: HashMap<String, u64>,
    pub sessions: BTreeMap<String, Session>,
    pub pending: HashMap<u64, Pending>,
    pub missed: Vec<Missed>,
    pub alerts: VecDeque<Alert>,
    pub usage: BTreeMap<String, Usage>,
    pub dnd_manual: bool,
    pub next_id: u64,
    pub pipe_error: Option<String>,
    pub hooks: HashMap<String, bool>,
    pub pace: crate::forecast::Pace,
    pub(crate) carry: Option<crate::work::Carry>,
    /// What happened while the person was away, until they have seen it.
    pub away: Option<crate::work::Away>,
    /// Oldest first. Only the first is on show.
    pub notices: Vec<Notice>,
}

/// Title of a session, if it has one. Claude: last `custom-title` (from `/rename`) in the
/// transcript, else the last `ai-title`. Codex: last `thread_name` for the id in
/// `~/.codex/session_index.jsonl`.
fn session_name(provider: &str, session_id: &str, transcript: Option<&str>) -> Option<String> {
    let pick = |v: &Value, k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
    };
    if provider == "codex" {
        let path = dirs::home_dir()?.join(".codex").join("session_index.jsonl");
        let text = std::fs::read_to_string(path).ok()?;
        return text
            .lines()
            .rev()
            .filter(|l| l.contains(session_id))
            .find_map(|l| {
                let v: Value = serde_json::from_str(l).ok()?;
                if v.get("id")?.as_str()? != session_id {
                    return None;
                }
                pick(&v, "thread_name")
            });
    }
    let text = std::fs::read_to_string(transcript?).ok()?;
    let (mut custom, mut ai) = (None, None);
    for l in text.lines() {
        if l.contains("\"type\":\"custom-title\"") {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                custom = pick(&v, "customTitle").or(custom);
            }
        } else if l.contains("\"type\":\"ai-title\"") {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                ai = pick(&v, "aiTitle").or(ai);
            }
        }
    }
    custom.or(ai)
}

/// The first words of a request, as a name. Empty for commands and other text no person wrote.
fn first_words(text: &str) -> String {
    if text.trim_start().starts_with(['/', '<', '!']) {
        return String::new();
    }
    let line = headline(text);
    if line.chars().count() <= 48 {
        return line;
    }
    let cut: String = line.chars().take(48).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words))
}

impl Session {
    /// Re-reads the title: often until there is one, then now and then, as it can be renamed.
    fn refresh_name(&mut self, now: u64) {
        if now.saturating_sub(self.name_checked_ms) > if self.titled { 20_000 } else { 3_000 } {
            self.name_checked_ms = now;
            if let Some(name) = session_name(&self.provider, &self.session_id, self.transcript_path.as_deref()) {
                self.name = name;
                self.titled = true;
            }
        }
    }
}

fn folder_of(cwd: &Option<String>) -> String {
    cwd.as_deref()
        .map(|c| c.trim_end_matches(['/', '\\']))
        .and_then(|c| c.rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .unwrap_or("session")
        .to_string()
}

impl Inner {
    /// Update session state from a hook event. Returns an alert to show, if any.
    pub fn on_event(&mut self, m: &HookMsg) -> Option<Alert> {
        let key = format!("{}:{}", m.provider, m.session_id);
        // Clear requests on session progress, not unrelated subagent activity or
        // a permission notification that means the terminal is still waiting.
        if matches!(
            m.event.as_str(),
            "SessionStart"
                | "SessionEnd"
                | "UserPromptSubmit"
                | "PreToolUse"
                | "PostToolUse"
                | "PreModelRequest"
                | "Stop"
                | "StopFailure"
                | "Interrupt"
        ) || (m.event == "Notification" && m.notification_type.as_deref() == Some("idle_prompt"))
        {
            self.missed.retain(|x| x.session_key != key);
            self.pending.retain(|_, p| p.session_key != key);
        }
        if m.event == "SessionEnd" {
            self.leave_tasks(&key);
            self.sessions.remove(&key);
            return None;
        }
        let now = now_ms();
        let s = self.sessions.entry(key.clone()).or_insert_with(|| Session {
            key: key.clone(),
            provider: m.provider.clone(),
            session_id: m.session_id.clone(),
            cwd: None,
            folder: String::new(),
            name: String::new(),
            name_checked_ms: 0,
            titled: false,
            job: None,
            state: "idle".into(),
            attention: false,
            activity: String::new(),
            last_event: String::new(),
            last_event_ms: now,
            subagents: 0,
            helpers: HashMap::new(),
            account: String::new(),
            context_tokens: None,
            pids: vec![],
            window: 0,
            action_target: None,
            compact_queued: false,
            action_error: None,
            transcript_path: None,
            turn: Default::default(),
            done: None,
            stuck: String::new(),
            silent: false,
            queue: vec![],
            sending: None,
            held: false,
        });
        if m.cwd.is_some() {
            s.cwd = m.cwd.clone();
        }
        s.folder = folder_of(&s.cwd);
        if !m.account.is_empty() {
            s.account = crate::accounts::known(&m.account);
        }
        if m.window != 0 {
            s.window = m.window;
        }
        if !m.pids.is_empty() {
            s.pids = m.pids.clone();
            // A session can go on in a new process.
            if s.action_target.as_ref().is_none_or(|target| !m.pids.contains(&target.pid)) {
                if let Some(target) = crate::session_actions::find_target(&s.provider, &m.pids) {
                    s.action_target = Some(target);
                    s.job = (s.provider == "claude").then(|| crate::session_actions::background_job(&s.session_id)).flatten();
                }
            }
        }
        if m.transcript_path.is_some() {
            s.transcript_path = m.transcript_path.clone();
        }
        s.last_event = m.event.clone();
        s.last_event_ms = now;
        // Whatever a sub-agent does shows that it runs, also when Nubi missed its start.
        if let Some(id) = m.agent_id.as_ref().filter(|_| matches!(m.event.as_str(), "SubagentStart" | "PreToolUse" | "PostToolUse" | "PermissionRequest")) {
            s.helpers.insert(id.clone(), now);
            s.subagents = s.helpers.len() as i32;
        }
        if m.event == "UserPromptSubmit" && s.name.is_empty() {
            s.name = first_words(m.message.as_deref().unwrap_or(""));
        }
        s.refresh_name(now);
        let label = if s.name.is_empty() {
            s.folder.clone()
        } else {
            s.name.clone()
        };
        let mk = |kind: &str, title: &str, body: String| Alert {
            ts: now,
            provider: m.provider.clone(),
            kind: kind.into(),
            title: title.into(),
            body,
            session_key: Some(key.clone()),
            queued: false,
        };
        let stuck = crate::work::follow(s, m, now);
        match m.event.as_str() {
            "UserPromptSubmit" => s.activity = "Thinking".into(),
            "PreToolUse" if !crate::protocol::is_question(&m.provider, &m.event, m.tool_name.as_deref()) => {
                s.activity = activity(m.tool_name.as_deref(), m.tool_input.as_ref());
            }
            "PermissionRequest" => {
                s.activity = asks(m.tool_name.as_deref(), m.tool_input.as_ref());
            }
            "Interrupt" => s.activity = "Stopped by you".into(),
            "Stop" => {
                let message = m
                    .message
                    .clone()
                    .or_else(|| last_message(&m.provider, s.transcript_path.as_deref()?))
                    .unwrap_or_default();
                s.activity = headline(&message);
                if let Some(done) = &mut s.done {
                    done.message = crate::protocol::shorten(&message);
                }
            }
            "StopFailure" => s.activity = crate::work::failure(m.message.as_deref()),
            _ => {}
        }
        match m.event.as_str() {
            "SessionStart" => {
                s.state = "idle".into();
                s.attention = false;
                None
            }
            "PreToolUse"
                if crate::protocol::is_question(&m.provider, &m.event, m.tool_name.as_deref()) =>
            {
                s.state = "waiting".into();
                s.attention = true;
                let q = m
                    .tool_input
                    .as_ref()
                    .and_then(|t| t["questions"][0]["question"].as_str())
                    .unwrap_or("Claude has a question")
                    .to_string();
                s.activity = headline(&q);
                Some(mk("question", "Question for you", format!("{label} · {q}")))
            }
            "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PreModelRequest" => {
                s.state = "working".into();
                s.attention = false;
                stuck.map(|_| crate::work::stuck_alert(s, now))
            }
            "StopFailure" => {
                s.state = "idle".into();
                s.attention = true;
                Some(mk("stopped", "Stopped early", s.activity.clone()))
            }
            "SubagentStart" => {
                if m.agent_id.is_none() {
                    s.subagents += 1;
                }
                s.state = "working".into();
                None
            }
            "SubagentStop" => {
                match &m.agent_id {
                    // One that never started here is Claude's own, not a helper.
                    Some(id) => {
                        if s.helpers.remove(id).is_some() {
                            s.subagents = s.helpers.len() as i32;
                        }
                    }
                    None => s.subagents = (s.subagents - 1).max(0),
                }
                None
            }
            "PermissionRequest" => {
                s.state = "waiting".into();
                s.attention = true;
                let tool = m.tool_name.clone().unwrap_or_else(|| "tool".into());
                let note = if m.tool_input_oversize {
                    " (too large: answer in terminal)"
                } else {
                    ""
                };
                Some(mk(
                    "permission",
                    "Permission needed",
                    format!("{label} · {tool}{note}"),
                ))
            }
            "Interrupt" => {
                s.state = "idle".into();
                s.attention = false;
                None
            }
            "Notification" => {
                let nt = m.notification_type.clone().unwrap_or_default();
                let msg = m.message.clone().unwrap_or_default();
                if nt == "idle_prompt" || msg.contains("waiting for your input") {
                    s.state = "idle".into();
                    s.attention = true;
                    Some(mk("idle", "Waiting for you", label.clone()))
                } else if nt == "permission_prompt" {
                    s.state = "waiting".into();
                    s.attention = true;
                    None
                } else {
                    None
                }
            }
            "Stop" => {
                s.state = "done".into();
                s.attention = true;
                if let Some(p) = &s.transcript_path {
                    s.context_tokens = context_tokens(&m.provider, p).or(s.context_tokens);
                }
                Some(mk("done", "Task complete", label.clone()))
            }
            _ => None,
        }
    }

    pub fn push_alert(&mut self, a: Alert) {
        self.alerts.push_front(a);
        self.alerts.truncate(MAX_ALERTS);
    }

    pub fn add_pending(&mut self, m: &HookMsg, tx: oneshot::Sender<Reply>, ttl_ms: u64) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let key = format!("{}:{}", m.provider, m.session_id);
        let folder = self
            .sessions
            .get(&key)
            .map(|s| s.folder.clone())
            .unwrap_or_default();
        let name = self
            .sessions
            .get(&key)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let now = now_ms();
        self.pending.insert(
            id,
            Pending {
                id,
                kind: if m.event == "PermissionRequest" {
                    "permission".into()
                } else {
                    "question".into()
                },
                provider: m.provider.clone(),
                session_key: key,
                folder,
                name,
                tool_name: m.tool_name.clone(),
                tool_input: m.tool_input.clone(),
                created_ms: now,
                expires_ms: now + ttl_ms,
                always: m.always.clone(),
                held: false,
                tx: Some(tx),
            },
        );
        id
    }

    /// Send a decision. Err when the request already expired or was answered.
    pub fn answer(&mut self, id: u64, reply: Reply) -> Result<(), String> {
        let p = self
            .pending
            .remove(&id)
            .ok_or("request expired or already answered")?;
        if now_ms() > p.expires_ms {
            return Err("request expired".into());
        }
        if let Some(s) = self.sessions.get_mut(&p.session_key) {
            s.state = if reply.decision == "deny" {
                "idle".into()
            } else {
                "working".into()
            };
            s.attention = false;
            s.answered(
                match (reply.decision.as_str(), p.kind.as_str()) {
                    ("deny", _) => "You said no",
                    (_, "question") => "You answered",
                    _ => "You allowed it",
                },
                now_ms(),
            );
            // It no longer asks.
            s.activity = match (reply.decision.as_str(), p.kind.as_str()) {
                ("deny", _) => String::new(),
                (_, "question") => "Thinking".into(),
                _ => activity(p.tool_name.as_deref(), p.tool_input.as_ref()),
            };
        }
        p.tx.ok_or("no waiter")?
            .send(reply)
            .map_err(|_| "hook already gone".to_string())
    }

    /// Takes in the open sessions Claude lists itself: started before Nubi, in an editor, or silent so far.
    /// Once a session tells about itself, its events count and not this list.
    pub fn meet(&mut self, open: &[crate::accounts::Open]) {
        for one in open {
            let key = format!("claude:{}", one.session_id);
            let state = if one.working { "working" } else { "idle" };
            if let Some(session) = self.sessions.get_mut(&key) {
                if session.last_event == FOUND && session.state != state {
                    session.state = state.into();
                    session.last_event_ms = now_ms();
                }
                continue;
            }
            // The list can be behind: this process goes on with another session by now.
            if self.sessions.values().any(|session| session.action_target.as_ref().is_some_and(|target| target.pid == one.pid)) {
                continue;
            }
            let Some(target) = crate::session_actions::find_target("claude", &[one.pid]).filter(|target| target.born == one.born) else { continue };
            self.on_event(&HookMsg {
                provider: "claude".into(),
                event: FOUND.into(),
                session_id: one.session_id.clone(),
                cwd: Some(one.cwd.clone()),
                transcript_path: one.transcript.clone(),
                ..Default::default()
            });
            if let Some(session) = self.sessions.get_mut(&key) {
                session.pids = crate::winutil::ancestors_of(one.pid);
                session.action_target = Some(target);
                session.account = one.account.clone();
                session.state = state.into();
            }
        }
    }

    /// Usage keys in the order they are shown: Claude, its other accounts, Codex.
    pub fn usage_keys(&self) -> Vec<String> {
        let mut keys = vec!["claude".to_string()];
        keys.extend(self.usage.keys().filter(|key| key.starts_with("claude:")).cloned());
        keys.push("codex".into());
        keys.retain(|key| self.settings.wants(crate::accounts::parts(key).0));
        keys
    }

    pub fn sweep(&mut self) {
        let now = now_ms();
        self.sessions
            .retain(|_, s| now.saturating_sub(s.last_event_ms) < DROP_MS || s.action_target.as_ref().is_some_and(|target| target.alive()));
        // A closed terminal says nothing. A background session goes on without its process.
        let asking: Vec<_> = self.pending.values().map(|p| p.session_key.clone()).collect();
        self.sessions
            .retain(|key, s| s.job.is_some() || asking.contains(key) || s.action_target.as_ref().is_none_or(|target| target.alive()));
        for s in self.sessions.values_mut() {
            // Stopped with Esc, a sub-agent does not say that it ended.
            let before = s.helpers.len();
            s.helpers.retain(|_, heard| now.saturating_sub(*heard) < HELPER_MS);
            if s.helpers.len() != before {
                s.subagents = s.helpers.len() as i32;
            }
            // A title can come after the last event of a short session.
            if !s.titled && now.saturating_sub(s.last_event_ms) < 5 * 60_000 {
                s.refresh_name(now);
            }
            if now.saturating_sub(s.last_event_ms) > STALE_MS && s.state != "waiting" {
                s.state = "stale".into();
            }
        }
        // The pipe countdown owns expiry and moves requests to the terminal list.
        // Removing them here races that handoff and loses the Waiting entry.
    }

    pub fn snapshot(&self, dnd: bool) -> Value {
        let mut pending: Vec<&Pending> = self.pending.values().collect();
        pending.sort_by_key(|p| p.created_ms);
        let wants = |p: &str| self.settings.wants(p);
        json!({
            "settings": self.settings,
            "dnd": dnd,
            "dnd_manual": self.dnd_manual,
            "pipe_error": self.pipe_error,
            "hooks": self.hooks,
            "sessions": self.sessions.values().filter(|s| wants(&s.provider)).collect::<Vec<_>>(),
            "pending": pending.iter().filter(|p| wants(&p.provider)).map(|p| json!({
                "id": p.id,
                "kind": p.kind,
                "questions": if p.kind == "question" { p.tool_input.as_ref().map(|t| t["questions"].clone()) } else { None },
                "provider": p.provider,
                "session_key": p.session_key,
                "folder": p.folder,
                "name": p.name,
                "tool_name": p.tool_name,
                "tool_input": p.tool_input.as_ref().map(|v| serde_json::to_string_pretty(v).unwrap_or_default()),
                "expires_ms": p.expires_ms,
                "held": p.held,
                "created_ms": p.created_ms,
            })).collect::<Vec<_>>(),
            "missed": self.missed.iter().filter(|x| wants(&x.provider)).collect::<Vec<_>>(),
            "alerts": self.alerts,
            "usage": self.usage.values().filter(|u| wants(&u.provider)).collect::<Vec<_>>(),
        })
    }
}

/// First line with words in it, without Markdown marks, short enough for one row.
pub(crate) fn headline(text: &str) -> String {
    let line = text
        .lines()
        .map(|line| line.trim_start_matches(['#', '-', '*', '>', ' ']).replace("**", "").replace('`', ""))
        .find(|line| line.chars().any(char::is_alphanumeric))
        .unwrap_or_default();
    let line = line.trim();
    if line.chars().count() <= 160 {
        return line.into();
    }
    line.chars().take(159).collect::<String>().trim_end().to_string() + "…"
}

/// A tool call in plain words: "Running cargo test", "Editing state.rs".
fn activity(tool: Option<&str>, input: Option<&Value>) -> String {
    let field = |keys: &[&str]| {
        keys.iter().find_map(|key| input?.get(*key)?.as_str()).map(str::trim).filter(|text| !text.is_empty())
    };
    let file = || field(&["file_path", "notebook_path", "path"]).and_then(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()));
    let tool = tool.unwrap_or("a tool");
    let (verb, subject) = match tool {
        "Bash" | "PowerShell" | "shell" | "exec_command" => {
            // The agent's own description reads better than a long command.
            if let Some(description) = field(&["description"]) {
                return headline(description);
            }
            ("Running", field(&["command", "cmd"]))
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ("Editing", file()),
        "apply_patch" => ("Editing files", None),
        "Read" => ("Reading", file()),
        "Grep" | "Glob" => ("Searching for", field(&["pattern"])),
        "WebSearch" => ("Searching the web for", field(&["query"])),
        "WebFetch" => ("Reading", field(&["url"])),
        "Task" | "Agent" => ("Delegating:", field(&["description"])),
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => ("Planning", None),
        _ => {
            // MCP tools are named mcp__server__tool.
            let name = tool.rsplit("__").next().unwrap_or(tool).replace(['_', '-'], " ");
            return format!("Using {name}");
        }
    };
    subject.map_or_else(|| verb.to_string(), |subject| headline(&format!("{verb} {subject}")))
}

/// What a permission request wants. Shows the command itself, never the agent's description of it:
/// this is what the user is about to allow.
fn asks(tool: Option<&str>, input: Option<&Value>) -> String {
    let command = input.and_then(|input| input.get("command").or_else(|| input.get("cmd"))?.as_str());
    if let Some(command) = command.filter(|command| !command.trim().is_empty()) {
        return format!("Asks to run {}", headline(command));
    }
    let doing = activity(tool, input);
    match doing.split_once(' ') {
        Some(("Editing", rest)) => format!("Asks to edit {rest}"),
        Some(("Reading", rest)) => format!("Asks to read {rest}"),
        Some(("Using", rest)) => format!("Asks to use {rest}"),
        Some(("Searching", rest)) => format!("Asks to search {rest}"),
        _ => format!("Asks to use {}", tool.unwrap_or("a tool")),
    }
}

/// The last thing the agent wrote, from the transcript tail. Best effort.
fn last_message(provider: &str, path: &str) -> Option<String> {
    const TAIL: u64 = 256 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    let tail = String::from_utf8_lossy(&bytes);
    tail.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        let message = if provider == "codex" { &value["payload"] } else { &value["message"] };
        if message["role"] != "assistant" {
            return None;
        }
        message["content"]
            .as_array()?
            .iter()
            .rev()
            .filter_map(|part| part["text"].as_str())
            .find(|text| !text.trim().is_empty())
            .map(String::from)
    })
}

/// Current context size from the transcript tail. Claude: last assistant usage.
/// Codex: last token_count event. Best effort.
pub fn context_tokens(provider: &str, path: &str) -> Option<u64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(256 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.take(256 * 1024).read_to_string(&mut buf).ok()?;
    for line in buf.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if provider == "codex" {
            let p = &v["payload"];
            if p["type"] == "token_count" {
                if let Some(n) = p["info"]["last_token_usage"]["input_tokens"].as_u64() {
                    return Some(n);
                }
            }
        } else if let Some(u) = v["message"].get("usage") {
            let n = [
                "input_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
            ]
            .iter()
            .filter_map(|k| u[*k].as_u64())
            .sum::<u64>();
            if n > 0 {
                return Some(n);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(event: &str) -> HookMsg {
        HookMsg {
            provider: "claude".into(),
            event: event.into(),
            session_id: "s1".into(),
            cwd: Some("C:\\work\\proj".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_session_says_what_its_agent_is_doing() {
        let mut st = Inner::default();
        let mut call = |tool: &str, input: Value| {
            let mut m = msg("PreToolUse");
            m.tool_name = Some(tool.into());
            m.tool_input = Some(input);
            st.on_event(&m);
            st.sessions["claude:s1"].activity.clone()
        };
        assert_eq!(call("Edit", json!({"file_path": "C:\\work\\src\\state.rs"})), "Editing state.rs");
        assert_eq!(call("Bash", json!({"command": "cargo test\nsecond line"})), "Running cargo test");
        assert_eq!(call("Bash", json!({"command": "x", "description": "Run the tests"})), "Run the tests");
        assert_eq!(call("mcp__github__create_issue", json!({})), "Using create issue");
        assert_eq!(call("Read", Value::Null), "Reading");
        let mut ask = msg("PermissionRequest");
        ask.tool_name = Some("Bash".into());
        ask.tool_input = Some(json!({"command": "rm -rf dist", "description": "Tidy up"}));
        st.on_event(&ask);
        assert_eq!(st.sessions["claude:s1"].activity, "Asks to run rm -rf dist");
        ask.tool_name = Some("Write".into());
        ask.tool_input = Some(json!({"file_path": "/a/b.txt"}));
        st.on_event(&ask);
        assert_eq!(st.sessions["claude:s1"].activity, "Asks to edit b.txt");
        let mut stop = msg("Stop");
        stop.message = Some("## Done\n\nAll **59** tests pass.".into());
        st.on_event(&stop);
        assert_eq!(st.sessions["claude:s1"].activity, "Done");
        stop.message = Some("é".repeat(400));
        st.on_event(&stop);
        assert_eq!(st.sessions["claude:s1"].activity.chars().count(), 160);
    }

    #[test]
    fn the_last_message_is_read_from_either_transcript() {
        let path = std::env::temp_dir().join(format!("nubi-last-message-{}", std::process::id()));
        std::fs::write(&path, concat!(
            r#"{"message":{"role":"assistant","content":[{"type":"text","text":"Fixed the crash."}]}}"#, "\n",
            r#"{"message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash"}]}}"#, "\n",
            r#"{"message":{"role":"user","content":"thanks"}}"#, "\n",
        )).unwrap();
        let claude = last_message("claude", path.to_str().unwrap());
        std::fs::write(&path, r#"{"payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Built it."}]}}"#).unwrap();
        let codex = last_message("codex", path.to_str().unwrap());
        std::fs::remove_file(&path).unwrap();
        assert_eq!((claude.as_deref(), codex.as_deref()), (Some("Fixed the crash."), Some("Built it.")));
    }

    #[test]
    fn lifecycle() {
        let mut st = Inner::default();
        assert!(st.on_event(&msg("SessionStart")).is_none());
        assert_eq!(st.sessions["claude:s1"].folder, "proj");
        st.on_event(&msg("PreToolUse"));
        assert_eq!(st.sessions["claude:s1"].state, "working");
        let a = st.on_event(&msg("Stop")).unwrap();
        assert_eq!(a.kind, "done");
        st.on_event(&msg("SessionEnd"));
        assert!(st.sessions.is_empty());
    }

    #[test]
    fn answer_routes_once() {
        let mut st = Inner::default();
        let m = msg("PermissionRequest");
        st.on_event(&m);
        let (tx, mut rx) = oneshot::channel();
        let id = st.add_pending(&m, tx, 60_000);
        st.answer(
            id,
            Reply {
                decision: "allow".into(),
                message: None,
                answers: None,
            },
        )
        .unwrap();
        assert_eq!(rx.try_recv().unwrap().decision, "allow");
        assert!(st
            .answer(
                id,
                Reply {
                    decision: "deny".into(),
                    message: None,
                    answers: None
                }
            )
            .is_err());
    }

    #[test]
    fn native_question_remains_waiting_until_terminal_answer() {
        let mut st = Inner::default();
        let mut m = msg("PreToolUse");
        m.tool_name = Some("AskUserQuestion".into());
        m.tool_input = Some(json!({"questions":[{"question":"Which option?"}]}));
        assert_eq!(st.on_event(&m).unwrap().kind, "question");
        assert_eq!(st.sessions["claude:s1"].state, "waiting");
        assert!(st.pending.is_empty());
        m.event = "PostToolUse".into();
        st.on_event(&m);
        assert_eq!(st.sessions["claude:s1"].state, "working");
        assert!(!st.sessions["claude:s1"].attention);
    }

    #[test]
    fn terminal_answers_clear_waiting_for_both_providers() {
        for provider in ["claude", "codex"] {
            for event in [
                "PostToolUse",
                "PreToolUse",
                "PreModelRequest",
                "UserPromptSubmit",
                "Stop",
                "Interrupt",
                "SessionEnd",
            ] {
                let mut st = Inner::default();
                let mut m = msg("PermissionRequest");
                m.provider = provider.into();
                st.on_event(&m);
                let (tx, mut rx) = oneshot::channel();
                let id = st.add_pending(&m, tx, 60_000);
                let key = format!("{provider}:s1");
                st.missed.push(Missed {
                    id: id + 1,
                    kind: "permission".into(),
                    provider: provider.into(),
                    session_key: key.clone(),
                    folder: "proj".into(),
                    name: String::new(),
                    created_ms: now_ms(),
                });
                let mut other = m.clone();
                other.session_id = "other".into();
                let (other_tx, _other_rx) = oneshot::channel();
                let other_id = st.add_pending(&other, other_tx, 60_000);
                m.event = event.into();
                st.on_event(&m);
                assert!(!st.pending.contains_key(&id), "{provider}: {event}");
                assert!(st.pending.contains_key(&other_id));
                assert!(st.missed.is_empty(), "{provider}: {event}");
                assert!(matches!(
                    rx.try_recv(),
                    Err(oneshot::error::TryRecvError::Closed)
                ));
                if event == "Interrupt" {
                    assert_eq!(st.sessions[&key].state, "idle");
                }
            }
        }
    }

    #[test]
    fn unrelated_activity_keeps_terminal_requests_visible() {
        let mut st = Inner::default();
        let mut m = msg("PermissionRequest");
        st.on_event(&m);
        let (tx, _rx) = oneshot::channel();
        let id = st.add_pending(&m, tx, 60_000);
        st.missed.push(Missed {
            id: id + 1,
            kind: "permission".into(),
            provider: "claude".into(),
            session_key: "claude:s1".into(),
            folder: "proj".into(),
            name: String::new(),
            created_ms: now_ms(),
        });
        for event in ["SubagentStart", "SubagentStop", "Notification"] {
            m.event = event.into();
            m.notification_type = Some("permission_prompt".into());
            st.on_event(&m);
            assert!(st.pending.contains_key(&id));
            assert_eq!(st.missed.len(), 1);
        }
        m.notification_type = Some("idle_prompt".into());
        st.on_event(&m);
        assert!(st.pending.is_empty());
        assert!(st.missed.is_empty());
    }

    #[test]
    fn sweep_leaves_expiry_to_pipe_handoff() {
        let mut st = Inner::default();
        let (tx, _rx) = oneshot::channel();
        let id = st.add_pending(&msg("PermissionRequest"), tx, 0);
        st.sweep();
        assert!(st.pending.contains_key(&id));
    }

    #[test]
    fn expired_answer_rejected() {
        let mut st = Inner::default();
        let m = msg("PermissionRequest");
        let (tx, _rx) = oneshot::channel();
        let id = st.add_pending(&m, tx, 0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(st
            .answer(
                id,
                Reply {
                    decision: "allow".into(),
                    message: None,
                    answers: None
                }
            )
            .is_err());
    }

    #[test]
    fn a_session_without_a_title_is_named_by_its_first_request() {
        assert_eq!(first_words("Fix the login page"), "Fix the login page");
        assert_eq!(first_words("Please make the header of every page a lot smaller than it is"), "Please make the header of every page a lot…");
        assert_eq!(first_words("/clear"), "");
        let mut st = Inner::default();
        let mut ask = msg("UserPromptSubmit");
        ask.message = Some("Fix the login page".into());
        st.on_event(&ask);
        ask.message = Some("yes".into());
        st.on_event(&ask);
        assert_eq!(st.sessions["claude:s1"].name, "Fix the login page");
    }

    #[test]
    fn helpers_are_counted_one_by_one() {
        let mut st = Inner::default();
        let of = |event: &str, id: &str| HookMsg { agent_id: Some(id.into()), ..msg(event) };
        let count = |st: &Inner| st.sessions["claude:s1"].subagents;
        st.on_event(&msg("UserPromptSubmit"));
        st.on_event(&of("SubagentStart", "a"));
        st.on_event(&of("SubagentStart", "b"));
        st.on_event(&of("PreToolUse", "b"));
        assert_eq!(count(&st), 2);
        // Nubi was started after this one.
        st.on_event(&of("PostToolUse", "c"));
        assert_eq!(count(&st), 3);
        st.on_event(&of("SubagentStop", "unknown"));
        st.on_event(&of("SubagentStop", "a"));
        assert_eq!(count(&st), 2);
        *st.sessions.get_mut("claude:s1").unwrap().helpers.get_mut("b").unwrap() = 1;
        st.sweep();
        assert_eq!(count(&st), 1, "one that was stopped without a word");
        // Codex may not say which one.
        for (event, left) in [("SubagentStart", 2), ("SubagentStop", 1)] {
            st.on_event(&msg(event));
            assert_eq!(count(&st), left);
        }
    }

    #[test]
    fn an_open_session_is_met_before_its_first_event() {
        let mut st = Inner::default();
        let open = |id: &str, pid: u32, born: u64, working: bool| crate::accounts::Open {
            account: ".claude-account2".into(), session_id: id.into(), cwd: "C:\\work\\shop".into(), pid, born, working, transcript: None,
        };
        // A file that stayed behind: this process is not Claude.
        st.meet(&[open("s1", std::process::id(), 1, true)]);
        assert!(st.sessions.is_empty());
        let found = HookMsg { event: FOUND.into(), ..msg("SessionStart") };
        st.on_event(&found);
        assert_eq!(st.sessions["claude:s1"].state, "idle");
        st.meet(&[open("s1", 4, 1, true)]);
        assert_eq!(st.sessions["claude:s1"].state, "working");
        // From its first event on, only its events count.
        st.on_event(&msg("Stop"));
        st.meet(&[open("s1", 4, 1, true)]);
        assert_eq!(st.sessions["claude:s1"].state, "done");
    }

    #[test]
    fn a_closed_terminal_leaves_the_list() {
        let mut st = Inner::default();
        st.on_event(&msg("UserPromptSubmit"));
        st.sweep();
        assert_eq!(st.sessions.len(), 1, "an unknown process is not a closed one");
        let gone = crate::session_actions::Target { pid: 4, born: 1, provider: "claude".into() };
        let session = st.sessions.get_mut("claude:s1").unwrap();
        (session.action_target, session.job) = (Some(gone), Some("392b9bed".into()));
        st.sweep();
        assert_eq!(st.sessions.len(), 1, "a background session goes on");
        st.sessions.get_mut("claude:s1").unwrap().job = None;
        st.sweep();
        assert!(st.sessions.is_empty());
    }
}
