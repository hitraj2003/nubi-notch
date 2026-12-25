//! Match the original alert expressions, including JavaScript UTF-16 slice limits.
fn truncate_utf16(value: &str, limit: usize) -> String {
    // JS can retain a lone surrogate at the boundary. Rust strings cannot; use
    // its visible replacement glyph rather than retaining an extra code point.
    String::from_utf16_lossy(&value.encode_utf16().take(limit).collect::<Vec<_>>())
}
fn js_whitespace(value: char) -> bool {
    matches!(value as u32, 0x0009..=0x000d | 0x0020 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
pub fn notch_body(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut space = false;
    for ch in value.chars() {
        if js_whitespace(ch) {
            if !space {
                normalized.push(' ');
            }
            space = true;
        } else {
            normalized.push(ch);
            space = false;
        }
    }
    truncate_utf16(&normalized, 160)
}
/// Who, and what happened. The core sends the same few titles for every session; people know a
/// session by its name.
pub fn words(state: &nubi_core::state::Inner, alert: &nubi_core::state::Alert) -> (String, String) {
    let source = crate::host::alert_source(&alert.provider);
    let session = alert.session_key.as_ref().and_then(|key| state.sessions.get(key));
    let Some(session) = session else {
        if alert.kind == "limit" {
            return (format!("{source}'s limit will not last"), alert.body.clone());
        }
        let title = if alert.provider == "nubi" { alert.title.clone() } else { format!("{source} · {}", alert.title) };
        return (title, alert.body.clone());
    };
    let label = if session.name.is_empty() { &session.folder } else { &session.name };
    let mut name = if label.is_empty() { source.to_owned() } else { label.clone() };
    // The end of the title says what happened, so a long name gives way.
    if name.chars().count() > 24 {
        name = name.chars().take(23).collect::<String>().trim_end().to_owned() + "…";
    }
    // Only while it still fits the moment: a session that moved on says something else.
    let activity = |states: &[&str]| if states.contains(&session.state.as_str()) { session.activity.clone() } else { String::new() };
    match alert.kind.as_str() {
        "done" => {
            // The facts first: they are what a glance is for.
            let facts = session.done.as_ref().map(|done| done.facts()).unwrap_or_default();
            let said = activity(&["done", "idle"]);
            (format!("{name} finished"), if facts.is_empty() || said.is_empty() { facts + &said } else { format!("{facts}. {said}") })
        }
        "stuck" => (format!("{name} may be stuck"), alert.body.clone()),
        "stopped" => {
            let why = alert.body.strip_prefix("Stopped: ").map(|why| {
                let mut letters = why.chars();
                letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
            });
            (format!("{name} stopped early"), why.unwrap_or_else(|| "There was an error. Its terminal says more.".into()))
        }
        "idle" => (format!("{name} is waiting for you"), activity(&["done", "idle"])),
        "permission" if alert.body.contains("answer in terminal") => (format!("{name} needs your OK"), "Too long to show here. Answer in the terminal.".into()),
        "permission" => (format!("{name} needs your OK"), activity(&["waiting"])),
        "question" => (
            format!("{name} has a question"),
            alert.body.strip_prefix(&format!("{label} · ")).unwrap_or(&alert.body).into(),
        ),
        _ => (format!("{source} · {}", alert.title), alert.body.clone()),
    }
}
pub fn card_body(value: &str) -> String {
    truncate_utf16(value, 200)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alerts_name_the_session_and_what_happened() {
        use nubi_core::{protocol::HookMsg, state::{Alert, Inner}};
        let mut state = Inner::default();
        let mut tell = |event: &str, tool: &str, input: serde_json::Value| {
            let alert = state.on_event(&HookMsg {
                provider: "claude".into(), session_id: "a".into(), cwd: Some("C:\\work\\shop".into()), event: event.into(),
                tool_name: Some(tool.into()), tool_input: Some(input), message: Some("All 31 tests pass.".into()), ..Default::default()
            }).unwrap();
            words(&state, &alert)
        };
        let pair = |title: &str, body: &str| (title.to_owned(), body.to_owned());
        assert_eq!(tell("PermissionRequest", "Bash", serde_json::json!({"command": "git push"})), pair("shop needs your OK", "Asks to run git push"));
        assert_eq!(tell("PreToolUse", "AskUserQuestion", serde_json::json!({"questions": [{"question": "Ship it?"}]})), pair("shop has a question", "Ship it?"));
        assert_eq!(tell("Stop", "", serde_json::json!({})), pair("shop finished", "All 31 tests pass."));
        let done = state.sessions.get_mut("claude:a").unwrap().done.as_mut().unwrap();
        (done.took_ms, done.files) = (720_000, vec!["a".into(), "b".into()]);
        let mut alert = Alert { ts: 0, provider: "claude".into(), kind: "done".into(), title: String::new(), body: "Stopped: the usage limit is reached".into(), session_key: Some("claude:a".into()), queued: false };
        assert_eq!(words(&state, &alert), pair("shop finished", "12 min, 2 files changed. All 31 tests pass."));
        alert.kind = "stopped".into();
        assert_eq!(words(&state, &alert), pair("shop stopped early", "The usage limit is reached"));
    }
    #[test]
    fn original_alert_expressions_match_emoji_boundaries_and_whitespace() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/alert-text.json")).unwrap();
        let mut examples = Vec::new();
        for case in fixture["cases"].as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            for (name, actual) in [("top", notch_body(input)), ("card", card_body(input))] {
                let units: Vec<u16> = case[name]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_u64().unwrap() as u16)
                    .collect();
                examples.push(serde_json::json!({"surface": name, "input": input, "original": String::from_utf16_lossy(&units), "native": actual, "units": units.len()}));
                assert_eq!(
                    actual,
                    String::from_utf16_lossy(&units),
                    "{name}: {input:?}"
                );
                assert!(actual.encode_utf16().count() <= if name == "top" { 160 } else { 200 });
            }
        }

        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/native/alerts");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("text-comparison.json"),
            serde_json::to_vec(&examples).unwrap(),
        )
        .unwrap();
    }
}
