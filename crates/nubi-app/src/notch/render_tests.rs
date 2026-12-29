//! Renders every agent surface to target/native/redesign, laid out by the real `view` pass.
use super::*;
use std::cell::Cell;
use crate::ui_test::{click, settle, tab_to};
use nubi_core::{protocol::HookMsg, settings::Settings, state::{Usage, Window}};
use slint::platform::software_renderer::MinimalSoftwareWindow;

#[path = "notice_tests.rs"]
mod notice_tests;

struct Stage {
    ui: NotchWindow,
    notch: Rc<RefCell<Notch>>,
    host: NativeHost,
}

fn event(provider: &str, id: &str, event: &str, tool: &str, input: serde_json::Value) -> HookMsg {
    HookMsg {
        provider: provider.into(),
        session_id: id.into(),
        cwd: Some(format!("C:\\work\\{id}")),
        event: event.into(),
        tool_name: Some(tool.into()),
        tool_input: Some(input),
        ..Default::default()
    }
}

fn bash(command: &str) -> HookMsg {
    nubi_core::protocol::build_msg("claude", &serde_json::json!({
        "hook_event_name": "PermissionRequest", "session_id": "billing-api", "cwd": "C:\\work\\billing-api",
        "tool_name": "Bash", "tool_input": {"command": command},
        "permission_suggestions": [{"type": "addRules", "behavior": "allow", "destination": "localSettings",
            "rules": [{"toolName": "Bash", "ruleContent": "npm test"}]}]
    }), vec![]).unwrap()
}

fn question(multi: bool) -> HookMsg {
    event("claude", "billing-api", "PreToolUse", "AskUserQuestion", serde_json::json!({"questions": [
        {"header": "Database", "question": if multi { "Which databases should the new service support in its first release, before the migration starts?" } else { "Which database should the new service use?" }, "multiSelect": multi, "options": [
            {"label": "Postgres", "description": "Already runs in production"},
            {"label": "SQLite", "description": "One file, no server. Fits a single writer and small data, and needs no extra deployment."},
            {"label": "Keep the JSON files"}]},
        {"question": "And the port?", "options": []}
    ]}))
}

fn stage(window: &Rc<MinimalSoftwareWindow>, edge: &str, theme: &str, mode: &str) -> Stage {
    let (host, _) = NativeHost::from_settings(Settings {
        edge: edge.into(),
        notch_theme: theme.into(),
        questions_mode: mode.into(),
        follow_quiet_time: false,
        reduce_motion: true,
        notifications_inside_notch: true,
        ..Default::default()
    });
    let stamp = now_ms();
    with(&host, |state| {
        state.on_event(&event("claude", "nubi", "PreToolUse", "Edit", serde_json::json!({"file_path": "C:\\work\\nubi\\src\\state.rs"})));
        state.on_event(&event("codex", "web-shop", "PreToolUse", "shell", serde_json::json!({"command": "npm test -- --watch=false"})));
        state.on_event(&event("claude", "billing-api", "PermissionRequest", "Bash", serde_json::json!({"command": "git push origin main"})));
        state.on_event(&event("claude", "a-documentation-site-with-a-long-name", "SessionStart", "", serde_json::json!({})));
        for (key, tokens, ago) in [("claude:nubi", 48_000, 4), ("codex:web-shop", 112_000, 31), ("claude:billing-api", 9_000, 65), ("claude:a-documentation-site-with-a-long-name", 0, 7300)] {
            let session = state.sessions.get_mut(key).unwrap();
            session.context_tokens = Some(tokens);
            session.last_event_ms = stamp - ago * 1000;
        }
        state.sessions.get_mut("codex:web-shop").unwrap().subagents = 3;
        for (provider, five, week) in [("claude", 42.4, 68.), ("codex", 7., 91.)] {
            let at = |minutes: i64| Some((stamp / 1000) as i64 + minutes * 60);
            state.usage.insert(provider.into(), Usage {
                provider: provider.into(), status: "ok".into(), fetched_ms: Some(stamp), message: None,
                windows: vec![
                    Window { id: "5h".into(), label: "5h".into(), used_percent: five, resets_at: at(134) },
                    Window { id: "7d".into(), label: "7d".into(), used_percent: week, resets_at: at(4400) },
                ],
            });
        }
    });
    let ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&ui, host.clone());
    let size = if edge == "left" || edge == "right" { (420, 860) } else { (720, 700) };
    window.set_size(slint::PhysicalSize::new(size.0, size.1));
    ui.set_ready(true);
    ui.show().unwrap();
    Stage { ui, notch, host }
}

impl Stage {
    fn ask(&self, message: &HookMsg) -> tokio::sync::oneshot::Receiver<Reply> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        with(&self.host, |state| state.add_pending(message, tx, 100_000));
        self.notch.borrow_mut().update(&self.ui);
        rx
    }
    /// Two passes: rows measure their wrapped text in the first.
    fn layout(&self, open: bool) -> (i32, [f64; 4]) {
        self.notch.borrow_mut().hovering = open;
        self.notch.borrow_mut().clicked = open;
        self.notch.borrow_mut().popup = None;
        let mut motion = crate::motion::Motion::new();
        let mut result = (0, [0.; 4]);
        for _ in 0..3 {
            self.notch.borrow_mut().update(&self.ui);
            result = self.notch.borrow_mut().view(&self.ui);
            motion.target(result.0, result.1, true);
            motion.draw(&self.ui);
            settle(&self.ui);
        }
        result
    }
    /// Cropped to the notch, over a flat desktop colour.
    fn save(&self, name: &str) {
        let shot = self.ui.window().take_snapshot().unwrap();
        let (width, height) = (shot.width(), shot.height());
        let pixels = shot.as_bytes();
        let alpha = |x: u32, y: u32| pixels[((y * width + x) * 4 + 3) as usize];
        let columns: Vec<_> = (0..width).filter(|x| (0..height).any(|y| alpha(*x, y) > 0)).collect();
        let rows: Vec<_> = (0..height).filter(|y| (0..width).any(|x| alpha(x, *y) > 0)).collect();
        let (left, right) = (columns[0].saturating_sub(12), (columns[columns.len() - 1] + 13).min(width));
        let (top, bottom) = (rows[0].saturating_sub(12), (rows[rows.len() - 1] + 13).min(height));
        let desktop = if self.ui.global::<Theme>().get_dark() { 74 } else { 160 };
        let image = image::RgbImage::from_fn(right - left, bottom - top, |x, y| {
            let at = (((y + top) * width + x + left) * 4) as usize;
            let mix = |c: u8| c.saturating_add((u16::from(255 - pixels[at + 3]) * desktop / 255) as u8);
            image::Rgb([mix(pixels[at]), mix(pixels[at + 1]), mix(pixels[at + 2])])
        });
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
        std::fs::create_dir_all(&folder).unwrap();
        image.save(folder.join(format!("{name}.png"))).unwrap();
    }
    /// At rest, folded, with today's time, with a timer, with a limit running out.
    fn closed_states(&self, name: &dyn Fn(&str) -> String) {
        let tools = self.ui.global::<crate::ToolsData>();
        let set = |change: &dyn Fn(&mut Inner)| with(&self.host, |state| change(state));
        set(&|state| {
            state.usage.get_mut("codex").unwrap().windows = vec![Window { id: "5h".into(), label: "5h".into(), used_percent: 7., resets_at: None }];
            state.settings.providers = "both".into();
        });
        assert_eq!(self.layout(false).0, 1);
        self.save(&name("closed-rest"));
        let width = self.ui.get_compact_width();
        set(&|state| state.usage.get_mut("codex").unwrap().windows[0].used_percent = 11.);
        self.layout(false);
        assert_eq!(self.ui.get_compact_width(), width, "one more digit must not move the closed notch");
        tools.set_clock_active(true);
        tools.set_clock_progress(0.4);
        tools.set_compact_clock("14:59".into());
        self.layout(false);
        self.save(&name("closed-timer"));
        tools.set_clock_active(false);
        set(&|state| {
            state.usage.get_mut("codex").unwrap().windows = vec![Window { id: "5h".into(), label: "5h".into(), used_percent: 100., resets_at: Some((now_ms() / 1000) as i64 + 3600) }];
            state.usage.get_mut("claude").unwrap().windows[0].used_percent = 86.;
        });
        self.layout(false);
        self.save(&name("closed-low"));
        self.ui.set_tab(2);
        self.layout(true);
        self.save(&name("usage-low"));
        set(&|state| state.settings.notch_on_hover = true);
        self.notch.borrow_mut().fold_since = Instant::now() - Duration::from_secs(1);
        assert_eq!(self.layout(false).0, 0);
        self.save(&name("folded"));
        set(&|state| state.settings.notch_on_hover = false);
    }
    fn toast(&self, title: &str, body: &str, kind: &str, session: Option<&str>) {
        let mut notch = self.notch.borrow_mut();
        notch.alert = None;
        notch.alert_gap = None;
        notch.alerts.push_back(Alert {
            ts: 0, provider: "claude".into(), kind: kind.into(), title: title.into(), body: body.into(),
            session_key: session.map(Into::into), queued: false,
        });
    }
}

const LONG: &str = "docker run --rm -v \"$PWD:/src\" -w /src node:22 bash -lc 'npm ci --no-audit && npm run build -- --mode production && npx playwright test --reporter=line --project=chromium && tar -czf release.tgz dist'";

// One test per edge, so they draw side by side.
#[test]
fn agent_surfaces_render_top() { agent_surfaces("top"); }
#[test]
fn agent_surfaces_render_right() { agent_surfaces("right"); }
#[test]
fn agent_surfaces_render_bottom() { agent_surfaces("bottom"); }
#[test]
fn agent_surfaces_render_left() { agent_surfaces("left"); }
fn agent_surfaces(edge: &str) {
    let window = crate::ui_test::window(720, 700);
    for theme in ["dark", "light"] {
        let name = |state: &str| format!("agents-{edge}-{theme}-{state}");
        let stage_of = |mode| stage(&window, edge, theme, mode);
        let stage = stage_of("system");
        for (tab, state) in [(1, "sessions"), (2, "usage")] {
            stage.ui.set_tab(tab);
            assert_eq!(stage.layout(true).0, 3);
            stage.save(&name(state));
        }
        stage.ui.set_tab(1);
        with(&stage.host, |state| state.sessions.get_mut("claude:nubi").unwrap().action_error = Some("Nubi cannot find this agent's process. Open its terminal and close it there.".into()));
        stage.layout(true);
        stage.save(&name("sessions-error"));
        stage.ui.global::<NotchData>().invoke_session_menu("claude:nubi".into());
        stage.layout(true);
        stage.save(&name("menu"));
        stage.ui.set_confirmation(1);
        stage.layout(true);
        stage.save(&name("menu-confirm"));
        stage.ui.set_menu_key("".into());
        with(&stage.host, |state| {
            let usage = state.usage.get_mut("codex").unwrap();
            usage.windows.clear();
            usage.status = "needs_auth".into();
            state.usage.get_mut("claude").unwrap().fetched_ms = Some(now_ms() - 40 * 60_000);
        });
        stage.ui.set_tab(2);
        stage.layout(true);
        stage.save(&name("usage-message"));
        with(&stage.host, |state| state.settings.providers = "claude".into());
        stage.layout(true);
        stage.save(&name("usage-one"));
        with(&stage.host, |state| state.settings.providers = "both".into());
        with(&stage.host, |state| state.sessions.clear());
        stage.ui.set_tab(1);
        stage.layout(true);
        stage.save(&name("no-sessions"));
        with(&stage.host, |state| state.settings.notch_on_hover = false);
        assert_eq!(stage.layout(false).0, 1);
        stage.save(&name("closed"));
        stage.closed_states(&name);
        for (state, title, body, kind) in [
            ("toast-short", "Done", "Build passed", "done"),
            ("toast-long", "Needs you", "The migration touches the orders table. Should it run now or wait for the nightly window?", "question"),
            ("toast-cut", "Usage", &"A long summary of everything the agent changed in this session. ".repeat(4), "info"),
        ] {
            stage.toast(title, body, kind, None);
            assert_eq!(stage.layout(false).0, 2);
            stage.save(&name(state));
        }
        for (state, event_name, tool, input) in [
            ("toast-done", "Stop", "", serde_json::json!({})),
            ("toast-asks", "PermissionRequest", "Bash", serde_json::json!({"command": "git push origin main"})),
        ] {
            let message = HookMsg { message: Some("All 31 tests pass.".into()), ..event("claude", "billing-api", event_name, tool, input) };
            let alert = with(&stage.host, |state| state.on_event(&message)).unwrap();
            stage.toast(&alert.title, &alert.body, &alert.kind, alert.session_key.as_deref());
            assert_eq!(stage.layout(false).0, 2);
            stage.save(&name(state));
        }
        stage.ui.hide().unwrap();
        for (state, mode, message) in [
            ("allow", "system", bash("npm test")),
            ("allow-full", "full", bash("git push origin main --force-with-lease")),
            ("allow-long", "system", bash(LONG)),
            ("allow-huge", "system", bash(&LONG.repeat(6))),
            ("question", "system", question(false)),
            ("question-multi", "full", question(true)),
        ] {
            let stage = stage_of(mode);
            let _rx = stage.ask(&message);
            stage.ui.set_tab(1);
            stage.layout(true);
            stage.save(&name(state));
            if state == "allow-full" {
                let id = with(&stage.host, |state| *state.pending.keys().next().unwrap());
                stage.ui.global::<NotchData>().set_always_confirm(id.to_string().into());
                stage.layout(true);
                stage.save(&name("always"));
                let colors = stage.ui.global::<Theme>();
                colors.set_high_contrast(true);
                colors.set_contrast_bg(slint::Color::from_rgb_u8(0, 0, 0));
                colors.set_contrast_fg(slint::Color::from_rgb_u8(255, 255, 255));
                colors.set_contrast_accent(slint::Color::from_rgb_u8(26, 235, 255));
                colors.set_contrast_accent_ink(slint::Color::from_rgb_u8(0, 0, 0));
                settle(&stage.ui);
                stage.save(&name("contrast"));
            }
            if state == "allow" {
                tab_to(&stage.ui, "Copy");
                settle(&stage.ui);
                std::thread::sleep(Duration::from_millis(500));
                settle(&stage.ui);
                stage.save(&name("hint"));
                stage.ui.invoke_focus_requests();
                let _second = stage.ask(&HookMsg { provider: "codex".into(), ..bash("cargo test --offline") });
                let (tx, _) = tokio::sync::oneshot::channel();
                let id = with(&stage.host, |state| state.add_pending(&question(false), tx, 100_000));
                stage.host.remove_pending(id, true);
                stage.layout(true);
                stage.save(&name("stack"));
                with(&stage.host, |state| state.settings.notch_on_hover = false);
                stage.layout(false);
                stage.save(&name("closed-waiting"));
            }
            stage.ui.hide().unwrap();
        }
    }
}

/// "Less click": each common action answers the first click, in both question modes and on both kinds of edge.
#[test]
fn common_actions_take_one_click_where_they_are_seen() {
    let window = crate::ui_test::window(720, 700);
    for edge in ["top", "right"] {
        for mode in ["system", "full"] {
            for (label, expected) in [("Allow", "allow"), ("Deny", "deny"), ("Open terminal", "jump")] {
                let stage = stage(&window, edge, "dark", mode);
                let mut rx = stage.ask(&bash("npm test"));
                stage.layout(true);
                let jumps = Rc::new(RefCell::new(Vec::new()));
                let seen = jumps.clone();
                stage.ui.global::<NotchData>().on_terminal(move |key| seen.borrow_mut().push(key.to_string()));
                let (at, width, height) = tab_to(&stage.ui, label);
                stage.ui.invoke_focus_requests();
                click(&stage.ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
                if expected == "jump" {
                    assert_eq!(*jumps.borrow(), ["claude:billing-api"], "{edge}, {mode}");
                    assert!(rx.try_recv().is_err(), "a jump leaves the request open");
                } else {
                    assert_eq!(rx.try_recv().unwrap().decision, expected, "{edge}, {mode}");
                }
                stage.ui.hide().unwrap();
            }
        }
    }
}

#[test]
fn a_toast_hugs_its_text_and_one_click_jumps_to_its_session() {
    let window = crate::ui_test::window(720, 700);
    for edge in ["top", "right"] {
        let stage = stage(&window, edge, "dark", "system");
        let jumps = Rc::new(RefCell::new(Vec::new()));
        let seen = jumps.clone();
        stage.ui.global::<NotchData>().on_terminal(move |key| seen.borrow_mut().push(key.to_string()));
        stage.toast("Needs you", "The migration touches the orders table. Should it run now or later?", "question", Some("claude:nubi"));
        let (view, _) = stage.layout(false);
        assert_eq!(view, 2);
        let fit = stage.ui.get_toast_room().min(stage.ui.get_notice_width() - 80.);
        stage.ui.set_toast_probe(fit - 2.);
        assert!(stage.ui.get_toast_probe_height() > stage.ui.get_toast_wrap_height(), "{edge}: narrower must add a line");
        let middle = if edge == "top" { slint::LogicalPosition::new(360., 20.) } else { slint::LogicalPosition::new(400., 430.) };
        click(&stage.ui, middle);
        assert_eq!(*jumps.borrow(), ["claude:nubi"], "{edge}");
        stage.ui.hide().unwrap();
    }
}

#[test]
fn a_second_click_never_answers_the_next_request() {
    // Time moves only by hand, so a busy machine cannot change what a fast pair of clicks is.
    let clock = Rc::new(Cell::new(Duration::from_secs(10)));
    let window = crate::ui_test::window_at(720, 700, Some(clock.clone()));
    let stage = stage(&window, "top", "dark", "system");
    let pass = |ms| {
        clock.set(clock.get() + Duration::from_millis(ms));
        settle(&stage.ui);
    };
    let mut first = stage.ask(&bash("npm test"));
    std::thread::sleep(Duration::from_millis(3)); // Requests are in the order of their real time.
    // The same kind of command, so that its buttons take the place of the first one's.
    let mut second = stage.ask(&bash("npm run build"));
    stage.layout(true);
    let (at, width, height) = tab_to(&stage.ui, "Allow");
    stage.ui.invoke_focus_requests();
    let allow = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
    pass(1000);
    click(&stage.ui, allow);
    assert_eq!(first.try_recv().unwrap().decision, "allow");
    stage.layout(true);
    // The second half of a double click, exactly on the button of the next request.
    let (at, width, height) = tab_to(&stage.ui, "Allow");
    stage.ui.invoke_focus_requests();
    let allow = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
    pass(200);
    click(&stage.ui, allow);
    assert!(second.try_recv().is_err(), "a double click must not reach the next request");
    pass(1000);
    click(&stage.ui, allow);
    assert_eq!(second.try_recv().unwrap().decision, "allow", "a click of its own answers it");
    stage.ui.hide().unwrap();
}

#[test]
fn a_request_waits_for_typing_and_escape_closes_the_notch() {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, "top", "dark", "system");
    let tools = stage.ui.global::<crate::ToolsData>();
    stage.ui.set_tab(6);
    assert_eq!(stage.layout(true).0, 3);
    tools.set_editing(true);
    let _rx = stage.ask(&bash("npm test"));
    assert_eq!(stage.ui.get_tab(), 6, "a request must not take the note away");
    assert_eq!(stage.ui.global::<NotchData>().get_pending_count(), 1, "the Sessions tab still says so");
    tools.set_editing(false);
    stage.notch.borrow_mut().update(&stage.ui);
    assert_eq!(stage.ui.get_tab(), 1);
    assert_eq!(stage.layout(true).0, 3);
    stage.ui.invoke_focus_requests();
    crate::ui_test::key(&stage.ui, slint::platform::Key::Escape);
    assert!(!stage.notch.borrow().hovering);
    assert_eq!(stage.notch.borrow_mut().view(&stage.ui).0, 1);
    assert_eq!(with(&stage.host, |state| state.pending.len()), 1, "Escape answers nothing");
    stage.ui.hide().unwrap();
}

#[test]
fn a_toast_stays_under_the_pointer_and_leaves_after_it() {
    let window = crate::ui_test::window(720, 700);
    for opens_on_hover in [true, false] {
        let stage = stage(&window, "top", "dark", "system");
        // "Shrink when not in use" off means the notch opens on hover.
        with(&stage.host, |state| state.settings.notch_on_hover = !opens_on_hover);
        stage.toast("Task complete", "nubi", "done", Some("claude:nubi"));
        assert_eq!(stage.layout(false).0, 2);
        let late = Instant::now() - Duration::from_secs(5);
        let mut notch = stage.notch.borrow_mut();
        notch.pointer(true, &stage.ui);
        notch.alert.as_mut().unwrap().1 = late;
        assert_eq!(notch.view(&stage.ui).0, 2, "opens_on_hover={opens_on_hover}");
        notch.pointer(false, &stage.ui);
        assert_ne!(notch.view(&stage.ui).0, 2);
        assert!(notch.alert.is_none());
        drop(notch);
        stage.ui.hide().unwrap();
    }
}

#[test]
fn a_command_is_whole_or_says_how_much_is_hidden() {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, "top", "dark", "system");
    let _rx = stage.ask(&bash(&LONG.repeat(6)));
    stage.layout(true);
    let cut = stage.ui.get_requests_content_height();
    let (at, width, height) = {
        let mut found = None;
        for _ in 0..40 {
            crate::ui_test::key(&stage.ui, slint::platform::Key::Tab);
            let label = crate::ui_test::focused_label(&stage.ui);
            if label.starts_with("Show all ") {
                found = Some(tab_to(&stage.ui, &label));
                break;
            }
        }
        found.expect("a cut command offers the rest")
    };
    click(&stage.ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
    stage.layout(true);
    assert!(stage.ui.get_requests_content_height() > cut + 50.);
    stage.ui.hide().unwrap();
}

/// Owner: "that's what seamless is". Whatever is clicked stays under a pointer that does not move: another tab with
/// another size, or a switch that adds or removes something, must not slide away or close the notch.
fn nothing_moves_from_under_the_pointer(edge: &str) {
    use crate::ui_test::{controls, focused_control};
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, edge, "dark", "answer");
    // Room for the tallest pane below the closed notch: without it, a pane has to move up to fit.
    if matches!(edge, "left" | "right") { window.set_size(slint::PhysicalSize::new(420, 1500)); }
    let ui = &stage.ui;
    let media = ui.global::<crate::MediaData>();
    media.set_active(true);
    media.set_title("Midnight City".into());
    media.set_artist("M83".into());
    // One motion for the whole test: on a side edge it remembers where the top of the notch is.
    let motion = std::cell::RefCell::new(crate::motion::Motion::new());
    let layout = || {
        for _ in 0..3 {
            stage.notch.borrow_mut().hovering = true;
            stage.notch.borrow_mut().clicked = true;
            stage.notch.borrow_mut().update(ui);
            let (mode, target) = stage.notch.borrow_mut().view(ui);
            motion.borrow_mut().target(mode, target, true);
            motion.borrow().draw(ui);
            settle(ui);
        }
    };
    let open = |tab: i32| {
        ui.set_tab(tab);
        ui.invoke_tab_selected(tab);
        layout();
    };
    let tabs = [("Controls", 4), ("Music", 5), ("Tools", 6), ("Sessions", 1), ("Usage", 2)];
    let mut moved = Vec::new();
    let mut tried = 0;
    for (from, tab) in tabs {
        open(tab);
        for control in controls(ui) {
            // Words of Tools have a test of their own; a refresh would use the network.
            let other = tabs.iter().any(|(name, _)| *name == control.label && *name != from);
            if !other && !control.checkable || tab == 6 && !other || control.label.starts_with("Refresh") {
                continue;
            }
            open(tab);
            let point = control.middle();
            click(ui, point);
            layout();
            tried += 1;
            match focused_control(ui) {
                // "Working" becomes "Working for 1 min" while the test runs.
                Some(now) if now.label.split(" for ").next() == control.label.split(" for ").next() && now.holds(point) => {}
                now => moved.push(format!("{from}: {:?} was at {point:?}, now {:?}", control.label, now.map(|now| (now.label, now.at, now.width)))),
            }
            // Back to how it was, with the same pointer.
            if !other {
                click(ui, point);
                layout();
            }
        }
    }
    // The files open beside their button, never between it and the pointer.
    finished(&stage, SAID);
    open(1);
    ui.global::<NotchData>().invoke_open_session("claude:billing-api".into());
    layout();
    let button = controls(ui).into_iter().find(|control| control.label == "Show files").expect("a finished agent shows its files");
    click(ui, button.middle());
    layout();
    let now = focused_control(ui).expect("the button keeps the keyboard");
    assert!(now.label == "Hide files" && now.holds(button.middle()), "{edge}: {:?} at {:?} was at {:?}", now.label, now.at, button.at);
    ui.hide().unwrap();
    assert!(tried >= 30, "only {tried} controls were tried");
    assert!(moved.is_empty(), "{edge}: {} of {tried} moved away\n{}", moved.len(), moved.join("\n"));
}
#[test]
fn still_pointer_top() {
    nothing_moves_from_under_the_pointer("top");
}
#[test]
fn still_pointer_bottom() {
    nothing_moves_from_under_the_pointer("bottom");
}
#[test]
fn still_pointer_left() {
    nothing_moves_from_under_the_pointer("left");
}
#[test]
fn still_pointer_right() {
    nothing_moves_from_under_the_pointer("right");
}

const SAID: &str = "## Done\n\nThe checkout now keeps the **cart** when a payment fails.\n\n- `cart.rs` saves before the call\n- `pay.rs` restores it after an error\n\nShould I also add a retry button?";

/// billing-api finished a turn. The other sessions go on.
fn finished(stage: &Stage, said: &str) {
    with(&stage.host, |state| {
        let key = "claude:billing-api";
        let mut message = event("claude", "billing-api", "UserPromptSubmit", "", serde_json::json!({}));
        state.on_event(&message);
        for file in ["src\\cart.rs", "src\\pay.rs", "tests\\checkout_keeps_the_cart_when_a_payment_fails.rs"] {
            state.on_event(&HookMsg { failed: Some(false), ..event("claude", "billing-api", "PostToolUse", "Edit", serde_json::json!({"file_path": format!("C:\\work\\billing-api\\{file}")})) });
        }
        state.on_event(&HookMsg { failed: Some(false), tests: Some(true), ..event("claude", "billing-api", "PostToolUse", "Bash", serde_json::json!({"command": "cargo test"})) });
        let session = state.sessions.get_mut(key).unwrap();
        session.turn.started_ms -= 12 * 60_000;
        // Never typed to: the queue is only driven by the background worker.
        session.action_target = Some(nubi_core::session_actions::Target { pid: 1, born: 1, provider: "claude".into() });
        message.event = "Stop".into();
        message.message = Some(said.into());
        state.on_event(&message);
    });
}
impl Stage {
    fn open_session(&self, key: &str) {
        self.ui.global::<NotchData>().invoke_open_session(key.into());
        self.layout(true);
    }
    fn press(&self, label: &str) {
        let (at, width, height) = tab_to(&self.ui, label);
        click(&self.ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
        self.layout(true);
    }
    fn write(&self, text: &str) {
        for letter in text.chars() {
            crate::ui_test::key(&self.ui, letter);
        }
        self.layout(true);
    }
    fn queue(&self) -> Vec<String> {
        with(&self.host, |state| state.sessions["claude:billing-api"].queue.iter().map(|task| task.text.clone()).collect())
    }
}

fn session_states(edge: &str, theme: &str) {
    let window = crate::ui_test::window(720, 700);
    let name = |state: &str| format!("work-{edge}-{theme}-{state}");
    let stage = stage(&window, edge, theme, "system");
    finished(&stage, SAID);
    stage.ui.set_tab(1);
    stage.layout(true);
    stage.save(&name("list"));
    stage.open_session("claude:billing-api");
    stage.save(&name("finished"));
    stage.press("Show files");
    stage.save(&name("files"));
    stage.press("Hide files");
    let tell = |text: &str| with(&stage.host, |state| state.tell("claude:billing-api", text)).unwrap();
    tell("Yes, add the retry button and a test for it");
    tell("/compact");
    with(&stage.host, |state| state.sessions.get_mut("claude:billing-api").unwrap().queue[0].now = false);
    stage.layout(true);
    stage.save(&name("paused"));
    with(&stage.host, |state| state.sessions.get_mut("claude:billing-api").unwrap().action_error = Some("Nubi could not type into this terminal. Open it and type there.".into()));
    stage.layout(true);
    stage.save(&name("error"));
    let long = "This is a long answer about what changed and why it had to change that way. ".repeat(14);
    with(&stage.host, |state| {
        let session = state.sessions.get_mut("claude:billing-api").unwrap();
        (session.queue, session.action_error) = (vec![], None);
        session.done.as_mut().unwrap().message = long;
    });
    stage.layout(true);
    stage.save(&name("long"));
    stage.press("Show all");
    stage.save(&name("long-open"));
    // Working, without a process Nubi can type into.
    stage.open_session("codex:web-shop");
    stage.save(&name("working"));
    with(&stage.host, |state| {
        for _ in 0..3 {
            state.on_event(&HookMsg { failed: Some(true), ..event("codex", "web-shop", "PostToolUse", "shell", serde_json::json!({"command": "npm test -- --watch=false"})) });
        }
        state.on_event(&HookMsg { message: Some("rate_limit".into()), ..event("claude", "nubi", "StopFailure", "", serde_json::json!({})) });
    });
    stage.open_session("codex:web-shop");
    stage.save(&name("stuck"));
    let away = with(&stage.host, |state| {
        state.away = state.away(now_ms() - 95 * 60_000, now_ms());
        state.away.clone()
    });
    assert!(away.is_some());
    stage.layout(true);
    assert_eq!(stage.ui.get_tab(), 1, "coming back opens the card");
    stage.layout(true);
    stage.save(&name("away"));
    let _rx = stage.ask(&bash("npm test"));
    stage.layout(true);
    stage.save(&name("away-and-request"));
    with(&stage.host, |state| {
        // A calm start, a pause, then a lot in the last hour.
        let mut before = state.usage["claude"].windows.clone();
        for (used, minutes) in [(4., 150), (9., 120), (10., 60), (24.4, 30)] {
            before[0].used_percent = used;
            state.pace.note("claude", &before, now_ms() - minutes * 60_000);
        }
    });
    stage.ui.set_tab(2);
    stage.layout(true);
    stage.save(&name("forecast"));
    for (kind, body) in [("done", None), ("stuck", Some("Failed 3 times: npm test -- --watch=false")), ("stopped", Some("Stopped: the usage limit is reached")), ("limit", Some("At this pace it is used up at 4:10 PM, 50 min before it resets."))] {
        let alert = nubi_core::state::Alert { ts: 0, provider: "claude".into(), kind: kind.into(), title: String::new(), body: body.unwrap_or("").into(), session_key: (kind != "limit").then(|| "claude:billing-api".into()), queued: false };
        stage.toast(&alert.title, &alert.body, kind, alert.session_key.as_deref());
        assert_eq!(stage.layout(false).0, 2);
        stage.save(&name(&format!("toast-{kind}")));
    }
    stage.ui.hide().unwrap();
}
#[test]
fn the_session_view_renders_top() {
    session_states("top", "dark");
}
#[test]
fn the_session_view_renders_top_light() {
    session_states("top", "light");
}
#[test]
fn the_session_view_renders_right() {
    session_states("right", "dark");
}
#[test]
fn the_session_view_renders_bottom() {
    session_states("bottom", "dark");
}
#[test]
fn the_session_view_renders_left_light() {
    session_states("left", "light");
}

/// From a finished agent to a sent reply: one click, words, Enter.
#[test]
fn a_reply_takes_one_click_and_enter() {
    use slint::platform::{Key, WindowEvent};
    let window = crate::ui_test::window(720, 700);
    for edge in ["top", "right"] {
        let stage = stage(&window, edge, "dark", "system");
        let data = stage.ui.global::<NotchData>();
        finished(&stage, "All done.");
        stage.ui.set_tab(1);
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}: the agent with news is on show by itself");
        let (at, width, height) = tab_to(&stage.ui, "Message to billing-api");
        stage.ui.invoke_focus_requests();
        settle(&stage.ui);
        assert!(!data.get_input_focused(), "{edge}");
        click(&stage.ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
        stage.layout(true);
        assert!(data.get_input_focused(), "{edge}: the words go straight into the box");
        stage.write("Add a t");
        // The agent's news must not take the words or the focus.
        with(&stage.host, |state| state.on_event(&event("codex", "web-shop", "PreToolUse", "shell", serde_json::json!({"command": "ls"}))));
        stage.write("est");
        assert!(data.get_input_focused());
        // The request of another agent waits until the person has finished typing.
        let _rx = stage.ask(&event("codex", "web-shop", "PermissionRequest", "shell", serde_json::json!({"command": "npm test"})));
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}: typing is not interrupted");
        let shift: slint::SharedString = Key::Shift.into();
        stage.ui.window().dispatch_event(WindowEvent::KeyPressed { text: shift.clone() });
        crate::ui_test::key(&stage.ui, Key::Return);
        stage.ui.window().dispatch_event(WindowEvent::KeyReleased { text: shift });
        stage.write("please");
        assert!(stage.queue().is_empty());
        crate::ui_test::key(&stage.ui, Key::Return);
        stage.layout(true);
        assert_eq!(stage.queue(), ["Add a test\nplease"], "{edge}");
        crate::ui_test::key(&stage.ui, Key::Return);
        assert_eq!(stage.queue().len(), 1, "{edge}: sent words are gone, so Enter sends nothing");
        stage.press("Remove task 1");
        assert!(stage.queue().is_empty(), "{edge}");
        crate::ui_test::key(&stage.ui, Key::Escape);
        settle(&stage.ui);
        assert!(!data.get_input_focused(), "{edge}: Escape leaves the box");
        assert!(stage.ui.get_opened(), "{edge}: and only the box");
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}: its agent stays on show");
        stage.layout(true);
        assert_eq!(data.get_detail().key, "codex:web-shop", "{edge}: now the request that waited comes forward");
        assert_eq!(data.get_requests().row_count(), 1, "{edge}");
        assert!(stage.ui.get_requests_content_height() > 0., "{edge}");
        stage.ui.hide().unwrap();
    }
}

/// Words that were not sent wait for their own session.
#[test]
fn unsent_words_stay_with_their_session() {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, "top", "dark", "system");
    let data = stage.ui.global::<NotchData>();
    finished(&stage, "All done.");
    with(&stage.host, |state| state.sessions.get_mut("claude:nubi").unwrap().action_target = Some(nubi_core::session_actions::Target { pid: 1, born: 1, provider: "claude".into() }));
    stage.ui.set_tab(1);
    stage.open_session("claude:billing-api");
    stage.press("Message to billing-api");
    stage.write("half a th");
    stage.press("nubi, Working");
    assert_eq!(data.get_detail().key, "claude:nubi");
    assert_eq!(data.get_draft(), "");
    stage.press("Add a next task");
    stage.write("other");
    stage.press("billing-api, Finished just now");
    assert_eq!(data.get_detail().key, "claude:billing-api");
    assert_eq!(data.get_draft(), "half a th");
    stage.press("Message to billing-api");
    stage.write("ought");
    crate::ui_test::key(&stage.ui, slint::platform::Key::Return);
    assert_eq!(stage.queue(), ["half a thought"]);
    assert!(data.get_input_focused());
    // The session ends while it is open: the next agent takes its place, with its own words and without the keyboard.
    with(&stage.host, |state| state.on_event(&event("claude", "billing-api", "SessionEnd", "", serde_json::json!({}))));
    stage.layout(true);
    assert_eq!(data.get_detail().key, "claude:nubi");
    assert_eq!(data.get_draft(), "other");
    assert!(!data.get_input_focused());
    stage.ui.hide().unwrap();
}

/// A finished agent is answered here; a blocked one in its terminal.
#[test]
fn a_finished_toast_opens_the_reply() {
    let window = crate::ui_test::window(720, 700);
    for edge in ["top", "right"] {
        let stage = stage(&window, edge, "dark", "system");
        finished(&stage, "All done.");
        let jumps = Rc::new(RefCell::new(0));
        let seen = jumps.clone();
        stage.ui.global::<NotchData>().on_terminal(move |_| *seen.borrow_mut() += 1);
        stage.toast("billing-api finished", "12 min, 3 files changed. All done.", "done", Some("claude:billing-api"));
        stage.layout(false);
        click(&stage.ui, if edge == "top" { slint::LogicalPosition::new(360., 20.) } else { slint::LogicalPosition::new(400., 430.) });
        stage.layout(true);
        assert_eq!(*jumps.borrow(), 0);
        assert_eq!(stage.ui.get_tab(), 1);
        assert_eq!(stage.ui.global::<NotchData>().get_detail().key, "claude:billing-api", "{edge}");
        stage.ui.hide().unwrap();
    }
}

#[test]
fn the_away_card_opens_a_session_and_goes_when_seen() {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, "top", "dark", "system");
    finished(&stage, "All done.");
    let come_back = |quiet: bool| {
        with(&stage.host, |state| {
            state.dnd_manual = quiet;
            state.away = state.away(now_ms() - 600_000, now_ms() + u64::from(quiet));
        });
        stage.ui.set_tab(2);
        stage.layout(true);
        // For 400ms a card that has just come into view takes no clicks.
        std::thread::sleep(Duration::from_millis(450));
        settle(&stage.ui);
    };
    let detail = || stage.ui.global::<NotchData>().get_detail().key;
    come_back(true);
    assert_eq!(stage.ui.get_tab(), 2, "Do Not Disturb: the card waits in its tab");
    come_back(false);
    assert_eq!(stage.ui.get_tab(), 1);
    assert_eq!(detail(), "", "the news come before any agent");
    stage.press("billing-api, Finished. 12 min, 3 files changed, tests passed");
    assert_eq!(detail(), "claude:billing-api");
    assert!(with(&stage.host, |state| state.away.is_none()), "going on to an agent ends the news");
    come_back(false);
    assert_eq!(detail(), "");
    stage.press("Got it");
    assert!(with(&stage.host, |state| state.away.is_none()));
    stage.layout(true);
    assert_ne!(detail(), "", "an agent is on show again");
    stage.ui.hide().unwrap();
}

/// The offer is as large as its words, and never opens the notch.
#[test]
fn an_update_hangs_under_the_closed_notch_top() { update_hangs("top"); }
#[test]
fn an_update_hangs_under_the_closed_notch_right() { update_hangs("right"); }
#[test]
fn an_update_hangs_under_the_closed_notch_bottom() { update_hangs("bottom"); }
#[test]
fn an_update_hangs_under_the_closed_notch_left() { update_hangs("left"); }
fn update_hangs(edge: &str) {
    let window = crate::ui_test::window(720, 700);
    {
        for theme in ["dark", "light"] {
            let stage = stage(&window, edge, theme, "system");
            let (data, side) = (stage.ui.global::<NotchData>(), edge == "left" || edge == "right");
            with(&stage.host, |state| state.settings.notch_on_hover = false);
            assert_eq!(stage.layout(false).0, 1);
            let offer = |phase: &str, message: &str, countdown: &str| data.set_update(crate::NotchUpdate {
                id: "1".into(), version: "0.2.0".into(), phase: phase.into(), message: message.into(), countdown: countdown.into(), ..Default::default()
            });
            data.set_update_version("0.2.0".into());
            let mut widths = Vec::new();
            for (name, phase, message, countdown) in [
                ("offer", "available", "", "Dismisses in 10s"), ("paused", "available", "", "Paused"), ("loading", "downloading", "", ""),
                ("error", "error", "Update failed: the download could not complete. Check your connection and retry.", ""),
            ] {
                offer(phase, message, countdown);
                let (view, [along, depth, ..]) = stage.layout(false);
                assert_eq!(view, 2, "{edge} {name}");
                let (width, height) = if side { (depth, along) } else { (along, depth) };
                assert!(width <= if side { 336. } else { 528. } && height <= 140., "{edge} {name}: {width} x {height}");
                assert!(stage.ui.get_update_card_shown(), "{edge} {name}: all of it is inside the shape");
                stage.save(&format!("update-{edge}-{theme}-{name}"));
                widths.push(width);
            }
            assert_eq!(widths[0], widths[1], "{edge}: pausing the countdown moves nothing");
            assert!(widths[2] < widths[0], "{edge}: less to say takes less room");
            // Pointing at it leaves it where it is. An open notch keeps its tab and shows a dot instead.
            offer("available", "", "Dismisses in 10s");
            stage.layout(false);
            stage.notch.borrow_mut().hovering = true;
            assert_eq!(stage.notch.borrow_mut().view(&stage.ui).0, 2, "{edge}");
            stage.ui.set_tab(2);
            assert_eq!(stage.layout(true).0, 3);
            assert_eq!(stage.ui.get_tab(), 2);
            assert!(!stage.ui.get_update_card_visible());
            stage.save(&format!("update-{edge}-{theme}-dot"));
            stage.ui.hide().unwrap();
        }
    }
}

/// Answering a request brings the agent's own view back under the pointer, and nothing there may take the second click.
#[test]
fn answering_a_request_never_opens_the_session_that_moves_up() {
    let clock = Rc::new(Cell::new(Duration::from_secs(10)));
    let window = crate::ui_test::window_at(720, 700, Some(clock.clone()));
    for edge in ["top", "right"] {
        let stage = stage(&window, edge, "dark", "system");
        let data = stage.ui.global::<NotchData>();
        let pass = |ms| {
            clock.set(clock.get() + Duration::from_millis(ms));
            settle(&stage.ui);
        };
        let jumps = Rc::new(Cell::new(0));
        let seen = jumps.clone();
        data.on_terminal(move |_| seen.set(seen.get() + 1));
        let names = || data.get_sessions().iter().map(|row| row.name.to_string()).collect::<Vec<_>>();
        assert!(names().contains(&"billing-api".into()));
        let mut rx = stage.ask(&bash("npm test"));
        assert!(names().contains(&"billing-api".into()), "{edge}: the one that asks keeps its name in the line");
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}: and comes into view");
        stage.save(&format!("sessions-request-{edge}"));
        let (at, width, height) = tab_to(&stage.ui, "Allow");
        stage.ui.invoke_focus_requests();
        let allow = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
        pass(1000);
        // A double click: the request takes the first, and what comes to its place ignores the second.
        click(&stage.ui, allow);
        assert_eq!(rx.try_recv().unwrap().decision, "allow", "{edge}");
        stage.layout(true);
        assert_eq!(data.get_requests().row_count(), 0, "{edge}");
        let (at, width, height) = tab_to(&stage.ui, "nubi, Working");
        stage.ui.invoke_focus_requests();
        let other = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
        pass(200);
        click(&stage.ui, other);
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}: too soon after the answer to be meant for a name");
        click(&stage.ui, allow);
        stage.layout(true);
        assert_eq!(jumps.get(), 0, "{edge}: the second click of a pair opens nothing");
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}");
        pass(1000);
        click(&stage.ui, other);
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:nubi", "{edge}: a click of its own opens it");
        // A request comes into view by itself: a click already on its way to something else is not an answer.
        pass(1000);
        let mut rx = stage.ask(&bash("git push --force"));
        stage.layout(true);
        assert_eq!(data.get_detail().key, "claude:billing-api", "{edge}");
        let (at, width, height) = tab_to(&stage.ui, "Allow");
        stage.ui.invoke_focus_requests();
        let allow = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
        pass(200);
        click(&stage.ui, allow);
        assert!(rx.try_recv().is_err(), "{edge}: too early to be meant");
        pass(300);
        click(&stage.ui, allow);
        assert_eq!(rx.try_recv().unwrap().decision, "allow", "{edge}: later it is");
        stage.ui.hide().unwrap();
    }
}

/// One sheet per edge and look: every surface, open and closed, over a page with lines, so what shows through is seen.
fn surfaces(edge: &str, theme: &str) {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, edge, theme, "system");
    let side = edge == "left" || edge == "right";
    let (width, height) = if side { (420, 560) } else { (640, 330) };
    let mut sheet = image::RgbImage::new(width * 3, height * 3);
    for (index, (surface, _)) in crate::surface::SURFACES.iter().enumerate() {
        with(&stage.host, |state| state.settings.notch_surface = (*surface).into());
        stage.ui.set_tab(1);
        assert_eq!(stage.layout(true).0, 3);
        let shot = stage.ui.window().take_snapshot().unwrap();
        let (from_x, from_y) = (match edge { "left" => 0, "right" => shot.width() - width, _ => (shot.width() - width) / 2 }, match edge { "top" => 0, "bottom" => shot.height() - height, _ => (shot.height() - height) / 2 });
        let pixels = shot.as_bytes();
        // The middle of the ground at the screen edge is painted: solid on a solid surface.
        let at = |x: u32, y: u32| { let at = ((y * shot.width() + x) * 4) as usize; [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]] };
        let middle = match edge { "top" => at(shot.width() / 2, 2), "bottom" => at(shot.width() / 2, shot.height() - 3), "left" => at(2, shot.height() / 2), _ => at(shot.width() - 3, shot.height() / 2) };
        let solid = matches!(*surface, "ember" | "graphite" | "black" | "follow" | "color" | "mica" | "fade");
        assert!(if solid { middle[3] > 250 } else { (170..230).contains(&middle[3]) }, "{surface} {edge} {theme}: {middle:?}");
        let (cell_x, cell_y) = (index as u32 % 3 * width, index as u32 / 3 * height);
        for y in 0..height {
            for x in 0..width {
                let [r, g, b, a] = at(x + from_x, y + from_y);
                let line = y % 24 > 14 && y % 24 < 19 && x % 200 < 150;
                let behind = if theme == "dark" { if line { [150, 150, 160] } else { [250, 249, 247] } } else if line { [90, 120, 150] } else { [22, 24, 29] };
                let mix = |c: u8, under: u16| ((u16::from(c) * u16::from(a) + u16::from(255 - a) * under) / 255) as u8;
                sheet.put_pixel(cell_x + x, cell_y + y, image::Rgb([mix(r, behind[0]), mix(g, behind[1]), mix(b, behind[2])]));
            }
        }
    }
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    sheet.save(folder.join(format!("surfaces-{edge}-{theme}.png"))).unwrap();
    // High contrast keeps its flat colors on every surface.
    let colors = stage.ui.global::<Theme>();
    colors.set_high_contrast(true);
    colors.set_contrast_bg(slint::Color::from_rgb_u8(0, 0, 0));
    settle(&stage.ui);
    assert!(!colors.get_skinned());
    assert_eq!(colors.get_ground_to(), slint::Color::from_rgb_u8(0, 0, 0));
    stage.ui.hide().unwrap();
}
/// Owner: "colour is changing so a line". Above the words of the tools row nothing but the ground is seen, also at its ends.
fn words_blend(edge: &str, theme: &str) {
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, edge, theme, "system");
    let side = edge == "left" || edge == "right";
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    for surface in ["ember", "graphite", "black", "color", "fade"] {
        with(&stage.host, |state| state.settings.notch_surface = surface.into());
        let data = stage.ui.global::<crate::ToolsData>();
        data.set_visible(true);
        data.set_selected(2);
        data.set_clock_mode(2);
        stage.ui.set_tab(6);
        stage.layout(true);
        let (word, _, _) = crate::ui_test::tab_to(&stage.ui, "Focus");
        stage.ui.global::<crate::Kit>().set_keys(false); // No focus ring.
        stage.layout(true);
        let shot = stage.ui.window().take_snapshot().unwrap();
        let pixel = |x: u32, y: u32| { let at = ((y * shot.width() + x) * 4) as usize; [0, 1, 2].map(|c| i32::from(shot.as_bytes()[at + c])) };
        let half = stage.ui.get_open_width() as u32 / 2 - 8; // Inside the lit edge.
        let middle = match edge { "left" => half + 8, "right" => shot.width() - half - 8, _ => shot.width() / 2 };
        let row = word.y.ceil() as u32;
        let mut worst = 0;
        for y in row + 1..row + 6 {
            for x in middle - half..middle + half {
                // Across a side edge the ground changes by itself, so there only the next pixel is compared.
                let other = if side { pixel(x + 1, y) } else { pixel(middle, y) };
                worst = worst.max((0..3).map(|c| (pixel(x, y)[c] - other[c]).abs()).max().unwrap());
            }
        }
        if surface == "ember" || surface == "color" {
            let image = image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec()).unwrap();
            image.save(folder.join(format!("fade-{surface}-{edge}-{theme}.png"))).unwrap();
        }
        assert!(worst <= 2, "{surface} {edge} {theme}: a step of {worst}");
    }
    stage.ui.hide().unwrap();
}
#[test]
fn words_blend_top() { words_blend("top", "dark"); }
#[test]
fn words_blend_top_light() { words_blend("top", "light"); }
#[test]
fn words_blend_bottom() { words_blend("bottom", "dark"); }
#[test]
fn words_blend_left() { words_blend("left", "dark"); }

#[test]
fn every_surface_renders_top() { surfaces("top", "dark"); }
#[test]
fn every_surface_renders_top_light() { surfaces("top", "light"); }
#[test]
fn every_surface_renders_right() { surfaces("right", "dark"); }
#[test]
fn every_surface_renders_left_light() { surfaces("left", "light"); }
#[test]
fn every_surface_renders_bottom() { surfaces("bottom", "dark"); }

/// The Today tab on two edges and both looks: it hugs its rows, and its buttons do what they say.
fn today_renders(edge: &str, theme: &str) {
    use nubi_core::inbox::oauth::Service;
    let window = crate::ui_test::window(720, 700);
    let stage = stage(&window, edge, theme, "full");
    let data = std::env::temp_dir().join(format!("nubi-today-{edge}-{theme}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    stage.host.today.set_env(crate::today::Env { data: data.clone(), open: |url| url == "https://zoom.us/j/1", ..Default::default() });
    stage.host.today.bind(&stage.ui, &stage.host);
    stage.layout(true);
    let labels = || crate::ui_test::controls(&stage.ui).into_iter().map(|control| control.label).collect::<Vec<_>>();
    assert!(!labels().contains(&"Today".to_string()), "nothing connected: no tab");
    let (mail, chat) = crate::today::tests::example(now_ms() as i64);
    stage.host.today.pretend(Service::Gmail, mail);
    stage.host.today.pretend(Service::Slack, chat);
    stage.layout(true);
    stage.press("Today");
    stage.layout(true);
    let empty = stage.ui.get_today_content_height();
    stage.save(&format!("{edge}-{theme}-today"));
    stage.press("Add to your list: can you look at the pull request?");
    stage.layout(true);
    assert!(stage.ui.get_today_content_height() > empty, "the list grows by its row");
    assert!(labels().contains(&"Done: Ravi: can you look at the pull request?".to_string()));
    stage.save(&format!("{edge}-{theme}-today-list"));
    stage.press("Done: Ravi: can you look at the pull request?");
    stage.layout(true);
    assert_eq!(stage.ui.get_today_content_height(), empty, "a done row takes no space");
    let entry = crate::ui_test::controls(&stage.ui).into_iter().find(|control| control.label == "Add to your list").unwrap();
    click(&stage.ui, entry.middle());
    for letter in ["h", "i"] { crate::ui_test::key(&stage.ui, letter); }
    crate::ui_test::key(&stage.ui, slint::platform::Key::Return);
    stage.layout(true);
    assert!(labels().contains(&"Done: hi".to_string()));
    let answer = labels().into_iter().find(|label| label.starts_with("Answer Ann Lee")).expect("a mail can be answered");
    stage.press(&answer);
    stage.layout(true);
    for letter in ["Y", "e", "s"] { crate::ui_test::key(&stage.ui, letter); }
    stage.layout(true);
    let page = stage.ui.global::<crate::TodayData>();
    assert_eq!((page.get_mail_body().as_str(), page.get_mail_to().as_str()), ("Yes", "ann@acme.com"), "the words go straight into the answer");
    stage.save(&format!("{edge}-{theme}-today-mail"));
    stage.press("Back");
    stage.layout(true);
    assert!(labels().contains(&"Go on writing".to_string()), "what was written stays");
    let _ = std::fs::remove_dir_all(data);
}
#[test]
fn today_renders_top() { today_renders("top", "dark"); }
#[test]
fn today_renders_top_light() { today_renders("top", "light"); }
#[test]
fn today_renders_right() { today_renders("right", "dark"); }
