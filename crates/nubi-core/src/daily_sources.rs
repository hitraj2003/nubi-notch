//! Turns read from Claude's and Codex's own session files, for what Nubi's notes miss.
//! These files are large: they are read line by line and never loaded whole.
use crate::activity::Entry;
use chrono::{DateTime, Days, NaiveDate};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// A longer line is skipped without being kept.
const MAX_LINE: usize = 4 * 1024 * 1024;
/// A Codex session can go on for days after the day its file is filed under.
const BACK_DAYS: u64 = 7;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub entry: Entry,
    /// No answer yet.
    pub unfinished: bool,
}

/// Calls `each` for every line. `false` stops reading.
fn lines(mut from: impl BufRead, buffer: &mut Vec<u8>, mut each: impl FnMut(&str) -> bool) {
    let mut too_long = false;
    buffer.clear();
    loop {
        let Ok(chunk) = from.fill_buf() else { return };
        if chunk.is_empty() {
            break;
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if !too_long && buffer.len() + part.len() <= MAX_LINE {
            buffer.extend_from_slice(part);
        } else {
            too_long = true;
            buffer.clear();
        }
        let used = end.map_or(chunk.len(), |at| at + 1);
        from.consume(used);
        if end.is_some() {
            if !too_long && !std::str::from_utf8(buffer).map_or(true, &mut each) {
                return;
            }
            buffer.clear();
            too_long = false;
        }
    }
    if !too_long && !buffer.is_empty() {
        if let Ok(line) = std::str::from_utf8(buffer) {
            each(line);
        }
    }
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|found| found.path())
}

/// The `.jsonl` files of a folder that changed at or after `from_ms`.
fn changed(dir: &Path, from_ms: u64) -> impl Iterator<Item = PathBuf> {
    entries(dir).filter(move |path| {
        path.extension().is_some_and(|e| e == "jsonl")
            && path
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .is_some_and(|t| t.as_millis() as u64 >= from_ms)
    })
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn time(value: &Value) -> u64 {
    DateTime::parse_from_rfc3339(text(value, "timestamp")).map_or(0, |t| t.timestamp_millis().max(0) as u64)
}

/// The turns that ended in `from_ms..to_ms`, the local day `date`.
/// `claude` is the `projects` folder, `codex` the `sessions` folder.
pub fn turns(claude: &Path, codex: &Path, date: NaiveDate, from_ms: u64, to_ms: u64) -> Vec<Turn> {
    let mut buffer = Vec::new();
    let mut found = Vec::new();
    // A resumed session can hold a copy of the earlier lines.
    let mut seen = HashSet::new();
    let mut keep = |turn: Turn| {
        if (from_ms..to_ms).contains(&turn.entry.ended_ms)
            && seen.insert((turn.entry.ended_ms, turn.entry.took_ms, turn.entry.asked.clone()))
        {
            found.push(turn);
        }
    };
    for project in entries(claude) {
        for path in changed(&project, from_ms) {
            claude_file(&path, &mut buffer, &mut keep);
        }
    }
    for back in 0..=BACK_DAYS {
        let Some(day) = date.checked_sub_days(Days::new(back)) else { break };
        let folder = codex.join(day.format("%Y").to_string()).join(day.format("%m").to_string()).join(day.format("%d").to_string());
        for path in changed(&folder, from_ms) {
            codex_file(&path, &mut buffer, &mut keep);
        }
    }
    found
}

/// The words a person typed, or None when the line is not a request.
fn request(value: &Value) -> Option<&str> {
    let flag = |key| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    if flag("isMeta") || flag("isCompactSummary") {
        return None;
    }
    // "<...>" is added by tools; the other is Claude's own note that the person stopped it.
    let typed = |t: &&str| !t.trim().is_empty() && !t.starts_with('<') && !t.starts_with("[Request interrupted");
    match &value["message"]["content"] {
        Value::String(content) => Some(content.as_str()).filter(typed),
        Value::Array(parts) if !parts.iter().any(|p| p["type"] == "tool_result") => {
            parts.iter().filter(|p| p["type"] == "text").map(|p| self::text(p, "text")).find(typed)
        }
        _ => None,
    }
}

/// A turn being read: from the person's request to the next one.
struct Open {
    entry: Entry,
    started_ms: u64,
    last_ms: u64,
    answered_ms: u64,
}

impl Open {
    fn close(mut self) -> Turn {
        let unfinished = self.answered_ms == 0;
        self.entry.ended_ms = if unfinished { self.last_ms } else { self.answered_ms };
        self.entry.took_ms = self.entry.ended_ms.saturating_sub(self.started_ms);
        self.entry.cut();
        Turn { entry: self.entry, unfinished }
    }
}

fn claude_file(path: &Path, buffer: &mut Vec<u8>, keep: &mut impl FnMut(Turn)) {
    let Ok(file) = File::open(path) else { return };
    let (mut custom, mut ai) = (String::new(), String::new());
    let mut open: Option<Open> = None;
    let mut done = Vec::new();
    lines(BufReader::new(file), buffer, |line| {
        let message = line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"");
        if !message && !line.contains("-title\"") {
            return true;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { return true };
        match text(&value, "type") {
            "custom-title" => custom = text(&value, "customTitle").trim().into(),
            "ai-title" => ai = text(&value, "aiTitle").trim().into(),
            kind @ ("user" | "assistant") if value["isSidechain"] != true => {
                let at = time(&value);
                if at == 0 {
                    return true;
                }
                if let Some(asked) = (kind == "user").then(|| request(&value)).flatten() {
                    done.extend(open.take().map(Open::close));
                    // A program's request: neither it nor its answer is the person's turn.
                    if value["promptSource"] != "sdk" {
                        let entry = Entry {
                            provider: "claude".into(),
                            session_id: text(&value, "sessionId").into(),
                            folder: text(&value, "cwd").into(),
                            asked: asked.trim().into(),
                            ..Default::default()
                        };
                        open = Some(Open { entry, started_ms: at, last_ms: at, answered_ms: 0 });
                    }
                    return true;
                }
                let Some(turn) = &mut open else { return true };
                turn.last_ms = turn.last_ms.max(at);
                if kind != "assistant" {
                    return true;
                }
                for part in value["message"]["content"].as_array().into_iter().flatten() {
                    match text(part, "type") {
                        "text" if !text(part, "text").trim().is_empty() => {
                            turn.answered_ms = at;
                            turn.entry.message = text(part, "text").trim().into();
                        }
                        "tool_use" if matches!(text(part, "name"), "Edit" | "Write" | "MultiEdit" | "NotebookEdit") => {
                            let input = &part["input"];
                            let file = input["file_path"].as_str().or_else(|| input["notebook_path"].as_str());
                            if let Some(file) = file {
                                if !turn.entry.files.iter().any(|known| known.eq_ignore_ascii_case(file)) {
                                    turn.entry.files.push(file.into());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        true
    });
    done.extend(open.map(Open::close));
    let name = if custom.is_empty() { ai } else { custom };
    for mut turn in done {
        turn.entry.name = name.clone();
        keep(turn);
    }
}

fn codex_file(path: &Path, buffer: &mut Vec<u8>, keep: &mut impl FnMut(Turn)) {
    let Ok(file) = File::open(path) else { return };
    let (mut session, mut folder, mut asked) = (String::new(), String::new(), String::new());
    lines(BufReader::new(file), buffer, |line| {
        let wanted = line.contains("\"session_meta\"")
            || line.contains("\"UserMessage\"")
            || line.contains("\"task_started\"")
            || line.contains("\"task_complete\"");
        if !wanted {
            return true;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { return true };
        let payload = &value["payload"];
        match (text(&value, "type"), text(payload, "type")) {
            // Only the first one is about this file.
            ("session_meta", _) if session.is_empty() => {
                if text(payload, "originator") == "codex_exec" {
                    return false;
                }
                session = text(payload, "id").into();
                folder = text(payload, "cwd").into();
            }
            ("event_msg", "task_started") => asked.clear(),
            ("event_msg", "item_completed") if payload["item"]["type"] == "UserMessage" && asked.is_empty() => {
                let parts = payload["item"]["content"].as_array().into_iter().flatten();
                asked = parts
                    .map(|p| text(p, "text"))
                    .find(|t| !t.trim().is_empty() && !t.starts_with('<') && !t.starts_with("# AGENTS.md"))
                    .unwrap_or("")
                    .trim()
                    .into();
            }
            ("event_msg", "task_complete") => {
                // Unix seconds.
                let ended_ms = payload["completed_at"].as_f64().map_or_else(|| time(&value), |s| (s * 1000.0) as u64);
                let mut entry = Entry {
                    ended_ms,
                    took_ms: payload["duration_ms"].as_u64().unwrap_or(0),
                    provider: "codex".into(),
                    session_id: session.clone(),
                    folder: folder.clone(),
                    asked: std::mem::take(&mut asked),
                    failed: !payload["error"].is_null(),
                    message: text(payload, "last_agent_message").trim().into(),
                    ..Default::default()
                };
                entry.cut();
                keep(Turn { entry, unfinished: false });
            }
            _ => {}
        }
        true
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::activity::test_dir;
    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use std::io::Write;

    pub(crate) fn ms(day: u32, hour: u32, minute: u32) -> u64 {
        Utc.with_ymd_and_hms(2026, 12, day, hour, minute, 0).unwrap().timestamp_millis() as u64
    }
    fn stamp(at: u64) -> String {
        Utc.timestamp_millis_opt(at as i64).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }
    fn write(path: &Path, lines: &[Value]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(path, text).unwrap();
    }
    fn user(at: u64, content: Value) -> Value {
        json!({"type":"user","timestamp":stamp(at),"sessionId":"s1","cwd":"C:\\work\\app","message":{"role":"user","content":content}})
    }
    fn assistant(at: u64, content: Value) -> Value {
        json!({"type":"assistant","timestamp":stamp(at),"sessionId":"s1","message":{"role":"assistant","content":content}})
    }
    fn say(at: u64, said: &str) -> Value {
        assistant(at, json!([{"type":"text","text":said}]))
    }
    fn day(dir: &Path, date: u32, from: u64, to: u64) -> Vec<Turn> {
        let mut found = turns(&dir.join("claude"), &dir.join("codex"), NaiveDate::from_ymd_opt(2026, 12, date).unwrap(), from, to);
        found.sort_by_key(|t| t.entry.ended_ms);
        found
    }

    #[test]
    fn only_the_turns_of_that_day_from_a_claude_file() {
        let dir = test_dir("sources-claude");
        let mut meta = user(ms(27, 9, 1), json!("not typed"));
        meta["isMeta"] = json!(true);
        let mut side = say(ms(27, 9, 3), "from a helper");
        side["isSidechain"] = json!(true);
        write(&dir.join("claude/p/s1.jsonl"), &[
            user(ms(26, 9, 0), json!("day before")),
            say(ms(26, 9, 5), "old"),
            user(ms(26, 23, 50), json!("over midnight")),
            say(ms(27, 0, 10), "done late"),
            user(ms(27, 9, 0), json!([{"type":"text","text":"<tag>x</tag>"},{"type":"text","text":"fix it"}])),
            meta,
            json!({"type":"ai-title","aiTitle":"Auto name","sessionId":"s1"}),
            assistant(ms(27, 9, 2), json!([{"type":"tool_use","name":"Edit","input":{"file_path":"C:\\work\\app\\a.rs"}}])),
            user(ms(27, 9, 2), json!([{"type":"tool_result","content":"ok"}])),
            say(ms(27, 9, 2), "fixed"),
            side,
            user(ms(27, 9, 4), json!("[Request interrupted by user]")),
            json!({"type":"custom-title","customTitle":"My name","sessionId":"s1"}),
            user(ms(27, 10, 0), json!("still going")),
            assistant(ms(27, 10, 7), json!([{"type":"tool_use","name":"Bash","input":{}}])),
            user(ms(28, 9, 0), json!("day after")),
            say(ms(28, 9, 1), "new"),
        ]);
        let found = day(&dir, 27, ms(27, 0, 0), ms(28, 0, 0));
        let asked: Vec<&str> = found.iter().map(|t| t.entry.asked.as_str()).collect();
        assert_eq!(asked, ["over midnight", "fix it", "still going"]);
        assert_eq!(found[1].entry.message, "fixed");
        assert_eq!(found[1].entry.took_ms, 120_000);
        assert_eq!(found[1].entry.files, ["C:\\work\\app\\a.rs"]);
        assert_eq!(found[1].entry.name, "My name");
        assert!(found[2].unfinished && !found[1].unfinished);
        assert_eq!(found[2].entry.ended_ms, ms(27, 10, 7));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn codex_turns_and_its_own_runs_left_out() {
        let dir = test_dir("sources-codex");
        let meta = |originator: &str| json!({"type":"session_meta","payload":{"id":"c1","cwd":"C:\\work\\app","originator":originator}});
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let asked = |said: &str| event(json!({"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":said}]}}));
        let complete = |end: u64, error: Value| event(json!({"type":"task_complete","completed_at":end / 1000,"duration_ms":60_000,"last_agent_message":"ok","error":error}));
        let turns_of = |originator: &str| vec![
            meta(originator),
            asked("# AGENTS.md instructions"),
            asked("add a test"),
            complete(ms(27, 8, 0), Value::Null),
            event(json!({"type":"task_started"})),
            asked("again"),
            complete(ms(27, 8, 30), json!({"message":"no"})),
            complete(ms(28, 8, 0), Value::Null),
        ];
        // Filed under an earlier day.
        write(&dir.join("codex/2026/12/22/a.jsonl"), &turns_of("codex-tui"));
        write(&dir.join("codex/2026/12/27/b.jsonl"), &turns_of("codex_exec"));
        let found = day(&dir, 27, ms(27, 0, 0), ms(28, 0, 0));
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].entry.asked.as_str(), found[0].entry.failed), ("add a test", false));
        assert_eq!((found[1].entry.asked.as_str(), found[1].entry.failed), ("again", true));
        assert_eq!(found[0].entry.ended_ms, ms(27, 8, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn short_and_long_days_lose_and_double_no_turn() {
        let dir = test_dir("sources-clock");
        let mut all = vec![];
        for hour in 0..72 {
            let at = ms(26, 0, 30) + hour * 3_600_000;
            all.push(user(at, json!(format!("turn {hour}"))));
            all.push(say(at + 60_000, "ok"));
        }
        write(&dir.join("claude/p/s1.jsonl"), &all);
        // The clock goes forward (23 hours), then back (25 hours).
        for hours in [23, 25] {
            let first = ms(27, 0, 0);
            let second = first + hours * 3_600_000;
            let before = day(&dir, 26, ms(26, 0, 0), first).len();
            let middle = day(&dir, 27, first, second).len();
            let after = day(&dir, 28, second, ms(29, 0, 0)).len();
            assert_eq!(middle as u64, hours);
            assert_eq!(before + middle + after, 72);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_line_over_the_limit_is_skipped() {
        let long = "x".repeat(MAX_LINE + 1);
        let text = format!("a\n{long}\nb\n{long}");
        let mut seen = vec![];
        let mut buffer = Vec::new();
        lines(BufReader::new(text.as_bytes()), &mut buffer, |line| {
            seen.push(line.to_string());
            true
        });
        assert_eq!(seen, ["a", "b"]);
        assert!(buffer.capacity() <= 2 * MAX_LINE);
    }

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        size: u32,
        faults: u32,
        peak_working_set: usize,
        rest: [usize; 7],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, memory: *mut Memory, size: u32) -> i32;
    }
    fn peak() -> usize {
        let mut memory = Memory { size: std::mem::size_of::<Memory>() as u32, ..Default::default() };
        assert_ne!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.size) }, 0);
        memory.peak_working_set
    }

    #[test]
    #[ignore = "writes 200 MB; run alone by name"]
    fn a_200_mb_session_file_needs_little_memory() {
        let dir = test_dir("sources-big");
        let path = dir.join("claude/p/s1.jsonl");
        write(&path, &[user(ms(27, 9, 0), json!("big day"))]);
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        let block = vec![b'x'; 1024 * 1024];
        for _ in 0..4 {
            file.write_all(b"{\"type\":\"user\",\"a\":\"").unwrap();
            for _ in 0..50 {
                file.write_all(&block).unwrap();
            }
            file.write_all(b"\"}\n").unwrap();
        }
        // And many lines under the limit.
        let filler = say(ms(27, 9, 1), &"y".repeat(3 * 1024 * 1024));
        for _ in 0..3 {
            writeln!(file, "{filler}").unwrap();
        }
        writeln!(file, "{}", say(ms(27, 9, 2), "done")).unwrap();
        drop(file);
        drop(filler);
        assert!(path.metadata().unwrap().len() > 200 * 1024 * 1024);
        let before = peak();
        let found = day(&dir, 27, ms(27, 0, 0), ms(28, 0, 0));
        let extra = peak().saturating_sub(before);
        println!("extra memory: {} MB", extra / 1024 / 1024);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].entry.message, "done");
        assert!(extra < 50 * 1024 * 1024, "{extra}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
