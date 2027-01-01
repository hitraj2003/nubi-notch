use super::*;
use crate::ui_test::{click, controls, focused_label, key, settle, tab_to};
use nubi_core::{protocol::HookMsg, settings::Settings};
use serde_json::json;

fn event(session: &str, event: &str, tool: Option<&str>, input: Option<serde_json::Value>) -> HookMsg {
    HookMsg {
        provider: if session == "docs" { "codex" } else { "claude" }.into(),
        session_id: session.into(),
        event: event.into(),
        tool_name: tool.map(Into::into),
        tool_input: input,
        cwd: Some(format!("C:\\work\\{session}")),
        ..Default::default()
    }
}

/// The whole window on made-up terminals: what they do, what they did, and an answer.
#[test]
fn every_terminal_reports_in_one_window() {
    let window = crate::ui_test::window(460, 640);
    let notch_ui = NotchWindow::new().unwrap();
    let (host, _events) = NativeHost::from_settings(Settings { reduce_motion: true, theme: "dark".into(), ..Default::default() });
    let notch = Notch::connect(&notch_ui, host.clone());
    let send = |message: HookMsg| with(&host, |state| { state.on_event(&message); });
    for (tool, input) in [
        ("Bash", json!({ "command": "npm install" })),
        ("Edit", json!({ "file_path": "src/basket.rs" })),
        ("Edit", json!({ "file_path": "src/login.rs" })),
        ("Bash", json!({ "command": "cargo build" })),
        ("Read", json!({ "file_path": "src/basket.rs" })),
    ] {
        send(HookMsg { failed: Some(false), ..event("shop", "PostToolUse", Some(tool), Some(input)) });
    }
    for _ in 0..2 {
        send(event("shop", "PreToolUse", Some("Bash"), Some(json!({ "command": "cargo test basket" }))));
    }
    send(event("docs", "UserPromptSubmit", None, None));
    for file in ["header.css", "menu.css"] {
        send(event("site", "PostToolUse", Some("Edit"), Some(json!({ "file_path": file }))));
    }
    send(HookMsg { tests: Some(true), failed: Some(false), ..event("site", "PostToolUse", Some("Bash"), Some(json!({ "command": "npm test" }))) });
    let said = "The header is now 48px high on every page.\n\n- The logo and menu line up\n- The search moved into the menu on phones\n- Old sizes are gone from the style sheet\n\nI checked the home, shop and contact pages in light and dark. The contact page had a wrong margin too, so I fixed that as well.\n\nNothing else changed.";
    send(HookMsg { message: Some(said.into()), ..event("site", "Stop", None, None) });
    send(event("notes", "SessionStart", None, None));
    for _ in 0..3 {
        send(event("login", "PreToolUse", Some("Bash"), Some(json!({ "command": "npm run build" }))));
        send(HookMsg { failed: Some(true), ..event("login", "PostToolUse", Some("Bash"), Some(json!({ "command": "npm run build" }))) });
    }
    send(event("login", "PreToolUse", Some("Edit"), Some(json!({ "file_path": "src/form.ts" }))));
    let quiet = |key: &str, minutes: u64| with(&host, |state| state.sessions.get_mut(key).unwrap().last_event_ms -= minutes * 60_000);
    quiet("codex:docs", 4);
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let ask = event("api", "PermissionRequest", Some("Bash"), Some(json!({ "command": "git push origin main" })));
    with(&host, |state| { state.on_event(&ask); state.add_pending(&ask, tx, 100_000) });

    with(&host, |state| for key in ["claude:shop", "claude:site", "codex:docs"] {
        state.sessions.get_mut(key).unwrap().action_target = Some(nubi_core::session_actions::Target { pid: 1, born: 1, provider: "claude".into() });
    });

    let ui = AgentsWindow::new().unwrap();
    let watch = Watch::connect(&ui, host.clone(), notch.clone(), notch_ui.as_weak());
    let show = || {
        watch.borrow_mut().tick(&ui);
        for _ in 0..4 { settle(&ui); }
    };
    ui.show().unwrap();
    show();
    let data = ui.global::<WatchData>();
    let row = |key: &str| data.get_rows().iter().find(|row| row.key == key).unwrap();
    let names = || data.get_rows().iter().map(|row| row.name.to_string()).collect::<Vec<_>>();
    // What it did, a line for each step.
    let steps = |key: &str| row(key).steps.iter().map(|step| step.text.to_string()).collect::<Vec<_>>();
    let save = |name: &str| {
        for (theme, dark) in [("dark", true), ("light", false)] {
            with(&host, |state| state.settings.theme = theme.into());
            show();
            ui.global::<Theme>().set_dark(dark);
            settle(&ui);
            let shot = ui.window().take_snapshot().unwrap();
            let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
            std::fs::create_dir_all(&folder).unwrap();
            image::save_buffer(folder.join(format!("watch-{name}-{theme}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
        }
    };
    save("list");
    window.set_size(slint::PhysicalSize::new(340, 480));
    save("small");
    window.set_size(slint::PhysicalSize::new(1000, 720));
    save("wide");
    window.set_size(slint::PhysicalSize::new(460, 640));
    show();

    // What it does now, and what it did before that, each once.
    assert_eq!(row("claude:shop").now, "Running cargo test basket");
    assert_eq!(steps("claude:shop"), ["Changed basket.rs and login.rs", "Ran cargo build"], "the last two; reading is no step");
    assert_eq!(row("claude:shop").report, "");
    // What it did.
    assert!(row("claude:site").report.starts_with("The header is now 48px high") && row("claude:site").now.is_empty());
    assert_eq!(row("claude:site").facts, "2 files changed, tests passed");
    assert_eq!(steps("claude:site"), ["Changed header.css and menu.css", "Ran the tests"]);
    assert_eq!(row("claude:site").steps.row_data(1).unwrap().result, "passed");
    assert_eq!(data.get_summary(), "1 needs you, 1 stuck, 2 working, 1 finished");
    // The one that asks is first, with its question inside its row. Then the one that is stuck, and why.
    assert_eq!(names()[..2], ["api", "login"]);
    let api = row("claude:api");
    assert_eq!((api.state.as_str(), api.now.as_str(), api.report.as_str(), api.requests.row_count()), ("Needs you", "", "", 1));
    assert_eq!(data.get_requests().row_count(), 0, "only a request of an unknown agent stands by itself");
    let login = row("claude:login");
    let failed = login.steps.iter().last().unwrap();
    assert_eq!((login.now.as_str(), login.state.as_str()), ("Editing form.ts", "May be stuck"));
    assert_eq!((failed.text.as_str(), failed.result.as_str(), failed.bad), ("Ran npm run build", "failed 3 times", true));
    assert_eq!(login.trouble, "", "its step says it already");
    assert_eq!((row("codex:docs").now.as_str(), row("codex:docs").lasts.as_str()), ("Thinking", "for 4 min"));
    assert_eq!(names().len(), 6, "each agent has one row");

    // Every control is named and in the window.
    for control in controls(&ui) {
        assert!(!control.label.is_empty() && control.at.x >= 0. && control.at.x + control.width <= 460., "{control:?}");
    }

    // Silence, a step that is over, and an error that goes.
    quiet("claude:shop", 16);
    with(&host, |state| { let shop = state.sessions.get_mut("claude:shop").unwrap(); shop.silent = true; shop.stuck = "16 min on one step".into(); });
    ui.global::<NotchData>().set_request_error("Nubi cannot see the window of this terminal".into());
    show();
    assert_eq!((row("claude:shop").now.as_str(), row("claude:shop").trouble.as_str()), ("Running cargo test basket", "Nothing has happened for 16 min"));
    save("stuck");
    with(&host, |state| { let shop = state.sessions.get_mut("claude:shop").unwrap(); shop.silent = false; shop.stuck.clear(); shop.last_event = "PostToolUse".into(); });
    watch.borrow_mut().error.as_mut().unwrap().1 -= Duration::from_secs(7);
    show();
    assert_eq!((row("claude:shop").now.as_str(), row("claude:shop").lasts.as_str(), row("claude:shop").trouble.as_str()), ("Thinking", "for 16 min", ""));
    assert_eq!(steps("claude:shop").last().unwrap(), "Ran cargo build");
    assert_eq!(ui.global::<NotchData>().get_request_error(), "");

    // Answered here, gone everywhere.
    let middle = |label: &str| {
        let (at, width, height) = tab_to(&ui, label);
        slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.)
    };
    click(&ui, middle("Allow"));
    assert!(rx.try_recv().is_ok());
    show();
    assert_eq!(row("claude:api").requests.row_count(), 0);
    assert_eq!(row("claude:api").now, "Running git push origin main");

    // Asking in the terminal: the sign blinks, unless animations are off.
    send(event("ask", "UserPromptSubmit", None, None));
    with(&host, |state| { let ask = state.sessions.get_mut("claude:ask").unwrap(); ask.state = "waiting".into(); ask.activity = "Which color?".into(); });
    show();
    assert!(data.get_asking() && data.get_lit());
    std::thread::sleep(Duration::from_millis(1100));
    settle(&ui);
    assert!(data.get_lit(), "steady with animations off");
    with(&host, |state| state.settings.reduce_motion = false);
    show();
    // Windows itself may have animations off, as on GitHub's machines.
    ui.global::<crate::Theme>().set_reduced(false);
    let mut seen = [false; 2];
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(50));
        settle(&ui);
        seen[usize::from(data.get_lit())] = true;
    }
    assert_eq!(seen, [true, true], "blinks");
    with(&host, |state| { state.settings.reduce_motion = true; state.sessions.remove("claude:ask"); });
    show();
    assert!(!data.get_asking() && data.get_lit());

    // A click on a row opens it, with its whole story. It stays until it is closed.
    // Tall enough for every row, so Tab reaches all of them.
    window.set_size(slint::PhysicalSize::new(460, 1400));
    show();
    // On the line of the name: the row is under its own buttons and text box.
    let turn = |label: &str| {
        let (at, ..) = tab_to(&ui, label);
        click(&ui, slint::LogicalPosition::new(at.x + 30., at.y + 20.));
        show();
    };
    // A closed row has the box and the way to its terminal.
    assert!(data.get_rows().iter().all(|row| !row.open));
    let count = |label: &str| controls(&ui).iter().filter(|control| control.label == label).count();
    assert_eq!(count("Open terminal"), names().len());
    assert_eq!((count("Message to shop"), count("Message to site"), count("Message to notes")), (1, 1, 0));
    // Its order holds while the keyboard is in a box, before the first letter too.
    tab_to(&ui, "Message to site");
    assert_eq!(data.get_typing(), "claude:site");
    let before = names();
    send(event("early", "UserPromptSubmit", None, None));
    show();
    assert_eq!((names()[..before.len()].to_vec(), focused_label(&ui)), (before, "Message to site".into()));
    with(&host, |state| { state.sessions.remove("claude:early"); });
    show();
    assert!(!row("claude:shop").open);
    turn("Open the story of shop");
    assert!(row("claude:shop").open);
    assert_eq!(steps("claude:shop"), ["Ran npm install", "Changed basket.rs and login.rs", "Ran cargo build"], "open, it tells everything");
    assert_ne!(focused_label(&ui), "Message to shop", "looking at a working agent does not take the keyboard");
    tab_to(&ui, "Message to shop");
    for text in ["Then write a note", "\n", "half a"] { key(&ui, text); }
    show();
    let queue = || with(&host, |state| state.sessions["claude:shop"].queue.iter().map(|task| task.text.clone()).collect::<Vec<_>>());
    assert_eq!(queue(), ["Then write a note"]);
    assert_eq!(row("claude:shop").more, "1 task next");
    turn("Open the story of site");
    assert_eq!(focused_label(&ui), "Message to site", "a free agent waits for words");
    assert!(row("claude:shop").open && row("claude:site").open, "each has its own box");
    assert_eq!(watch.borrow().drafts["claude:shop"], "half a");
    let before = names();
    send(event("late", "UserPromptSubmit", None, None));
    send(event("shop", "Stop", None, None));
    show();
    assert_eq!(names()[..before.len()], before[..], "no box moves");
    save("reply");
    for name in ["shop", "site"] {
        turn(&format!("Close the story of {name}"));
    }
    assert!(!row("claude:shop").open && !row("claude:site").open);
    // Words that were not sent outlive the closed row, and keep the window.
    assert_eq!(watch.borrow().drafts["claude:shop"], "half a");
    assert!(watch.borrow().writing());
    turn("Open the story of shop");
    tab_to(&ui, "Message to shop");
    key(&ui, "\n");
    show();
    assert_eq!(queue(), ["Then write a note", "half a"]);
    assert!(!watch.borrow().writing());
    turn("Close the story of shop");
    assert!(!row("claude:shop").open);

    // The order stays while the pointer is over the list.
    let before = names();
    data.set_listing(true);
    send(event("site", "UserPromptSubmit", None, None));
    send(event("new", "UserPromptSubmit", None, None));
    show();
    assert_eq!(names()[..before.len()], before[..]);
    data.set_listing(false);
    show();
    assert_ne!(names()[..before.len()], before[..]);

    with(&host, |state| state.sessions.clear());
    show();
    assert!(data.get_rows().row_count() == 0 && data.get_summary().is_empty());
    save("empty");
    ui.hide().unwrap();
}
