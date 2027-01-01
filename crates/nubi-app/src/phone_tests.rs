use super::*;
use nubi_core::protocol::HookMsg;
use tokio::sync::oneshot;

fn asks(event: &str, tool: &str, input: Value) -> (Inner, u64, oneshot::Receiver<Reply>) {
    let mut state = Inner::default();
    let message = HookMsg {
        provider: "claude".into(), event: event.into(), session_id: "one".into(), cwd: Some("C:\\Work\\website".into()),
        transcript_path: Some("C:\\private\\chat.jsonl".into()), tool_name: Some(tool.into()), tool_input: Some(input), wants_reply: true, ..Default::default()
    };
    state.on_event(&message);
    let (tx, rx) = oneshot::channel();
    let id = state.add_pending(&message, tx, 60_000);
    (state, id, rx)
}

#[test]
fn the_phone_sees_the_whole_command_and_nothing_private() {
    let (state, id, _rx) = asks("PermissionRequest", "Bash", json!({ "command": "git push" }));
    let view = agents(&state);
    let agent = &view["agents"][0];
    assert_eq!((agent["key"].as_str(), agent["request"]["id"].as_u64()), (Some("claude:one"), Some(id)));
    assert_eq!(agent["request"]["input"]["command"], "git push");
    let text = view.to_string();
    assert!(!text.contains("private") && !text.contains("settings"), "{text}");
}

#[test]
fn a_command_is_allowed_once_and_never_always() {
    let (mut state, id, mut rx) = asks("PermissionRequest", "Bash", json!({ "command": "git push" }));
    for wrong in [json!({ "do": "always", "request": id }), json!({ "do": "answer", "request": id, "answers": { "a": "b" } }), json!({ "do": "allow" }), json!({ "do": "allow", "request": id + 9 })] {
        assert!(change(&mut state, &wrong).is_err(), "{wrong}");
        assert!(rx.try_recv().is_err());
    }
    change(&mut state, &json!({ "do": "allow", "request": id })).unwrap();
    assert_eq!(rx.try_recv().unwrap().decision, "allow");
    assert!(change(&mut state, &json!({ "do": "deny", "request": id })).is_err());
}

#[test]
fn a_question_gets_the_chosen_answer_but_cannot_be_allowed() {
    let question = json!({ "questions": [{ "question": "Which one?", "options": [{ "label": "A" }] }] });
    let (mut state, id, mut rx) = asks("PreToolUse", "AskUserQuestion", question);
    assert!(change(&mut state, &json!({ "do": "allow", "request": id })).is_err());
    assert!(change(&mut state, &json!({ "do": "answer", "request": id, "answers": {} })).is_err());
    change(&mut state, &json!({ "do": "answer", "request": id, "answers": { "Which one?": "A" } })).unwrap();
    let reply = rx.try_recv().unwrap();
    assert_eq!((reply.decision.as_str(), &reply.answers.unwrap()["Which one?"]), ("answer", &json!("A")));
}

#[test]
fn what_nubi_does_not_know_is_refused() {
    let mut state = Inner::default();
    for action in [json!({}), json!({ "do": "run", "text": "del *" }), json!({ "do": "tell", "key": "claude:gone", "text": "hi" }), json!("tell")] {
        assert!(change(&mut state, &action).is_err(), "{action}");
    }
}

#[test]
fn a_switch_that_is_off_refuses_the_action_anyway() {
    let off = PhoneCan { allow: false, start: false, rules: false, unlock: false, terminal: false };
    let on = PhoneCan { allow: true, start: true, rules: true, unlock: true, terminal: true };
    for action in ["allow", "start", "trust", "sync-save", "unlock", "enroll", "term-open", "term-type", "term-key"] {
        assert!(permitted(&off, action).is_err() && permitted(&on, action).is_ok(), "{action}");
        let mut state = Inner::default();
        state.settings.phone_can = off;
        assert!(change(&mut state, &json!({ "do": action })).unwrap_err().contains("turned off"), "{action}");
    }
    // Each switch is for its own action only.
    for (action, can) in [("allow", PhoneCan { allow: false, ..on }), ("start", PhoneCan { start: false, ..on }), ("sync-save", PhoneCan { rules: false, ..on }), ("unlock", PhoneCan { unlock: false, ..on }), ("term-open", PhoneCan { terminal: false, ..on })] {
        let refused: Vec<_> = ["allow", "start", "sync-save", "unlock", "term-open"].into_iter().filter(|action| permitted(&can, action).is_err()).collect();
        assert_eq!(refused, [action]);
    }
    // These have no switch.
    for action in ["tell", "untell", "deny", "answer", "chat", "lock", "unenroll"] {
        assert!(permitted(&off, action).is_ok(), "{action}");
    }
    assert_eq!(PhoneCan::default(), PhoneCan { unlock: false, terminal: false, ..on });
}

#[test]
fn a_switch_turned_off_in_the_middle_counts_at_once() {
    let (mut state, id, mut rx) = asks("PermissionRequest", "Bash", json!({ "command": "git push" }));
    state.settings.phone_can = PhoneCan { allow: true, start: true, rules: true, unlock: true, terminal: false };
    assert_eq!(agents(&state)["can"], json!({ "allow": true, "start": true, "terminal": false, "stop": true }), "what is not built is left out");
    state.settings.phone_can.allow = false;
    let view = agents(&state);
    assert_eq!((&view["can"]["allow"], view["agents"][0]["request"]["id"].as_u64()), (&json!(false), Some(id)), "the command still shows");
    assert!(change(&mut state, &json!({ "do": "allow", "request": id })).is_err());
    assert!(rx.try_recv().is_err(), "nothing was allowed");
    change(&mut state, &json!({ "do": "deny", "request": id })).unwrap();
    assert_eq!(rx.try_recv().unwrap().decision, "deny");
}

#[test]
fn what_it_did_is_named_before_the_request_is_gone() {
    let (state, id, _rx) = asks("PermissionRequest", "Bash", json!({ "command": "git push" }));
    let said = |action: Value| describe(&state, &action);
    assert_eq!(said(json!({ "do": "allow", "request": id })).as_deref(), Some("Allowed a command in website"));
    assert_eq!(said(json!({ "do": "tell", "key": "claude:one", "text": "secret words" })).as_deref(), Some("Sent a message to website"));
    assert!(said(json!({ "do": "allow", "request": id + 1 })).is_none() && said(json!({ "do": "run" })).is_none());
}

#[test]
fn only_today_is_kept() {
    let now = now_ms();
    let did = |ms: u64| Did { ms, text: ms.to_string() };
    let mut day = vec![did(now - 3 * 86_400_000)];
    day.extend((0..60).map(|_| did(now)));
    today(&mut day);
    assert!(day.len() == DAY_MAX && day.iter().all(|did| did.ms == now));
}

#[test]
fn when_a_phone_was_used_is_said_in_words() {
    let now = 100 * 86_400_000;
    let phone = |ago: u64, near: bool| Phone { id: "a".into(), name: "My iPhone".into(), seen_ms: now - ago * 60_000, near, push: None };
    assert_eq!(used(&phone(0, true), true, now), "Connected now, on your Wi-Fi");
    assert_eq!(used(&phone(2, true), false, now), "Used 2 minutes ago, on your Wi-Fi");
    assert_eq!(used(&phone(61, false), false, now), "Used 1 hour ago, over the internet");
    assert_eq!(used(&phone(3 * 1440, false), false, now), "Used 3 days ago, over the internet");
    assert_eq!(used(&Phone { seen_ms: 0, ..phone(0, false) }, false, now), "Not used lately");
}

#[test]
fn folders_keep_their_place_when_switched() {
    let known = [r"C:\Work\shop".to_string(), r"C:\Work\Blog".into()];
    let names_of = |allowed: &[String]| folder_rows(&known, allowed).iter().map(|row| format!("{} {}", row.name, row.on)).collect::<Vec<_>>();
    assert_eq!(names_of(&[]), ["Blog false", "shop false"]);
    // Written differently it is the same one; a folder that is gone can still be turned off.
    assert_eq!(names_of(&["c:/work/shop".into(), r"D:\gone".into()]), ["Blog false", "gone true", "shop true"]);
    let all: Vec<String> = ["a", "b", "c", "d"].map(|name| format!(r"C:\{name}")).into();
    assert_eq!([names(&[]), names(&all[..2]), names(&all[..3]), names(&all)], ["None yet", "a and b", "a, b and c", "a, b and 2 more"]);
}

#[test]
fn the_code_can_be_typed() {
    assert_eq!(typed("nubi:0a1b:ABCDEFGHJKLMNPQR:192.168.1.5:4711"), "ABCD EFGH JKLM NPQR");
    assert_eq!(typed(""), "");
}
