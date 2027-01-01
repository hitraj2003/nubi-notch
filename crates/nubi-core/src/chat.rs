//! A whole conversation, read from the agent's own session file, newest part first.
//! The files are large: one part of the file is read at a time, from the end.
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const PART: u64 = 1024 * 1024;
/// A part grows to this when it holds few messages, for example long outputs.
const MOST: u64 = 16 * PART;
const ENOUGH: usize = 40;
const MAX_TEXT: usize = 12_000;
const MAX_OUTPUT: usize = 3_000;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Line {
    /// "me" | "agent" | "command"
    pub kind: &'static str,
    pub text: String,
    pub output: String,
    pub failed: bool,
    #[serde(skip)]
    call: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Page {
    pub lines: Vec<Line>,
    /// Give this as `before` for the part above. None: this is the beginning.
    pub older: Option<u64>,
}

/// `before`: where the page below it began. None: the end of the file.
pub fn page(path: &Path, provider: &str, before: Option<u64>) -> Result<Page, String> {
    let mut file = File::open(path).map_err(|_| "The chat file is gone")?;
    let end = file.metadata().map_err(|e| e.to_string())?.len();
    let end = before.unwrap_or(end).min(end);
    let mut size = PART;
    loop {
        let start = end.saturating_sub(size);
        let mut bytes = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut bytes)).map_err(|e| e.to_string())?;
        // The first line is probably cut; it belongs to the part above.
        let skip = if start == 0 { 0 } else { bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |at| at + 1) };
        let lines = read(&bytes[skip..], provider);
        if start == 0 || size >= MOST || lines.len() >= ENOUGH {
            // A single line longer than `MOST` is passed over, so that going up never stops.
            let from = if skip == bytes.len() { start } else { start + skip as u64 };
            return Ok(Page { lines, older: (from > 0).then_some(from) });
        }
        size *= 4;
    }
}

fn read(bytes: &[u8], provider: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for raw in bytes.split(|b| *b == b'\n') {
        // The last line may still be being written.
        let Ok(value) = serde_json::from_slice::<Value>(raw) else { continue };
        if provider == "codex" {
            codex(&value, &mut lines);
        } else {
            claude(&value, &mut lines);
        }
    }
    lines
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.into(),
    }
}

fn say(lines: &mut Vec<Line>, kind: &'static str, words: &str) {
    let words = words.trim();
    // "<...>" and the instructions file are added by the tools, not typed.
    let added = kind == "me" && (words.starts_with('<') || words.starts_with("# AGENTS.md"));
    if !words.is_empty() && !added {
        lines.push(Line { kind, text: cut(words, MAX_TEXT), output: String::new(), failed: false, call: String::new() });
    }
}

fn ran(lines: &mut Vec<Line>, call: &str, name: &str, input: &Value) {
    let field = ["command", "cmd", "file_path", "notebook_path", "path", "pattern", "query", "url", "description"].iter().find_map(|key| match &input[*key] {
        Value::String(value) => Some(value.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    });
    let words = match (field, input.as_str()) {
        (Some(field), _) if matches!(name, "Bash" | "PowerShell" | "shell" | "exec_command") => field,
        (Some(field), _) => format!("{name} {field}"),
        (None, Some(raw)) => format!("{name}\n{raw}"),
        _ => name.into(),
    };
    lines.push(Line { kind: "command", text: cut(&words, MAX_OUTPUT), output: String::new(), failed: false, call: call.into() });
}

fn result(lines: &mut [Line], call: &str, output: &str, failed: bool) {
    if let Some(line) = lines.iter_mut().rev().find(|line| line.call == call && !call.is_empty()) {
        line.output = cut(output.trim(), MAX_OUTPUT);
        line.failed = failed;
    }
}

/// Text that is a string, or a list of parts with `text`.
fn joined(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(|part| text(part, "text")).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn claude(value: &Value, lines: &mut Vec<Line>) {
    let flag = |key: &str| value[key] == true;
    if flag("isSidechain") || flag("isMeta") || flag("isCompactSummary") {
        return;
    }
    let kind = match text(value, "type") {
        "user" => "me",
        "assistant" => "agent",
        _ => return,
    };
    let content = &value["message"]["content"];
    if let Some(words) = content.as_str() {
        return say(lines, kind, words);
    }
    for part in content.as_array().into_iter().flatten() {
        match text(part, "type") {
            "text" => say(lines, kind, text(part, "text")),
            "tool_use" => ran(lines, text(part, "id"), text(part, "name"), &part["input"]),
            "tool_result" => result(lines, text(part, "tool_use_id"), &joined(&part["content"]), part["is_error"] == true),
            _ => {}
        }
    }
}

fn codex(value: &Value, lines: &mut Vec<Line>) {
    let item = &value["payload"];
    if text(value, "type") != "response_item" {
        return;
    }
    match text(item, "type") {
        "message" => match text(item, "role") {
            "user" => item["content"].as_array().into_iter().flatten().for_each(|part| say(lines, "me", text(part, "text"))),
            "assistant" => say(lines, "agent", &joined(&item["content"])),
            _ => {}
        },
        "function_call" => {
            let input = serde_json::from_str(text(item, "arguments")).unwrap_or(Value::Null);
            ran(lines, text(item, "call_id"), text(item, "name"), &input);
        }
        "custom_tool_call" => ran(lines, text(item, "call_id"), text(item, "name"), &item["input"]),
        "function_call_output" | "custom_tool_call_output" => result(lines, text(item, "call_id"), &joined(&item["output"]), false),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::test_dir;
    use serde_json::json;

    fn file(name: &str, lines: &[Value]) -> std::path::PathBuf {
        let path = test_dir(name).join("chat.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        path
    }
    fn short(page: &Page) -> Vec<(&str, &str, &str)> {
        page.lines.iter().map(|line| (line.kind, line.text.as_str(), line.output.as_str())).collect()
    }

    #[test]
    fn a_claude_chat_shows_what_was_said_and_run() {
        let path = file("chat-claude", &[
            json!({"type":"user","message":{"content":"Fix the login"}}),
            json!({"type":"user","isMeta":true,"message":{"content":"hidden"}}),
            json!({"type":"user","message":{"content":"<system-reminder>hidden</system-reminder>"}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"hidden"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hidden"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"I run the tests."},{"type":"tool_use","id":"a","name":"Bash","input":{"command":"npm test"}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":[{"type":"text","text":"1 failed\n"}]}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Read","input":{"file_path":"a.ts"}}]}}),
        ]);
        let page = page(&path, "claude", None).unwrap();
        assert_eq!(short(&page), [("me", "Fix the login", ""), ("agent", "I run the tests.", ""), ("command", "npm test", "1 failed"), ("command", "Read a.ts", "")]);
        assert!(page.lines[2].failed);
        assert_eq!(page.older, None);
    }

    #[test]
    fn a_codex_chat_shows_what_was_said_and_run() {
        let item = |payload: Value| json!({"type":"response_item","payload":payload});
        let path = file("chat-codex", &[
            item(json!({"type":"message","role":"developer","content":[{"type":"input_text","text":"hidden"}]})),
            item(json!({"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>hidden"},{"type":"input_text","text":"Sort it"}]})),
            item(json!({"type":"function_call","call_id":"a","name":"exec_command","arguments":"{\"cmd\":\"ls\"}"})),
            item(json!({"type":"function_call_output","call_id":"a","output":"one"})),
            item(json!({"type":"custom_tool_call","call_id":"b","name":"apply_patch","input":"*** Begin"})),
            item(json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]})),
        ]);
        let page = page(&path, "codex", None).unwrap();
        assert_eq!(short(&page), [("me", "Sort it", ""), ("command", "ls", "one"), ("command", "apply_patch\n*** Begin", ""), ("agent", "Done", "")]);
    }

    #[test]
    fn going_up_a_long_chat_finds_every_message_once() {
        let filler = "x".repeat(9_000);
        let all: Vec<_> = (0..700).map(|n| json!({"type":"assistant","message":{"content":[{"type":"text","text":format!("{n} é {filler}")}]}})).collect();
        let path = file("chat-long", &all);
        let (mut found, mut before, mut pages) = (Vec::new(), None, 0);
        loop {
            let part = page(&path, "claude", before).unwrap();
            found.splice(0..0, part.lines.iter().map(|line| line.text.split(' ').next().unwrap().parse::<usize>().unwrap()));
            pages += 1;
            if part.older.is_none() {
                break;
            }
            assert!(before.is_none_or(|last| part.older.unwrap() < last));
            before = part.older;
        }
        assert_eq!(found, (0..700).collect::<Vec<_>>());
        assert!(pages > 3);
    }
}
