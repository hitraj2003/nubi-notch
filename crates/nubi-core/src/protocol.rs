//! Wire format between the `--hook` client and the GUI, plus hook stdout output.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Largest hook stdin we accept. Larger input: the hook exits silently and the
/// provider shows its own prompt.
pub const MAX_STDIN: usize = 1024 * 1024;
/// Largest frame on the pipe.
pub const MAX_FRAME: usize = 512 * 1024;
/// Tool input above this size is not shown and cannot be approved from the overlay.
pub const MAX_TOOL_INPUT: usize = 32 * 1024;
/// Hook timeout written into Claude/Codex config for PermissionRequest.
pub const HOOK_TIMEOUT_SECS: u64 = 120;
/// Client gives up before the provider kills the hook.
pub const PERMISSION_DEADLINE_SECS: u64 = 100;
/// Hook timeout for PreToolUse (covers AskUserQuestion, which waits for an answer).
pub const QUESTION_HOOK_TIMEOUT_SECS: u64 = 300;
/// How long a question waits for an answer in the overlay before the terminal asks instead.
pub const QUESTION_DEADLINE_SECS: u64 = 240;

pub fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let user = if user.is_empty() {
        "default".to_string()
    } else {
        user
    };
    let suffix = crate::isolation::suffix();
    format!(r"\\.\pipe\nubi-{user}{suffix}")
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct HookMsg {
    pub v: u32,
    pub provider: String,
    pub event: String,
    pub session_id: String,
    pub cwd: Option<String>,
    pub transcript_path: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input: Option<Value>,
    /// Tool input existed but was too large to forward.
    pub tool_input_oversize: bool,
    pub message: Option<String>,
    pub notification_type: Option<String>,
    pub pids: Vec<u32>,
    /// Visible top-level window that owns the hook's console, or 0 when unknown.
    /// One terminal process can host several windows, so the PID alone is ambiguous.
    #[serde(default)]
    pub window: u64,
    pub wants_reply: bool,
    pub deadline_secs: u64,
    /// Allow rules Claude Code suggests saving, so it stops asking. Empty when there are none.
    #[serde(default)]
    pub always: Vec<Value>,
    /// A finished tool call: did it fail? None when the provider does not say.
    #[serde(default)]
    pub failed: Option<bool>,
    /// A finished test run: did the tests pass?
    #[serde(default)]
    pub tests: Option<bool>,
    /// How many tests failed, when the output says so.
    #[serde(default)]
    pub tests_failed: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Reply {
    /// "allow" | "always" | "deny" | "answer"
    pub decision: String,
    pub message: Option<String>,
    /// For "answer": question text -> chosen label(s), multi-select joined with ", ".
    #[serde(default)]
    pub answers: Option<serde_json::Map<String, Value>>,
}

// ---------- DeskTime browser connector ----------
// The Nubi browser extension sends these through Chrome native messaging (`nubi.exe
// chrome-extension://<id>/`), which forwards them to the GUI as `{"browser": ...}` pipe frames.

/// Largest native message accepted from the browser.
// Leave room for the pipe envelope inside MAX_FRAME; caption tracks can exceed 64 KiB.
pub const MAX_BROWSER_MSG: usize = 480 * 1024;
const MAX_COOKIES: usize = 64;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; None for a browser-session cookie.
    pub expires: Option<f64>,
    /// Chrome's sameSite: "no_restriction" | "lax" | "strict" | "unspecified". Older extension
    /// builds leave it out.
    #[serde(default)]
    pub same_site: Option<String>,
}
// Cookie values are secrets: Debug never prints them.
impl std::fmt::Debug for BrowserCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "BrowserCookie({} @ {}{})",
            self.name, self.domain, self.path
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BrowserMsg {
    /// The DeskTime cookies of the browser. `sync` marks a background re-send after a cookie change.
    DesktimeSession {
        cookies: Vec<BrowserCookie>,
        #[serde(default)]
        sync: bool,
    },
    DesktimeRevoke,
    YoutubePlayback { playback: BrowserPlayback },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptionSource {
    Manual,
    Asr,
    None,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CaptionCue {
    pub start: f32,
    pub dur: f32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BrowserPlayback {
    /// Random per-page token, so tabs and browser profiles cannot share a clock by accident.
    pub session: String,
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub position: f32,
    pub playing: bool,
    pub rate: f32,
    /// Browser Date.now(), used to reject delayed messages rather than freshen an old clock.
    pub sampled_at: u64,
    pub source: CaptionSource,
    /// Absent on clock-only updates; an empty array explicitly clears the caption track.
    pub cues: Option<Vec<CaptionCue>>,
}

/// Pipe frame for a browser message; a HookMsg never has a `browser` key.
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct BrowserFrame {
    pub browser: BrowserMsg,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct BrowserReply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Access was removed in Nubi; the extension stops re-sending until allowed again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revoked: bool,
}
impl BrowserReply {
    pub fn result(r: Result<(), String>) -> Self {
        match r {
            Ok(()) => Self {
                ok: true,
                ..Default::default()
            },
            Err(e) => Self {
                error: Some(e),
                ..Default::default()
            },
        }
    }
}

/// desktime.com or a subdomain, with or without the leading dot cookies use for subdomains.
pub fn desktime_domain(domain: &str) -> bool {
    let d = domain
        .strip_prefix('.')
        .unwrap_or(domain)
        .to_ascii_lowercase();
    d.len() <= 253
        && d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !d.starts_with('.')
        && !d.contains("..")
        && (d == "desktime.com" || d.ends_with(".desktime.com"))
}

fn cookie_ok(c: &BrowserCookie) -> Result<(), &'static str> {
    // RFC 6265 token: visible ASCII without separators.
    let token = |b: u8| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b);
    if c.name.is_empty() || c.name.len() > 256 || !c.name.bytes().all(token) {
        return Err("Invalid cookie name");
    }
    // Visible ASCII without `;`, so a value can never add cookie attributes.
    if c.value.len() > 4096
        || !c
            .value
            .bytes()
            .all(|b| (b.is_ascii_graphic() && b != b';') || b == b' ')
    {
        return Err("Invalid cookie value");
    }
    if !desktime_domain(&c.domain) {
        return Err("Cookie is not for desktime.com");
    }
    if !c.path.starts_with('/')
        || c.path.len() > 1024
        || !c.path.bytes().all(|b| b.is_ascii_graphic() && b != b';')
    {
        return Err("Invalid cookie path");
    }
    if c.expires
        .is_some_and(|e| !e.is_finite() || !(0.0..1e11).contains(&e))
    {
        return Err("Invalid cookie expiry");
    }
    if c.same_site
        .as_deref()
        .is_some_and(|s| !["no_restriction", "lax", "strict", "unspecified"].contains(&s))
    {
        return Err("Invalid cookie SameSite");
    }
    Ok(())
}

pub fn validate_browser_msg(m: &BrowserMsg) -> Result<(), String> {
    if let BrowserMsg::YoutubePlayback { playback: p } = m {
        let seconds = |v: f32| v.is_finite() && (0. ..=604_800.).contains(&v);
        if p.session.is_empty() || p.session.len() > 80
            || p.video_id.len() != 11 || !p.video_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || p.title.trim().is_empty() || p.title.len() > 2048 || p.channel.len() > 2048
            || !seconds(p.position) || !p.rate.is_finite() || !(0. ..=16.).contains(&p.rate)
        {
            return Err("Invalid browser playback".into());
        }
        if let Some(cues) = &p.cues {
            let text_bytes: usize = cues.iter().map(|cue| cue.text.len()).sum();
            if cues.len() > 4096 || text_bytes > 400 * 1024
                || (p.source == CaptionSource::None && !cues.is_empty())
                || cues.iter().any(|cue| !seconds(cue.start) || !seconds(cue.dur) || cue.text.len() > 4096)
            {
                return Err("Invalid caption track".into());
            }
        }
    }
    if let BrowserMsg::DesktimeSession { cookies, .. } = m {
        if cookies.len() > MAX_COOKIES {
            return Err("Too many cookies".into());
        }
        for c in cookies {
            cookie_ok(c)?;
        }
    }
    Ok(())
}

/// Parse and validate one native message body from the browser.
pub fn parse_browser_msg(body: &[u8]) -> Result<BrowserMsg, String> {
    if body.len() > MAX_BROWSER_MSG {
        return Err("Message is too large".into());
    }
    // serde errors can quote input, which may hold cookie values: report a fixed message.
    let msg: BrowserMsg =
        serde_json::from_slice(body).map_err(|_| "Unexpected message".to_string())?;
    validate_browser_msg(&msg)?;
    Ok(msg)
}

/// True for a Claude Code AskUserQuestion the overlay can answer.
pub fn is_question(provider: &str, event: &str, tool: Option<&str>) -> bool {
    provider == "claude" && event == "PreToolUse" && tool == Some("AskUserQuestion")
}

/// Only native Claude questions bypass the popup when their terminal host is focused.
pub fn question_in_terminal(msg: &HookMsg, host_focused: bool) -> bool {
    host_focused && is_question(&msg.provider, &msg.event, msg.tool_name.as_deref())
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|x| x.to_string())
}

/// The suggested updates Nubi may offer as "Always allow". Only plain allow rules, all for one
/// place: other updates change the permission mode or open directories, which the button does not say.
fn always_rules(provider: &str, raw: &Value) -> Vec<Value> {
    if provider != "claude" || raw["hook_event_name"] != "PermissionRequest" {
        return vec![];
    }
    let rules: Vec<Value> = raw["permission_suggestions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|update| update["type"] == "addRules" && update["behavior"] == "allow")
        .cloned()
        .collect();
    if always_label(&rules).is_some() { rules } else { vec![] }
}

/// The exact rules and where they apply, for the user to read before saving.
/// None = Nubi cannot show them in full, so it must not offer them.
pub fn always_label(updates: &[Value]) -> Option<(String, &'static str)> {
    let destination = updates.first()?["destination"].as_str()?;
    let place = match destination {
        "session" => "until this session ends",
        "localSettings" => "in this project",
        "projectSettings" => "in this project, for everyone who shares it",
        "userSettings" => "in all projects",
        _ => return None,
    };
    let mut lines = Vec::new();
    for update in updates {
        if update["destination"] != destination {
            return None;
        }
        for rule in update["rules"].as_array()? {
            let tool = rule["toolName"].as_str().filter(|tool| !tool.is_empty())?;
            lines.push(match &rule["ruleContent"] {
                Value::Null => format!("{tool} (every use)"),
                Value::String(content) => format!("{tool}({content})"),
                _ => return None,
            });
        }
    }
    let label = lines.join("\n");
    let readable = !label.is_empty() && lines.len() <= 5 && label.chars().count() <= 300
        && !lines.iter().any(|line| line.chars().any(char::is_control));
    readable.then_some((label, place))
}

/// Hook stdout for "Always allow": allow this call and hand the suggested rules back unchanged.
pub fn always_json(updates: &[Value]) -> Option<String> {
    always_label(updates)?;
    Some(
        json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest",
            "decision": { "behavior": "allow", "updatedPermissions": updates } } })
        .to_string(),
    )
}

/// The shell command of a tool call. Codex may send it as a list of words.
/// The start and the end of a long message: the end often asks something.
pub fn shorten(text: &str) -> String {
    let count = text.chars().count();
    if count <= 2000 {
        return text.into();
    }
    let start: String = text.chars().take(1200).collect();
    let end: String = text.chars().skip(count - 780).collect();
    format!("{}…\n\n…{}", start.trim_end(), end.trim_start())
}

pub fn command(input: &Value) -> Option<String> {
    let value = input.get("command").or_else(|| input.get("cmd"))?;
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(words) => Some(words.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    }
}

/// Files named in a patch, one header line each.
pub fn patch_files(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .filter_map(|line| ["*** Update File: ", "*** Add File: ", "*** Delete File: "].iter().find_map(|head| line.trim_start().strip_prefix(head)))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .collect()
}

fn finished_input(input: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["file_path", "notebook_path", "path", "description"] {
        if let Some(text) = input.get(key).and_then(Value::as_str) {
            out.insert(key.into(), json!(text.chars().take(1000).collect::<String>()));
        }
    }
    if let Some(command) = command(input).or_else(|| input.get("input").and_then(Value::as_str).map(Into::into)) {
        let kept = if command.contains("*** Begin Patch") {
            command.lines().filter(|line| line.trim_start().starts_with("*** ")).take(200).collect::<Vec<_>>().join("\n")
        } else {
            command.chars().take(1000).collect()
        };
        out.insert("command".into(), json!(kept));
    }
    Value::Object(out)
}

/// The exit code in a shell result: a field, or the words Codex writes.
fn exit_code(response: &Value) -> Option<i64> {
    match response {
        Value::Object(fields) => ["exit_code", "exitCode"]
            .iter()
            .find_map(|key| fields.get(*key)?.as_i64())
            .or_else(|| fields.values().find_map(exit_code)),
        Value::Array(parts) => parts.iter().rev().find_map(exit_code),
        Value::String(text) => {
            if let Some(found) = text.trim_start().starts_with('{').then(|| serde_json::from_str::<Value>(text).ok()).flatten() {
                return exit_code(&found);
            }
            // Only the head: the command's own output can say anything.
            text.lines().take(4).find_map(|line| {
                let rest = line.trim().strip_prefix("Process exited with code ").or_else(|| line.trim().strip_prefix("Exit code: "))?;
                rest.trim().parse().ok()
            })
        }
        _ => None,
    }
}

const TEST_COMMANDS: &[&str] = &[
    "cargo test", "cargo nextest", "npm test", "npm t ", "npm run test", "pnpm test", "pnpm run test", "yarn test", "yarn run test",
    "bun test", "npx vitest", "vitest", "npx jest", "jest", "npx playwright test", "deno test", "pytest", "python -m pytest",
    "python -m unittest", "py -m pytest", "uv run pytest", "poetry run pytest", "go test", "dotnet test", "mvn test", "gradle test",
    "./gradlew test", "gradlew test", "phpunit", "vendor/bin/phpunit", "rspec", "bundle exec rspec", "ctest", "mix test", "flutter test",
    "swift test", "make test",
];

/// The sum of "3 failed", "2 failures". "failed: 3" is not used by the common runners.
fn counted(output: &str, words: &[&str]) -> Option<u64> {
    let tokens: Vec<&str> = output.split(|c: char| !c.is_alphanumeric()).filter(|token| !token.is_empty()).collect();
    let found: Vec<u64> = tokens.windows(2).filter(|pair| words.iter().any(|word| pair[1].eq_ignore_ascii_case(word))).filter_map(|pair| pair[0].trim_start_matches('n').parse().ok()).collect();
    (!found.is_empty()).then(|| found.iter().fold(0u64, |sum, count| sum.saturating_add(*count)))
}
const FAILED: [&str; 3] = ["failed", "failing", "failures"];

/// Did a test command pass? The counts in its output decide. Without them, the exit code, but only
/// when it is the exit code of the tests and not of what came after a pipe.
fn test_result(command: &str, output: &str, failed: Option<bool>) -> Option<bool> {
    let command = command.replace("2>&1", " ");
    let parts: Vec<&str> = command.split(['\n', ';', '|', '&']).map(str::trim).filter(|part| !part.is_empty()).collect();
    let is_test = |part: &str| TEST_COMMANDS.iter().any(|test| part == test.trim() || part.strip_prefix(test.trim()).is_some_and(|rest| rest.starts_with([' ', ':'])));
    if !parts.iter().any(|part| is_test(part)) {
        return None;
    }
    let count = |words: &[&str]| counted(output, words);
    if count(&FAILED).is_some_and(|count| count > 0) {
        return Some(false);
    }
    let alone = !command.contains('|') && parts.last().is_some_and(|part| is_test(part));
    if failed == Some(true) {
        // Something before the tests may be what failed.
        return (alone && parts[..parts.len() - 1].iter().all(|part| part.starts_with("cd "))).then_some(false);
    }
    if count(&["passed", "passing"]).is_some_and(|count| count > 0) || (alone && failed == Some(false)) {
        return Some(true);
    }
    None
}

/// Build the allowlisted message from raw hook stdin. None = nothing to send.
pub fn build_msg(provider: &str, raw: &Value, pids: Vec<u32>) -> Option<HookMsg> {
    let mut event = s(raw, "hook_event_name")?;
    let session_id = s(raw, "session_id")?;
    let mut tool_input = raw.get("tool_input").cloned();
    let (mut failed, mut tests, mut tests_failed) = (None, None, None);
    if matches!(event.as_str(), "PostToolUse" | "PostToolUseFailure") {
        // Claude reports a failed tool as its own event. An abort is the user's doing, not a failure.
        failed = if event == "PostToolUseFailure" {
            (raw["is_interrupt"] != true).then_some(true)
        } else {
            exit_code(&raw["tool_response"]).map(|code| code != 0).or((provider == "claude").then_some(false))
        };
        let output = if event == "PostToolUseFailure" { &raw["error"] } else { &raw["tool_response"] };
        tests = tool_input
            .as_ref()
            .and_then(command)
            .and_then(|command| test_result(&command, &output.to_string(), failed));
        // Vitest counts files and tests, each on its own line. Adding them up would say too many, so the last count is used.
        tests_failed = tests.filter(|passed| !passed).and_then(|_| {
            let output = output.to_string();
            output.split("\\n").filter_map(|line| counted(line, &FAILED)).filter(|count| *count > 0).last().and_then(|count| u32::try_from(count).ok())
        });
        event = "PostToolUse".into();
        // The call is over: only which file or command it was still matters.
        tool_input = tool_input.as_ref().map(finished_input);
    }
    let mut oversize = false;
    if let Some(ti) = &tool_input {
        if serde_json::to_string(ti)
            .map(|t| t.len())
            .unwrap_or(usize::MAX)
            > MAX_TOOL_INPUT
        {
            tool_input = None;
            oversize = true;
        }
    }
    let tool = s(raw, "tool_name");
    let question = is_question(provider, &event, tool.as_deref());
    let wants_reply = (event == "PermissionRequest" || question) && !oversize;
    // A finished agent's closing words, cut so the message stays small.
    let message = s(raw, "message").or_else(|| {
        (event == "Stop").then(|| s(raw, "last_assistant_message")).flatten().map(|text| shorten(&text))
    });
    // Why a turn ended early: "rate_limit", "server_error".
    let message = if event == "StopFailure" { s(raw, "error") } else { message };
    // The first words of a request name a session that has no title yet.
    let message = if event == "UserPromptSubmit" { s(raw, "prompt").map(|text| text.chars().take(200).collect()) } else { message };
    Some(HookMsg {
        v: 1,
        provider: provider.to_string(),
        event,
        session_id,
        cwd: s(raw, "cwd"),
        transcript_path: s(raw, "transcript_path"),
        tool_name: s(raw, "tool_name"),
        tool_input,
        tool_input_oversize: oversize,
        message,
        notification_type: s(raw, "notification_type"),
        pids,
        window: 0,
        wants_reply,
        deadline_secs: if question {
            QUESTION_DEADLINE_SECS
        } else {
            PERMISSION_DEADLINE_SECS
        },
        always: if wants_reply { always_rules(provider, raw) } else { vec![] },
        failed,
        tests,
        tests_failed,
    })
}

/// Hook stdout for a PermissionRequest reply. None = print nothing (native prompt).
pub fn decision_json(r: &Reply) -> Option<String> {
    let decision = match r.decision.as_str() {
        "allow" => json!({ "behavior": "allow" }),
        "deny" => {
            let mut d = json!({ "behavior": "deny" });
            if let Some(m) = &r.message {
                d["message"] = json!(m);
            }
            d
        }
        _ => return None,
    };
    Some(
        json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } })
            .to_string(),
    )
}

/// Hook stdout for an answered AskUserQuestion: allow + the original questions + answers.
/// None = print nothing (the terminal asks).
pub fn question_json(tool_input: &Value, r: &Reply) -> Option<String> {
    if r.decision != "answer" {
        return None;
    }
    let answers = r.answers.as_ref().filter(|a| !a.is_empty())?;
    let questions = tool_input.get("questions")?.as_array()?;
    // Every answer must name a question that was asked.
    let asked: Vec<&str> = questions
        .iter()
        .filter_map(|q| q["question"].as_str())
        .collect();
    if !answers.keys().all(|k| asked.contains(&k.as_str())) {
        return None;
    }
    Some(
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "updatedInput": { "questions": questions, "answers": answers }
        }})
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(provider: &str, raw: Value) -> HookMsg {
        let mut raw = raw;
        raw["session_id"] = json!("a");
        build_msg(provider, &raw, vec![]).unwrap()
    }

    #[test]
    fn finished_tools_say_if_they_failed_and_drop_their_output() {
        let fail = finished("claude", json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "tool_input": {"command": "cargo build"}, "error": "Exit code 101"}));
        assert_eq!((fail.event.as_str(), fail.failed, fail.tests), ("PostToolUse", Some(true), None));
        let abort = finished("claude", json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "tool_input": {"command": "x"}, "is_interrupt": true}));
        assert_eq!(abort.failed, None);
        let write = finished("claude", json!({"hook_event_name": "PostToolUse", "tool_name": "Write", "tool_input": {"file_path": "C:/a.rs", "content": "x".repeat(MAX_TOOL_INPUT * 2)}, "tool_response": {}}));
        assert_eq!((write.tool_input, write.tool_input_oversize, write.failed), (Some(json!({"file_path": "C:/a.rs"})), false, Some(false)));
        for response in [json!({"output": "no", "exit_code": 1}), json!("Process exited with code 1\nOutput:"), json!([{"text": "{\"exit_code\":1}"}])] {
            assert_eq!(finished("codex", json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_response": response})).failed, Some(true));
        }
        assert_eq!(finished("codex", json!({"hook_event_name": "PostToolUse", "tool_input": {}, "tool_response": "fine"})).failed, None);
        let patch = finished("codex", json!({"hook_event_name": "PostToolUse", "tool_name": "apply_patch", "tool_input": {"command": "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-secret\n+b\n*** Add File: b.md\n+hi\n*** End Patch"}}));
        let kept = command(patch.tool_input.as_ref().unwrap()).unwrap();
        assert_eq!(patch_files(&kept), ["src/a.rs", "b.md"]);
        assert!(!kept.contains("secret"));
        assert_eq!(finished("claude", json!({"hook_event_name": "StopFailure", "error": "rate_limit"})).message.as_deref(), Some("rate_limit"));
    }

    #[test]
    fn tests_pass_only_when_something_says_so() {
        let ran = |command: &str, output: &str, failed| test_result(command, output, failed);
        assert_eq!(ran("cargo test 2>&1 | tail -5", "test result: ok. 62 passed; 0 failed; 1 ignored", Some(false)), Some(true));
        assert_eq!(ran("cargo test 2>&1 | tail -5", "test result: FAILED. 61 passed; 1 failed", Some(false)), Some(false));
        assert_eq!(ran("npx vitest run", "Tests  2 failed | 5 passed (7)", Some(true)), Some(false));
        assert_eq!(ran("cd web && npm test", "", Some(false)), Some(true));
        assert_eq!(ran("cd web && npm test", "boom", Some(true)), Some(false));
        // The exit code belongs to something else, or it may be the build that failed.
        assert_eq!(ran("npm test | tee log", "", Some(false)), None);
        assert_eq!(ran("npm test; echo done", "", Some(false)), None);
        assert_eq!(ran("npm run build && npm test", "boom", Some(true)), None);
        assert_eq!(ran("echo cargo test", "3 passed", Some(false)), None);
        assert_eq!(ran("npm testing", "3 passed", Some(false)), None);
    }


    #[test]
    fn allow_json_matches_contract() {
        let out = decision_json(&Reply {
            decision: "allow".into(),
            message: None,
            answers: None,
        })
        .unwrap();
        assert_eq!(
            out,
            r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}"#
        );
    }

    #[test]
    fn deny_carries_message() {
        let out = decision_json(&Reply {
            decision: "deny".into(),
            message: Some("no".into()),
            answers: None,
        })
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(v["hookSpecificOutput"]["decision"]["message"], "no");
    }

    #[test]
    fn unknown_decision_prints_nothing() {
        assert!(decision_json(&Reply {
            decision: "maybe".into(),
            message: None,
            answers: None
        })
        .is_none());
    }

    #[test]
    fn oversize_tool_input_is_not_approvable() {
        let big = "x".repeat(MAX_TOOL_INPUT + 10);
        let raw = json!({"hook_event_name":"PermissionRequest","session_id":"s","tool_name":"Bash","tool_input":{"command": big}});
        let m = build_msg("claude", &raw, vec![]).unwrap();
        assert!(m.tool_input.is_none());
        assert!(m.tool_input_oversize);
        assert!(!m.wants_reply);
    }

    #[test]
    fn always_allow_offers_only_plain_readable_rules() {
        let ask = |suggestions: Value| {
            build_msg("claude", &json!({"hook_event_name":"PermissionRequest","session_id":"s","tool_name":"Bash",
                "tool_input":{"command":"npm test"},"permission_suggestions": suggestions}), vec![]).unwrap().always
        };
        let rule = json!({"type":"addRules","behavior":"allow","destination":"localSettings","rules":[{"toolName":"Bash","ruleContent":"npm test"}]});
        let rules = ask(json!([{"type":"setMode","mode":"acceptEdits","destination":"session"}, rule, {"type":"addDirectories","directories":["/"],"destination":"session"}]));
        assert_eq!(rules, std::slice::from_ref(&rule));
        assert_eq!(always_label(&rules), Some(("Bash(npm test)".into(), "in this project")));
        let out: Value = serde_json::from_str(&always_json(&rules).unwrap()).unwrap();
        assert_eq!(out["hookSpecificOutput"]["decision"], json!({"behavior":"allow","updatedPermissions":[rule]}));

        let with = |key: &str, value: Value| { let mut rule = rule.clone(); rule[key] = value; rule };
        for bad in [
            json!([]),
            json!("x"),
            json!([with("behavior", json!("deny"))]),
            json!([with("type", json!("replaceRules"))]),
            json!([with("destination", json!("elsewhere"))]),
            json!([with("rules", json!([]))]),
            json!([with("rules", json!([{"toolName":"Bash","ruleContent":"a\nb"}]))]),
            json!([with("rules", json!([{"toolName":"Bash","ruleContent":"x".repeat(400)}]))]),
            json!([rule, with("destination", json!("userSettings"))]),
        ] {
            assert!(ask(bad.clone()).is_empty(), "{bad}");
        }
        assert!(always_json(&[]).is_none());
        assert_eq!(always_label(&[with("rules", json!([{"toolName":"Bash"}]))]).unwrap().0, "Bash (every use)");
        // Codex has no such reply.
        assert!(build_msg("codex", &json!({"hook_event_name":"PermissionRequest","session_id":"s","permission_suggestions":[rule]}), vec![]).unwrap().always.is_empty());
    }

    #[test]
    fn only_permission_request_waits() {
        let raw = json!({"hook_event_name":"Stop","session_id":"s"});
        assert!(!build_msg("codex", &raw, vec![]).unwrap().wants_reply);
        let raw = json!({"hook_event_name":"PermissionRequest","session_id":"s","tool_input":{"command":"ls"}});
        assert!(build_msg("codex", &raw, vec![]).unwrap().wants_reply);
    }

    #[test]
    fn question_answer_echoes_questions() {
        let ti = json!({"questions":[{"question":"Which framework?","header":"F","options":[{"label":"React"},{"label":"Vue"}],"multiSelect":false}]});
        let mut a = serde_json::Map::new();
        a.insert("Which framework?".into(), json!("React"));
        let out = question_json(
            &ti,
            &Reply {
                decision: "answer".into(),
                message: None,
                answers: Some(a),
            },
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "allow");
        assert_eq!(
            v["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "React"
        );
        assert_eq!(
            v["hookSpecificOutput"]["updatedInput"]["questions"][0]["header"],
            "F"
        );
    }

    #[test]
    fn unknown_question_key_prints_nothing() {
        let ti = json!({"questions":[{"question":"Q1","options":[]}]});
        let mut a = serde_json::Map::new();
        a.insert("Other".into(), json!("x"));
        assert!(question_json(
            &ti,
            &Reply {
                decision: "answer".into(),
                message: None,
                answers: Some(a)
            }
        )
        .is_none());
        assert!(question_json(
            &ti,
            &Reply {
                decision: "skip".into(),
                message: None,
                answers: None
            }
        )
        .is_none());
    }

    #[test]
    fn only_claude_questions_wait() {
        let raw = json!({"hook_event_name":"PreToolUse","session_id":"s","tool_name":"AskUserQuestion","tool_input":{"questions":[]}});
        assert!(build_msg("claude", &raw, vec![]).unwrap().wants_reply);
        assert_eq!(
            build_msg("claude", &raw, vec![]).unwrap().deadline_secs,
            QUESTION_DEADLINE_SECS
        );
        assert!(!build_msg("codex", &raw, vec![]).unwrap().wants_reply);
        let raw = json!({"hook_event_name":"PreToolUse","session_id":"s","tool_name":"Bash"});
        assert!(!build_msg("claude", &raw, vec![]).unwrap().wants_reply);
    }

    #[test]
    fn missing_session_is_dropped() {
        assert!(build_msg("claude", &json!({"hook_event_name":"Stop"}), vec![]).is_none());
    }

    fn cookie() -> Value {
        json!({"name":"desktime_session","value":"abc=def","domain":".desktime.com","path":"/","secure":true,"httpOnly":true,"expires":1893456000.5})
    }

    #[test]
    fn browser_session_parses_and_validates() {
        let body = json!({"type":"desktime_session","cookies":[cookie()]}).to_string();
        let BrowserMsg::DesktimeSession { cookies, sync } =
            parse_browser_msg(body.as_bytes()).unwrap()
        else {
            panic!()
        };
        assert!(!sync);
        assert_eq!(cookies[0].name, "desktime_session");
        assert!(cookies[0].http_only);
        let body = json!({"type":"desktime_session","cookies":[],"sync":true}).to_string();
        assert_eq!(
            parse_browser_msg(body.as_bytes()).unwrap(),
            BrowserMsg::DesktimeSession {
                cookies: vec![],
                sync: true
            }
        );
        assert_eq!(
            parse_browser_msg(br#"{"type":"desktime_revoke"}"#).unwrap(),
            BrowserMsg::DesktimeRevoke
        );
        // Session cookies carry no expiry.
        let mut c = cookie();
        c["expires"] = Value::Null;
        assert!(parse_browser_msg(
            json!({"type":"desktime_session","cookies":[c]})
                .to_string()
                .as_bytes()
        )
        .is_ok());
    }

    #[test]
    fn browser_message_shape_is_strict() {
        for body in [
            r#"{"type":"other"}"#,
            r#"{"type":"desktime_session"}"#,
            r#"{"type":"desktime_session","cookies":[],"extra":1}"#,
            r#"not json"#,
        ] {
            assert!(parse_browser_msg(body.as_bytes()).is_err(), "{body}");
        }
        let mut c = cookie();
        c["sameSite"] = json!("lax");
        assert!(parse_browser_msg(
            json!({"type":"desktime_session","cookies":[c.clone()]})
                .to_string()
                .as_bytes()
        )
        .is_ok());
        c["sameSite"] = json!("none; Domain=evil.com");
        assert!(parse_browser_msg(
            json!({"type":"desktime_session","cookies":[c.clone()]})
                .to_string()
                .as_bytes()
        )
        .is_err());
        c["sameSite"] = json!("lax");
        c["hostOnly"] = json!(true);
        assert!(parse_browser_msg(
            json!({"type":"desktime_session","cookies":[c]})
                .to_string()
                .as_bytes()
        )
        .is_err());
        let many: Vec<Value> = (0..65).map(|_| cookie()).collect();
        assert!(parse_browser_msg(
            json!({"type":"desktime_session","cookies":many})
                .to_string()
                .as_bytes()
        )
        .is_err());
        assert!(parse_browser_msg(&vec![b' '; MAX_BROWSER_MSG + 1]).is_err());
    }

    #[test]
    fn cookie_errors_never_echo_values() {
        let mut c = cookie();
        c["value"] = json!("secret;Domain=evil.com");
        let err = parse_browser_msg(
            json!({"type":"desktime_session","cookies":[c]})
                .to_string()
                .as_bytes(),
        )
        .unwrap_err();
        assert!(!err.contains("secret"));
        let err =
            parse_browser_msg(br#"{"type":"desktime_session","cookies":[{"value":"secret"}]}"#)
                .unwrap_err();
        assert!(!err.contains("secret"));
    }

    #[test]
    fn cookie_fields_are_checked() {
        let bad = |k: &str, v: Value| {
            let mut c = cookie();
            c[k] = v;
            parse_browser_msg(
                json!({"type":"desktime_session","cookies":[c]})
                    .to_string()
                    .as_bytes(),
            )
            .is_err()
        };
        for d in [
            "evil.com",
            "desktime.com.evil.com",
            "evildesktime.com",
            "..desktime.com",
            "a..desktime.com",
            "desk time.com",
        ] {
            assert!(bad("domain", json!(d)), "{d}");
        }
        for d in [
            "desktime.com",
            ".desktime.com",
            "app.desktime.com",
            "DeskTime.com",
        ] {
            assert!(!bad("domain", json!(d)), "{d}");
        }
        assert!(bad("name", json!("")));
        assert!(bad("name", json!("a=b")));
        assert!(bad("name", json!("x".repeat(257))));
        assert!(bad("value", json!("a\nb")));
        assert!(bad("value", json!("x".repeat(4097))));
        assert!(bad("path", json!("app")));
        assert!(bad("path", json!("/a;b")));
        assert!(bad("expires", json!(-1.0)));
        assert!(bad("expires", json!(1e12)));
        assert!(format!(
            "{:?}",
            serde_json::from_value::<BrowserCookie>(cookie()).unwrap()
        )
        .find("abc")
        .is_none());
    }

    #[test]
    fn browser_frames_and_hook_frames_do_not_mix() {
        let frame = serde_json::to_string(&BrowserFrame {
            browser: BrowserMsg::DesktimeRevoke,
        })
        .unwrap();
        assert_eq!(frame, r#"{"browser":{"type":"desktime_revoke"}}"#);
        assert!(serde_json::from_str::<HookMsg>(&frame).is_err());
        let hook = serde_json::to_string(&HookMsg {
            v: 1,
            provider: "claude".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(serde_json::from_str::<BrowserFrame>(&hook).is_err());
        assert_eq!(
            serde_json::to_string(&BrowserReply::result(Ok(()))).unwrap(),
            r#"{"ok":true}"#
        );
        assert_eq!(
            serde_json::to_string(&BrowserReply::result(Err("x".into()))).unwrap(),
            r#"{"ok":false,"error":"x"}"#
        );
    }

    #[test]
    fn focused_questions_use_terminal_but_permissions_keep_their_route() {
        let question =
            json!({"hook_event_name":"PreToolUse","session_id":"s","tool_name":"AskUserQuestion"});
        let msg = build_msg("claude", &question, vec![]).unwrap();
        assert!(question_in_terminal(&msg, true));
        assert!(!question_in_terminal(&msg, false));
        assert!(!question_in_terminal(
            &build_msg("codex", &question, vec![]).unwrap(),
            true
        ));
        let permission =
            json!({"hook_event_name":"PermissionRequest","session_id":"s","tool_name":"Bash"});
        for provider in ["claude", "codex"] {
            assert!(!question_in_terminal(
                &build_msg(provider, &permission, vec![]).unwrap(),
                true
            ));
        }
    }
}
