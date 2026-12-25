//! Compiled panel controls, real core replies and offscreen software renders.
use super::*;
use crate::{NotchWindow, panel_services::Services};
use nubi_core::{
    host::Host,
    protocol::HookMsg,
    state::{Alert, Usage, Window},
};
use slint::platform::{
    Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
    software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
};
use std::cell::Cell;

struct Offscreen(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);
impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}
fn key(window: &MinimalSoftwareWindow, text: slint::SharedString) {
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    slint::platform::update_timers_and_animations();
}
fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = slint::LogicalPosition::new(x, y);
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    slint::platform::update_timers_and_animations();
}

#[test]
fn settings_dropdown_accepts_popup_click_and_keyboard_selection() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let panel = ParityPanel::new().unwrap();
    panel.set_page(4);
    panel.global::<Theme>().set_reduced(true);
    let data = panel.global::<PanelData>();
    let draft = Draft::new(&Settings::default());
    let fields = settings::SPECS
        .iter()
        .filter(|spec| spec.key == "providers")
        .map(|spec| settings::row(spec, &draft, &[]))
        .collect::<Vec<_>>();
    data.set_fields(Rc::new(VecModel::from(fields)).into());
    let selection = Rc::new(RefCell::new(Vec::new()));
    let selected = selection.clone();
    data.on_edit(move |key, value| selected.borrow_mut().push((key, value)));
    panel.show().unwrap();
    let window = windows.borrow()[0].clone();
    render(&window, 1., 1100, 760, None);

    let (at, _, height) = crate::ui_test::tab_to(&panel, "Show");
    let (x, middle) = (at.x + 10., at.y + height / 2.);
    click(&window, x, middle);
    // The list opens 6px below its button; rows are 32px after a 5px inset.
    click(&window, x, at.y + height + 6. + 5. + 32. * 1.5);
    assert_eq!(
        selection.borrow().as_slice(),
        &[("providers".into(), "@1".into())],
    );
    click(&window, x, middle);
    key(&window, Key::End.into());
    key(&window, "\n".into());
    assert_eq!(selection.borrow()[1], ("providers".into(), "@2".into()));
    click(&window, x, middle);
    key(&window, Key::Escape.into());
    assert_eq!(selection.borrow().len(), 2);
    assert!(panel.window().is_visible());
    panel.hide().unwrap();
}

#[test]
fn kokonut_bell_hover_and_activation_render_distinct_frames() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let panel = ParityPanel::new().unwrap();
    panel.global::<crate::IconFrames>().on_bell(crate::icon_frames::bell);
    panel.set_page(3);
    panel.show().unwrap();
    let window = windows.borrow()[0].clone();
    window.set_size(slint::PhysicalSize::new(1100, 760));
    let bell_pixels = || {
        slint::platform::update_timers_and_animations();
        let snapshot = panel.window().take_snapshot().unwrap();
        let width = snapshot.width() as usize;
        (186..212)
            .flat_map(|y| (18..44).map(move |x| y * width + x))
            .map(|offset| snapshot.as_slice()[offset])
            .collect::<Vec<_>>()
    };
    let idle = bell_pixels();
    window.dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(30., 198.),
    });
    let _ = bell_pixels();
    std::thread::sleep(std::time::Duration::from_millis(70));
    let hover = bell_pixels();
    assert_ne!(hover, idle);

    click(&window, 30., 198.);
    let _ = bell_pixels();
    std::thread::sleep(std::time::Duration::from_millis(70));
    let ring = bell_pixels();
    assert_ne!(ring, idle);
    assert_ne!(ring, hover);
    panel.hide().unwrap();
}

#[test]
fn rail_icon_press_changes_button_color_and_release_restores_it() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let panel = ParityPanel::new().unwrap();
    panel.set_page(4);
    let theme = panel.global::<Theme>();
    theme.set_dark(true);
    theme.set_panel_accent("yellow".into());
    panel.show().unwrap();
    let window = windows.borrow()[0].clone();
    window.set_size(slint::PhysicalSize::new(1100, 760));
    let position = slint::LogicalPosition::new(180., 284.);
    let button_pixel = || {
        slint::platform::update_timers_and_animations();
        let snapshot = panel.window().take_snapshot().unwrap();
        let width = snapshot.width() as usize;
        snapshot.as_slice()[284 * width + 180]
    };
    window.dispatch_event(WindowEvent::PointerMoved { position });
    let before = button_pixel();
    let mut plain = 0;
    let snapshot = panel.window().take_snapshot().unwrap();
    for x in [4u32, 215] {
        plain = plain.max(snapshot.as_slice()[(284 * snapshot.width() + x) as usize].r);
    }
    assert!(before.r > plain + 10, "the selected item stands out from the rail");
    let press = WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    };
    let release = WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    };
    window.dispatch_event(press.clone());
    let _ = button_pixel();
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert!(button_pixel().r < before.r);
    window.dispatch_event(release.clone());
    let _ = button_pixel();
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert_eq!(button_pixel(), before);

    theme.set_reduced(true);
    window.dispatch_event(press);
    assert!(button_pixel().r < before.r);
    window.dispatch_event(release);
    panel.hide().unwrap();
}

fn render(
    window: &MinimalSoftwareWindow,
    scale: f32,
    width: u32,
    height: u32,
    path: Option<&std::path::Path>,
) {
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    let (w, h) = (
        (width as f32 * scale).round() as u32,
        (height as f32 * scale).round() as u32,
    );
    window.set_size(slint::PhysicalSize::new(w, h));
    slint::platform::update_timers_and_animations();
    window.request_redraw();
    let mut pixels = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, w as usize);
    }));
    if let Some(path) = path {
        let rgba: Vec<u8> = pixels
            .into_iter()
            .flat_map(|p| [p.red, p.green, p.blue, p.alpha])
            .collect();
        image::save_buffer(path, &rgba, w, h, image::ColorType::Rgba8).unwrap();
    }
}
fn fixture() -> (
    NativeHost,
    tokio::sync::oneshot::Receiver<nubi_core::protocol::Reply>,
    u64,
) {
    let settings = Settings {
        sounds: false,
        toast_when_fullscreen: false,
        follow_quiet_time: false,
        questions_mode: "full".into(),
        quiet_start: Some(22),
        quiet_end: None,
        ..Default::default()
    };
    let (host, _) = NativeHost::from_settings(settings);
    with(&host, |s| {
        for i in 0..14 {
            s.on_event(&HookMsg {
                provider: if i % 2 == 0 { "claude" } else { "codex" }.into(),
                session_id: format!("session-{i}"),
                event: "UserPromptSubmit".into(),
                cwd: Some(format!("C:/projects/folder-{i}")),
                ..Default::default()
            });
        }
        for provider in ["claude", "codex"] {
            s.usage.insert(
                provider.into(),
                Usage {
                    provider: provider.into(),
                    status: "ok".into(),
                    fetched_ms: Some(now_ms() - 80000),
                    windows: [
                        ("5h", 42.),
                        ("7d", 64.),
                        ("7d Opus", 78.),
                        ("7d Sonnet", 12.),
                    ]
                    .into_iter()
                    .map(|(label, used_percent)| Window {
                        id: label.into(),
                        label: label.into(),
                        used_percent,
                        resets_at: Some(chrono::Local::now().timestamp() + 7200),
                    })
                    .collect(),
                    message: None,
                },
            );
        }
        s.alerts.clear();
        for queued in [false, false, true] {
            s.push_alert(Alert {
                ts: now_ms(),
                provider: if queued { "codex" } else { "claude" }.into(),
                kind: "done".into(),
                title: "Task complete".into(),
                body: "Review ready".into(),
                session_key: None,
                queued,
            });
        }
    });
    let message = HookMsg {
        provider: "claude".into(),
        session_id: "session-0".into(),
        event: "PermissionRequest".into(),
        tool_name: Some("Bash".into()),
        tool_input: Some(json!({"command":"cargo test"})),
        ..Default::default()
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = host.add_pending(&message, tx, 60000);
    (host, rx, id)
}
#[test]
fn compiled_panel_workflows_drafts_replies_and_render_matrix() {
    compiled_workflows(true);
}

#[test]
fn compiled_panel_remaining_workflows_and_render_matrix() {
    // Independent fixture lets remaining checks execute even if the Escape regression fails.
    compiled_workflows(false);
}

fn compiled_workflows(check_escape: bool) {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    eprintln!("panel: fixture");
    let (host, mut permission, permission_id) = fixture();
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let registrations = Rc::new(Cell::new(0));
    let called = registrations.clone();
    let services = Services {
        host: host.clone(),
        runtime: runtime.handle().clone(),
        register: Rc::new(move |_| {
            called.set(called.get() + 1);
            Ok(())
        }),
        notch: notch.clone(),
        notch_ui: notch_ui.as_weak(),
    };
    eprintln!("panel: create");
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    eprintln!("panel: bind");
    Panel::bind(&panel, state.clone(), services.clone());
    assert!(
        panel.global::<PanelData>().get_release_loading(),
        "version loading starts at panel startup"
    );
    eprintln!("panel: bound");
    panel.show().unwrap();
    panel.invoke_take_focus();
    eprintln!("panel: shown");
    let window = windows.borrow().last().unwrap().clone();
    panel.global::<Theme>().set_reduced(true);
    panel.set_page(0);
    eprintln!("panel: first render");
    render(&window, 1., 1100, 760, None);
    eprintln!("panel: first rendered");
    assert_eq!(panel.global::<NotchData>().get_pending_count(), 1);
    let (allow, width, height) = crate::ui_test::tab_to(&panel, "Allow");
    click(&window, allow.x + width / 2., allow.y + height / 2.);
    assert_eq!(
        permission.try_recv().unwrap().decision,
        "allow",
        "compiled Allow returns real hook reply"
    );
    assert!(!with(&host, |s| s.pending.contains_key(&permission_id)));
    // Escape routes through the compiled shell and cannot close a dirty draft.
    panel.set_page(4);
    panel
        .global::<PanelData>()
        .invoke_edit("auto_update".into(), "false".into());
    if check_escape {
        eprintln!(
            "Escape diagnosis: dirty={} focus={:?}",
            panel.get_dirty(),
            slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
                .focus_item
                .borrow()
                .upgrade()
        );
        let opener = slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
            .focus_item
            .borrow()
            .clone();
        key(&window, Key::Escape.into());
        eprintln!(
            "Escape diagnosis after dispatch: dirty={} focus={:?}",
            panel.get_dirty(),
            slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
                .focus_item
                .borrow()
                .upgrade()
        );
        assert!(panel.get_leave_open());
        // Popup traversal wraps inside its two actions (Discard, Save), in both directions.
        key(&window, Key::Tab.into());
        let first = slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
            .focus_item
            .borrow()
            .clone();
        for _ in 0..2 {
            key(&window, Key::Tab.into());
        }
        assert_eq!(
            first.upgrade(),
            slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
                .focus_item
                .borrow()
                .upgrade()
        );
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Shift.into(),
        });
        for _ in 0..2 {
            key(&window, Key::Tab.into());
        }
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Shift.into(),
        });
        assert_eq!(
            first.upgrade(),
            slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
                .focus_item
                .borrow()
                .upgrade()
        );
        key(&window, Key::Escape.into());
        assert!(!panel.get_leave_open());
        assert_eq!(
            opener.upgrade(),
            slint::private_unstable_api::re_exports::WindowInner::from_pub(panel.window())
                .focus_item
                .borrow()
                .upgrade(),
            "cancel restores opener"
        );
    }
    panel.invoke_discard();

    // Actual capture callback, including parser validation. No global registration.
    for (text, ctrl, alt, shift, meta, expected) in [
        ("y".into(), true, false, true, false, Some("Ctrl+Shift+Y")),
        (
            " ".into(),
            true,
            false,
            false,
            true,
            Some("Ctrl+Super+Space"),
        ),
        (
            Key::LeftArrow.into(),
            false,
            true,
            false,
            false,
            Some("Alt+ArrowLeft"),
        ),
        (
            Key::Escape.into(),
            true,
            false,
            false,
            false,
            Some("Ctrl+Escape"),
        ),
        (
            Key::F8.into(),
            true,
            true,
            false,
            false,
            Some("Ctrl+Alt+F8"),
        ),
        ("z".into(), false, false, false, false, None),
        (Key::Control.into(), true, false, false, false, None),
        (Key::Meta.into(), false, false, false, true, None),
        (Key::Tab.into(), true, false, false, false, None),
        (Key::Backspace.into(), false, false, false, false, Some("")),
        (Key::Delete.into(), true, false, false, false, Some("")),
    ] {
        let before = state.borrow().draft.value("launch_hotkey");
        panel.global::<PanelData>().invoke_capture(
            "launch_hotkey".into(),
            text,
            ctrl,
            alt,
            shift,
            meta,
        );
        let value = state.borrow().draft.value("launch_hotkey");
        assert_eq!(value, expected.map_or(before, |value| json!(value)));
        let merged = state
            .borrow()
            .draft
            .merged(&with(&host, |s| s.settings.clone()))
            .unwrap();
        crate::tray::parse_shortcuts(&merged).unwrap();
    }
    panel.invoke_discard();

    // Report editing resolves @index values and seeds every displayed default.
    panel
        .global::<PanelData>()
        .invoke_action("manual-report".into(), "".into());
    assert_eq!(state.borrow().report["provider"], "Claude Code");
    assert_eq!(state.borrow().report["frequency"], "Every time");
    panel
        .global::<PanelData>()
        .invoke_edit("report:area".into(), "@2".into());
    panel
        .global::<PanelData>()
        .invoke_edit("report:provider".into(), "@1".into());
    assert_eq!(state.borrow().report["area"], "Settings panel");
    assert_eq!(state.borrow().report["provider"], "Codex");
    assert!(
        !serde_json::to_string(&state.borrow().report)
            .unwrap()
            .contains("@1")
    );

    // The compiled calendar's emitted year-month-day shape is accepted and normalized.
    panel.set_page(4);
    panel.set_pane(5);
    panel
        .global::<PanelData>()
        .invoke_picked_date("holidays".into(), 2027, 1, 9);
    assert_eq!(
        state.borrow().draft.value("holidays"),
        json!(["2027-01-09"])
    );
    panel
        .global::<PanelData>()
        .invoke_edit("start_of_day".into(), "08:17".into());
    panel
        .global::<PanelData>()
        .invoke_edit("start_of_day".into(), "m:23".into());
    assert_eq!(state.borrow().draft.value("start_of_day"), "08:23");
    panel
        .global::<PanelData>()
        .invoke_edit("start_of_day".into(), "".into());
    assert_eq!(state.borrow().draft.value("start_of_day"), "");
    panel
        .global::<PanelData>()
        .invoke_edit("daily_target".into(), "00:00".into());
    assert!(!panel.invoke_persist());
    assert_eq!(registrations.get(), 0);
    panel
        .global::<PanelData>()
        .invoke_edit("daily_target".into(), "08:35".into());
    panel.set_pane(0);
    panel
        .global::<PanelData>()
        .invoke_edit("launch_hotkey".into(), "Ctrl+Shift+Y".into());
    with(&host, |s| {
        s.settings.notch_along = 0.77;
        s.settings.day_targets.insert(3, "06:17".into());
        s.settings.sounds = false;
    });
    state.borrow_mut().tick(&panel, &host, &notch);
    assert_eq!(
        state
            .borrow()
            .draft
            .merged(&with(&host, |s| s.settings.clone()))
            .unwrap()
            .day_targets[&3],
        "06:17"
    );
    panel.invoke_navigate(2);
    assert!(panel.get_leave_open());
    assert_eq!(panel.get_page(), 4);
    panel.invoke_cancel_modal();
    assert!(panel.get_dirty());
    panel.invoke_request_close();
    assert!(panel.get_leave_open());
    panel.invoke_cancel_modal();
    panel.invoke_discard();
    assert!(!panel.get_dirty());
    assert_eq!(state.borrow().draft.value("notch_along"), 0.77);

    // Focus and text survive model updates and destruction of the hidden panel surface.
    let questions = HookMsg {
        provider: "claude".into(),
        session_id: "session-0".into(),
        event: "PreToolUse".into(),
        tool_name: Some("AskUserQuestion".into()),
        tool_input: Some(
            json!({"questions":[{"question":"Pick tools","multiSelect":true,"options":[{"label":"Rust"},{"label":"Node"}]},{"question":"Next step","options":[{"label":"Test"}]}]}),
        ),
        ..Default::default()
    };
    let (tx, mut reply) = tokio::sync::oneshot::channel();
    let id = host.add_pending(&questions, tx, 60000);
    let id: slint::SharedString = id.to_string().into();
    notch.borrow_mut().update(&notch_ui);
    state.borrow_mut().tick(&panel, &host, &notch);
    panel.set_page(0);
    panel.global::<NotchData>().invoke_choose(id.clone(), 0);
    panel
        .global::<NotchData>()
        .invoke_custom(id.clone(), "Unicode ✓".into());
    panel.global::<NotchData>().invoke_hold(id.clone(), true);
    notch_ui.global::<NotchData>().invoke_hold(id.clone(), true);
    panel.global::<NotchData>().invoke_hold(id.clone(), false);
    assert!(
        with(&host, |s| s.pending[&id.parse::<u64>().unwrap()].held),
        "panel release preserves notch hold"
    );
    panel.global::<NotchData>().invoke_hold(id.clone(), true);
    notch.borrow().release_holds();
    assert!(with(&host, |s| s.pending[&id.parse::<u64>().unwrap()].held));
    let rows = panel.global::<NotchData>().get_requests();
    let row = rows.row_data(0).unwrap();
    assert!(row.question);
    let options = row.options;
    state.borrow_mut().tick(&panel, &host, &notch);
    assert!(Rc::ptr_eq(
        &rows
            .as_any()
            .downcast_ref::<VecModel<NotchRequest>>()
            .map(|_| state.borrow().requests.clone())
            .unwrap(),
        &state.borrow().requests
    ));
    assert_eq!(rows.row_data(0).unwrap().custom, "Unicode ✓");
    assert!(options.row_data(0).unwrap().selected);
    panel.set_page(4);
    panel.set_pane(4);
    panel
        .global::<PanelData>()
        .invoke_edit("dnd_hotkey".into(), "Ctrl+Alt+Y".into());
    state.borrow_mut().retain(&panel);
    panel.hide().unwrap();
    notch.borrow_mut().release_window_holds(crate::notch::Surface::Panel);
    drop(panel);
    eprintln!("panel: create");
    let panel = ParityPanel::new().unwrap();
    Panel::bind(&panel, state.clone(), services);
    panel.show().unwrap();
    panel.invoke_take_focus();
    eprintln!("panel: shown");
    assert!(panel.get_dirty());
    assert_eq!(panel.get_pane(), 4);
    assert_eq!(state.borrow().draft.value("dnd_hotkey"), "Ctrl+Alt+Y");
    panel.set_page(1);
    assert_eq!(panel.get_session_rows().row_count(), 14);
    panel.set_provider_filter(2);
    panel.invoke_filter_changed(2);
    assert_eq!(panel.get_session_rows().row_count(), 7);
    assert_eq!(
        panel
            .global::<NotchData>()
            .get_requests()
            .row_data(0)
            .unwrap()
            .custom,
        "Unicode ✓"
    );
    panel.global::<NotchData>().invoke_submit(id.clone());
    panel.global::<NotchData>().invoke_choose(id, 0);
    let reply = reply.try_recv().unwrap();
    assert_eq!(reply.decision, "answer");
    let answers = reply.answers.unwrap();
    assert_eq!(answers["Pick tools"], "Rust, Unicode ✓");
    assert_eq!(answers["Next step"], "Test");
    panel.invoke_discard();
    host.take_dirty();
    notch.borrow_mut().release_window_holds(crate::notch::Surface::Panel);
    state.borrow_mut().tick(&panel, &host, &notch);
    state.borrow_mut().tick(&panel, &host, &notch);
    assert!(
        !host.take_dirty(),
        "empty panel holds must not create idle refresh loop"
    );
    assert!(
        panel
            .global::<NotchData>()
            .get_providers()
            .row_data(0)
            .unwrap()
            .status
            .is_empty()
    );
    assert_eq!(
        panel.global::<PanelData>().get_usage_age(),
        "Updated 1 min ago"
    );
    assert_eq!(
        panel
            .global::<NotchData>()
            .get_providers()
            .row_data(0)
            .unwrap()
            .windows
            .row_count(),
        4
    );
    assert_eq!(panel.global::<PanelData>().get_alerts().row_count(), 2);

    panel.hide().unwrap();
}

#[test]
fn compiled_panel_dialog_traversal_and_opener_restore() {
    use slint::private_unstable_api::re_exports::WindowInner;
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let panel = ParityPanel::new().unwrap();
    panel.show().unwrap();
    let window = windows.borrow().last().unwrap().clone();
    render(&window, 1., 1100, 760, None);
    click(&window, 100., 284.);
    let focus = || {
        WindowInner::from_pub(panel.window())
            .focus_item
            .borrow()
            .upgrade()
    };
    let opener = focus();
    assert!(opener.is_some());
    panel.set_dirty(true);
    panel.invoke_request_close();
    assert!(panel.get_leave_open());
    key(&window, Key::Tab.into());
    let first = focus();
    assert!(first.is_some());
    for _ in 0..2 {
        key(&window, Key::Tab.into());
    }
    assert_eq!(focus(), first, "Tab stays inside two-action dialog");
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    for _ in 0..2 {
        key(&window, Key::Tab.into());
    }
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert_eq!(focus(), first, "Shift+Tab stays inside dialog");
    key(&window, Key::Escape.into());
    assert!(!panel.get_leave_open());
    assert_eq!(focus(), opener, "cancel restores opener");
    panel.hide().unwrap();
}

#[test]
fn session_copy_preserves_actual_directory() {
    let (host, _reply, _) = fixture();
    assert_eq!(
        crate::panel_services::session_path(&host, "claude:session-0").as_deref(),
        Some("C:/projects/folder-0")
    );
}

#[test]
fn compiled_panel_independent_render_matrix() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let (host, _reply, _) = fixture();
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    Panel::bind(
        &panel,
        state.clone(),
        Services {
            host: host.clone(),
            runtime: runtime.handle().clone(),
            register: Rc::new(|_| Ok(())),
            notch: notch.clone(),
            notch_ui: notch_ui.as_weak(),
        },
    );
    panel.show().unwrap();
    let window = windows.borrow().last().unwrap().clone();
    panel
        .global::<PanelData>()
        .invoke_action("manual-report".into(), "".into());
    let questions = HookMsg {
        provider: "claude".into(),
        session_id: "session-1".into(),
        event: "PreToolUse".into(),
        tool_name: Some("AskUserQuestion".into()),
        tool_input: Some(
            json!({"questions":[{"question":"What should happen next?","multiSelect":true,"options":[{"label":"Run tests"},{"label":"Review changes"}]}]}),
        ),
        ..Default::default()
    };
    render_matrix(&panel, &state, &host, &notch, &window, &questions);
}

fn render_matrix(
    panel: &ParityPanel,
    state: &Rc<RefCell<Panel>>,
    host: &NativeHost,
    notch: &Rc<RefCell<Notch>>,
    window: &MinimalSoftwareWindow,
    questions: &HookMsg,
) {
    let (tx, _render_reply) = tokio::sync::oneshot::channel();
    host.add_pending(
        &HookMsg {
            provider: "claude".into(),
            session_id: "session-0".into(),
            event: "PermissionRequest".into(),
            tool_name: Some("Bash".into()),
            tool_input: Some(json!({"command":"cargo test -p nubi-app"})),
            ..Default::default()
        },
        tx,
        60000,
    );
    let (tx, _question_reply) = tokio::sync::oneshot::channel();
    host.add_pending(questions, tx, 60000);
    panel.set_page(0);
    state.borrow_mut().tick(panel, host, notch);
    let requests = panel.global::<NotchData>().get_requests();
    assert!((0..requests.row_count()).any(|index| requests.row_data(index).unwrap().question));
    assert!((0..requests.row_count()).any(|index| !requests.row_data(index).unwrap().question));
    panel.global::<PanelData>().set_release_loading(false);
    panel.global::<PanelData>().set_release_status("".into());
    panel.global::<PanelData>().set_releases(settings::model(crate::panel_services::release_rows(&json!([
        {"version":"0.1.3","current":true,"date":"2026-11-20","notes":"https://github.com/hitraj2003/nubi-notch/releases/tag/v0.1.3"},
        {"version":"0.1.2","current":false,"date":"2026-11-19","notes":"https://github.com/hitraj2003/nubi-notch/releases/tag/v0.1.2","download":"https://github.com/hitraj2003/nubi-notch/releases/download/v0.1.2/nubi.exe"}
    ]))));
    let folder = std::env::var_os("NUBI_PANEL_RENDER_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("nubi-native-20261120-stage6-panel/renders"));
    std::fs::create_dir_all(&folder).unwrap();
    let focused = std::env::var_os("NUBI_PANEL_RENDER_FOCUSED").is_some();
    let scales: &[f32] = if focused {
        &[1.]
    } else {
        &[1., 1.25, 1.5, 1.75]
    };
    let sizes: &[(u32, u32)] = if focused {
        &[(1100, 760)]
    } else {
        &[(1100, 760), (900, 580), (1400, 920)]
    };
    let mut count = 0;
    for dark in [false, true] {
        with(host, |s| {
            s.settings.theme = if dark { "dark" } else { "light" }.into()
        });
        for &scale in scales {
            for &(width, height) in sizes {
                for view in [0, 1, 2, 3, 4, 5, 8, 10, 11] {
                    let (page, pane) = if view < 4 { (view, 0) } else { (4, view - 4) };
                    panel.set_page(page);
                    panel.set_pane(pane);
                    state.borrow_mut().tick(panel, host, notch);
                    panel.global::<Theme>().set_reduced(true);
                    let path = folder.join(format!(
                        "panel-{}-{view}-{}-{width}x{height}.png",
                        if dark { "dark" } else { "light" },
                        (scale * 100.) as i32
                    ));
                    render(window, scale, width, height, Some(&path));
                    count += 1;
                }
            }
        }
    }
    panel.set_dirty(true);
    render(window, 1., 1100, 760, Some(&folder.join("draft-bar.png")));
    panel.invoke_request_close();
    assert!(panel.get_leave_open());
    render(window, 1., 1100, 760, Some(&folder.join("save-changes.png")));
    panel.invoke_cancel_modal();
    panel.set_dirty(false);
    panel.global::<PanelData>().set_report_open(true);
    slint::platform::update_timers_and_animations();
    render(window, 1., 1100, 760, Some(&folder.join("report-form.png")));
    panel.invoke_cancel_modal();
    panel.hide().unwrap();
    assert_eq!(count, if focused { 18 } else { 216 });
}

#[test]
fn save_transaction_rolls_back_registration_and_startup_without_publishing() {
    let before = Settings::default();
    let next = Settings {
        auto_start: !before.auto_start,
        ..before.clone()
    };
    let events = RefCell::new(Vec::new());
    let result = transaction(
        &before,
        &next,
        |s| {
            events.borrow_mut().push(format!("keys:{}", s.auto_start));
            Ok(())
        },
        |on| {
            events.borrow_mut().push(format!("start:{on}"));
            Ok(())
        },
        |_| Err("disk full".into()),
    );
    assert_eq!(result.unwrap_err(), "disk full");
    assert_eq!(
        *events.borrow(),
        ["start:true", "start:false"]
    );
    events.borrow_mut().clear();
    let next = Settings { dnd_hotkey: "Ctrl+Alt+J".into(), ..next };
    let result = transaction(
        &before,
        &next,
        |s| {
            events.borrow_mut().push(s.auto_start.to_string());
            if s.auto_start {
                Err("hotkey busy".into())
            } else {
                Ok(())
            }
        },
        |_| panic!("startup after rejected registration"),
        |_| panic!("published failed registration"),
    );
    assert_eq!(result.unwrap_err(), "hotkey busy");
    assert_eq!(*events.borrow(), ["true"]);
}

#[test]
fn legacy_one_sided_quiet_hours_and_shortcut_capture_remain_valid() {
    let settings = Settings {
        quiet_start: Some(23),
        quiet_end: None,
        ..Default::default()
    };
    let panel = Panel::new(&settings);
    let mut state = panel.borrow_mut();
    for (input, hour, minute) in [("time=00:01", 0, 1), ("time=23:59", 23, 59), ("time=24:00", 0, 0)] {
        state.edit("quiet_start", input).unwrap();
        assert_eq!(state.draft.value("quiet_start"), hour);
        assert_eq!(state.draft.value("quiet_start_min"), minute);
    }
    for invalid in ["time=24:01", "time=12:60", "time=abc", "time=:30"] {
        assert!(state.edit("quiet_start", invalid).is_err());
        assert_eq!(state.draft.value("quiet_start"), 0);
        assert_eq!(state.draft.value("quiet_start_min"), 0);
    }
    let mut draft = Draft::new(&settings);
    draft.edit("sounds", json!(false));
    assert!(draft.merged(&settings).is_ok());
    assert_eq!(
        capture("y", true, false, true, false).as_deref(),
        Some("Ctrl+Shift+Y")
    );
    assert_eq!(
        capture(
            &slint::SharedString::from(Key::F8),
            true,
            true,
            false,
            false
        )
        .as_deref(),
        Some("Ctrl+Alt+F8")
    );
    assert_eq!(
        capture(
            &slint::SharedString::from(Key::Backspace),
            false,
            false,
            false,
            false
        )
        .as_deref(),
        Some("")
    );
    for (key, label) in [
        (Key::F13, "F13"),
        (Key::F14, "F14"),
        (Key::F15, "F15"),
        (Key::F16, "F16"),
        (Key::F17, "F17"),
        (Key::F18, "F18"),
    ] {
        assert_eq!(
            capture(&slint::SharedString::from(key), true, false, false, false),
            Some(format!("Ctrl+{label}"))
        );
    }
    for key in [Key::F19, Key::F24] {
        assert!(capture(&slint::SharedString::from(key), true, false, false, false).is_none());
    }
    for (plain, shifted, label) in [
        ("`", "~", "Backquote"),
        ("\\", "|", "Backslash"),
        ("[", "{", "BracketLeft"),
        ("]", "}", "BracketRight"),
        (",", "<", "Comma"),
        ("=", "+", "Equal"),
        ("-", "_", "Minus"),
        (".", ">", "Period"),
        ("'", "\"", "Quote"),
        (";", ":", "Semicolon"),
        ("/", "?", "Slash"),
    ] {
        assert_eq!(
            capture(plain, true, false, false, false),
            Some(format!("Ctrl+{label}"))
        );
        assert_eq!(
            capture(shifted, true, false, true, false),
            Some(format!("Ctrl+Shift+{label}"))
        );
    }
    assert!(
        capture(
            &slint::SharedString::from(Key::Control),
            true,
            false,
            false,
            false
        )
        .is_none()
    );
}

#[test]
#[ignore = "explicit isolated Win32 message test; no physical input"]
fn ordinary_panel_win32_buttons_use_their_own_coordinates() {
    use slint::winit_030::{
        WinitWindowAccessor, winit::platform::windows::EventLoopBuilderExtWindows,
    };
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_event_loop_builder({
            let mut builder = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
            builder.with_any_thread(true);
            builder
        })
        .with_winit_window_attributes_hook(|attributes| attributes.with_active(false))
        .select()
        .unwrap();
    let panel = ParityPanel::new().unwrap();
    panel.show().unwrap();
    panel.invoke_take_focus();
    eprintln!("panel: shown");
    fn check_step(weak: slint::Weak<ParityPanel>, step: usize) {
        let panel = weak.upgrade().unwrap();
        if step == 3 {
            panel
                .window()
                .with_winit_window(|window| window.set_visible(false));
            panel.hide().unwrap();
            slint::quit_event_loop().unwrap();
            return;
        }
        let handle = crate::ui::hwnd(panel.window()).expect("panel HWND");
        crate::native::repair_panel_pointer(handle).unwrap();
        let scale = panel.window().scale_factor();
        let packed = |x: f32, y: f32| {
            ((x * scale).round() as i16 as u16 as isize)
                | (((y * scale).round() as i16 as u16 as isize) << 16)
        };
        let (page, y) = [(1, 122.), (2, 160.), (3, 198.)][step];
        panel.set_page(4);
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
            SendMessageW(handle as _, 0x0200, 0, packed(700., 500.));
            SendMessageW(handle as _, 0x0201, 1, packed(44., y));
            SendMessageW(handle as _, 0x0202, 0, packed(44., y));
        }
        // Winit queues native input. Let its event loop deliver the messages
        // before checking Slint callbacks or sending another sequence.
        slint::Timer::single_shot(Duration::from_millis(60), move || {
            assert_eq!(
                weak.upgrade().unwrap().get_page(),
                page,
                "stale backend position must not redirect panel button"
            );
            check_step(weak, step + 1);
        });
    }
    let weak = panel.as_weak();
    slint::Timer::single_shot(Duration::from_millis(120), move || check_step(weak, 0));
    slint::run_event_loop().unwrap();
}

/// The settings page bound to a real draft, with no hotkey or startup registration.
fn settings_panel(pane: i32) -> (ParityPanel, tokio::runtime::Runtime) {
    let _window = crate::ui_test::window(1100, 760);
    let (host, _reply, _) = fixture();
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    let services = Services {
        host,
        runtime: runtime.handle().clone(),
        register: Rc::new(|_| Ok(())),
        notch,
        notch_ui: notch_ui.as_weak(),
    };
    Panel::bind(&panel, state, services);
    panel.global::<Theme>().set_reduced(true);
    panel.show().unwrap();
    panel.set_page(4);
    panel.set_pane(pane);
    panel.invoke_discard();
    crate::ui_test::settle(&panel);
    (panel, runtime)
}

#[test]
fn a_switch_works_on_the_first_click_after_discard() {
    use crate::ui_test::*;
    let (panel, _runtime) = settings_panel(0);
    let (at, width, height) = tab_to(&panel, "Download updates for me");
    let centre = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
    for round in 0..3 {
        click(&panel, centre);
        assert!(panel.get_dirty(), "round {round}: one click makes a draft");
        panel.invoke_discard();
        settle(&panel);
        assert!(!panel.get_dirty());
    }
    panel.hide().unwrap();
}

fn quiet(panel: &ParityPanel) -> (i32, i32, i32, i32) {
    let field = panel.global::<PanelData>().get_fields().iter().find(|field| field.key == "quiet_start").unwrap();
    (field.hour, field.minute, field.end_hour, field.end_minute)
}

#[test]
fn quiet_hours_are_one_switch_and_two_different_times() {
    let owner = Panel::new(&Settings { quiet_start: Some(23), quiet_start_min: 30, quiet_end: Some(6), ..Default::default() });
    let mut state = owner.borrow_mut();
    let row = |state: &Panel| settings::row(settings::SPECS.iter().find(|spec| spec.key == "quiet_start").unwrap(), &state.draft, &[]);
    assert!(row(&state).checked);
    state.edit("quiet_start", "off").unwrap();
    assert!(state.draft.value("quiet_start").is_null() && state.draft.value("quiet_end").is_null());
    assert!(!row(&state).checked);
    state.edit("quiet_start", "on").unwrap();
    assert!(!state.draft.dirty(), "off and on again brings the saved times back");
    let error = state.edit("quiet_end", "time=23:30").unwrap_err();
    assert!(error.contains("two different times"), "{error}");
    assert_eq!(state.draft.value("quiet_end"), 6, "the same time is refused");

    // A refused time stops Save once, so it is noticed, and then no longer blocks it.
    state.edit("sounds", "false").unwrap();
    state.errors.insert("quiet_end".into(), error.clone());
    assert_eq!(state.refused(), Some(error));
    assert_eq!(state.refused(), None);

    // Older settings can hold one end only, or the same time twice: both mean off.
    for (start, end) in [(Some(7), None), (None, Some(22)), (Some(9), Some(9)), (None, None)] {
        let saved = Settings { quiet_start: start, quiet_end: end, ..Default::default() };
        let owner = Panel::new(&saved);
        let mut state = owner.borrow_mut();
        assert!(!row(&state).checked);
        assert!(!state.draft.dirty() && state.draft.merged(&saved).is_ok());
        state.edit("quiet_start", "on").unwrap();
        assert!(row(&state).checked, "{start:?} {end:?}");
    }
}

#[test]
fn a_shortcut_row_has_one_switch_for_its_keys() {
    let owner = Panel::new(&Settings { dnd_hotkey: "ctrl+shift+arrowleft".into(), launch_hotkey: String::new(), ..Default::default() });
    let mut state = owner.borrow_mut();
    let row = |state: &Panel, key: &str| settings::row(settings::SPECS.iter().find(|spec| spec.key == key).unwrap(), &state.draft, &[]);
    let names: Vec<_> = row(&state, "dnd_hotkey").options.iter().collect();
    assert_eq!(names, ["Ctrl", "Shift", "←"]);
    state.edit("dnd_hotkey", "off").unwrap();
    assert_eq!(state.draft.value("dnd_hotkey"), "");
    state.edit("dnd_hotkey", "on").unwrap();
    assert!(!state.draft.dirty());
    assert!(!row(&state, "launch_hotkey").checked, "no keys means off");
    state.edit("launch_hotkey", "on").unwrap();
    assert_eq!(state.draft.value("launch_hotkey"), "ctrl+shift+t");
    assert!(row(&state, "launch_hotkey").checked);
    state.edit("launch_hotkey", "off").unwrap();
    assert_eq!(state.draft.value("launcher_enabled"), false);
    assert_eq!(state.draft.value("launch_hotkey"), "ctrl+shift+t", "the keys are kept for next time");
}

/// Every setting that had a control still has one, on its own row or as part of another.
#[test]
fn no_setting_lost_its_control() {
    for key in ["providers", "auto_start", "auto_update", "launcher_enabled", "launch_hotkey", "agents_hotkey", "monitor", "edge", "notch_on_hover", "theme", "accent",
        "notch_theme", "notch_surface", "notch_solid", "notch_own", "notch_accent", "reduce_motion", "lyrics_online", "sounds", "notifications_inside_notch", "toast_when_fullscreen", "dnd_hotkey",
        "quiet_start", "quiet_end", "follow_quiet_time", "questions_mode", "takeover_secs", "request_popup_secs", "dt_views", "dt_rows_day",
        "dt_rows_week", "dt_rows_month", "dt_notes", "dt_glance", "dt_glance_kind", "dt_alert_target", "daily_target", "end_of_day", "start_of_day",
        "work_days", "holidays", "half_days"] {
        assert!(settings::SPECS.iter().any(|spec| spec.key == key), "{key}");
    }
}

/// Clicking a side of a screen picks both the screen and the side.
#[test]
fn the_screen_picture_sets_monitor_and_edge() {
    use crate::ui_test::*;
    let (panel, _runtime) = settings_panel(1);
    let owner = Panel::new(&Settings::default());
    let draft = Draft::new(&Settings::default());
    let spec = settings::SPECS.iter().find(|spec| spec.key == "edge").unwrap();
    let screens = ["Dell".to_string(), "LG".to_string()];
    let data = panel.global::<PanelData>();
    data.set_fields(settings::model(vec![settings::row(spec, &draft, &screens)]));
    let edits = Rc::new(RefCell::new(Vec::new()));
    let log = edits.clone();
    data.on_edit(move |key, value| {
        log.borrow_mut().push(format!("{key} {value}"));
        owner.borrow_mut().edit(&key, &value).unwrap();
    });
    let (at, width, height) = tab_to(&panel, "LG: Right");
    click(&panel, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
    assert_eq!(*edits.borrow(), ["monitor @1", "edge @1"]);
    // A saved screen that is gone falls back to the first, like the notch itself.
    let mut draft = draft;
    draft.edit("monitor", json!(4));
    assert!(settings::row(spec, &draft, &screens).choices.row_data(0).unwrap().selected);
    panel.hide().unwrap();
}

#[test]
fn times_are_said_the_way_people_plan() {
    use chrono::TimeZone;
    let at = |day, hour, minute| chrono::Local.with_ymd_and_hms(2026, 12, day, hour, minute, 0).unwrap();
    let now = at(24, 10, 0);
    assert_eq!(reset(None, now, true), "");
    assert_eq!(reset(Some(at(24, 9, 0).timestamp()), now, true), "Resets now");
    assert_eq!(reset(Some(at(24, 14, 5).timestamp()), now, true), "Resets at 14:05");
    assert_eq!(reset(Some(at(24, 14, 5).timestamp()), now, false), "Resets at 2:05 PM");
    assert_eq!(reset(Some(at(28, 9, 0).timestamp()), now, true), "Resets Mon 09:00");
    assert_eq!(moment(at(2, 9, 0), now, true), "2 Dec 09:00");
    assert_eq!([age(20_000), age(180_000), age(7_200_000), age(90_000_000)], ["just now", "3 min ago", "2 h ago", "yesterday"]);
}

#[test]
fn time_picker_starts_on_the_hour_and_escape_returns_to_its_button() {
    use crate::ui_test::*;
    let (panel, _runtime) = settings_panel(4);
    tab_to(&panel, "Quiet hours");
    key(&panel, " ");
    assert!(panel.get_dirty(), "one switch turns quiet hours on");
    tab_to(&panel, "Pick start time");
    key(&panel, " ");
    assert_eq!((popups(&panel), focused_label(&panel).as_str()), (1, "Hour"));
    key(&panel, Key::Tab);
    assert_eq!(focused_label(&panel), "Minute");
    key(&panel, Key::Escape);
    assert_eq!((popups(&panel), focused_label(&panel).as_str()), (0, "Pick start time"));
    assert_eq!(quiet(&panel), (22, 0, 7, 0), "Escape changes nothing");
    key(&panel, " ");
    key(&panel, Key::DownArrow);
    key(&panel, Key::Tab);
    for _ in 0..3 {
        key(&panel, Key::DownArrow);
    }
    tab_to(&panel, "Set");
    key(&panel, " ");
    assert_eq!(quiet(&panel), (23, 3, 7, 0));
    panel.hide().unwrap();
}

/// Pictures for a person to look at: target/native/redesign/window-*.png.
#[test]
fn the_window_renders_every_page_state_and_size() {
    use crate::ui_test as person;
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let (host, _reply, _) = fixture();
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    let services = Services {
        host: host.clone(),
        runtime: runtime.handle().clone(),
        register: Rc::new(|_| Ok(())),
        notch: notch.clone(),
        notch_ui: notch_ui.as_weak(),
    };
    Panel::bind(&panel, state.clone(), services);
    panel.show().unwrap();
    let window = windows.borrow().last().unwrap().clone();
    let data = panel.global::<PanelData>();
    data.set_release_loading(false);
    data.set_release_status("".into());
    data.set_releases(settings::model(crate::panel_services::release_rows(&json!([
        {"version":"0.1.5","current":true,"date":"2026-12-01","notes":"n"},
        {"version":"0.1.4","current":false,"date":"2026-11-28","notes":"n","download":"d"}
    ]))));
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    let shot = |name: &str, width: u32, height: u32| {
        render(&window, 1., width, height, Some(&folder.join(format!("window-{name}.png"))));
    };
    with(&host, |s| {
        let session = s.sessions.get_mut("claude:session-2").unwrap();
        session.attention = true;
        session.context_tokens = Some(120_000);
        s.sessions.get_mut("claude:session-4").unwrap().compact_queued = true;
        let done = s.sessions.get_mut("claude:session-6").unwrap();
        done.state = "done".into();
        done.last_event_ms -= 180_000;
        done.activity = "Added the retry and its test. All 42 tests pass.".into();
        s.usage.get_mut("codex").unwrap().windows[0].used_percent = 97.;
        let named = s.sessions.get_mut("codex:session-5").unwrap();
        named.name = "Fix the login redirect on slow connections and add a test for it".into();
        named.activity = "Running cargo test".into();
        s.sessions.get_mut("codex:session-3").unwrap().action_error = Some("The terminal for this session is closed.".into());
    });
    let names = ["inbox", "sessions", "usage", "alerts", "general", "appearance", "notifications", "desktime", "connections", "about"];
    for dark in [true, false] {
        with(&host, |s| s.settings.theme = if dark { "dark" } else { "light" }.into());
        let theme = if dark { "dark" } else { "light" };
        for (index, name) in names.into_iter().enumerate() {
            let index = index as i32;
            panel.set_page(index.min(4));
            panel.set_pane([0, 1, 4, 5, 6, 7][(index - 4).max(0) as usize]);
            state.borrow_mut().tick(&panel, &host, &notch);
            panel.global::<Theme>().set_reduced(true);
            shot(&format!("{name}-{theme}"), 1100, 760);
            shot(&format!("{name}-{theme}-small"), 900, 580);
        }
        window.set_size(slint::PhysicalSize::new(1100, 760));

        // Sessions with nothing waiting: the list itself, one row under the pointer.
        let requests = panel.global::<NotchData>().get_requests();
        panel.global::<NotchData>().set_requests(Default::default());
        panel.set_page(1);
        window.dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(500., 160.) });
        std::thread::sleep(Duration::from_millis(5));
        shot(&format!("sessions-hover-{theme}"), 1100, 760);
        shot(&format!("sessions-hover-{theme}-small"), 900, 580);
        window.set_size(slint::PhysicalSize::new(1100, 760));
        person::tab_to(&panel, "Compact");
        std::thread::sleep(Duration::from_millis(460));
        shot(&format!("sessions-focus-{theme}"), 1100, 760);
        person::tab_to(&panel, "Cancel compact");
        std::thread::sleep(Duration::from_millis(460));
        shot(&format!("sessions-queued-{theme}"), 1100, 760);
        person::tab_to(&panel, "Close session");
        person::key(&panel, " ");
        shot(&format!("close-session-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        panel.set_page(0);
        panel.global::<NotchData>().set_pending_count(0);
        shot(&format!("inbox-empty-{theme}"), 1100, 760);
        panel.global::<NotchData>().set_requests(requests);

        window.set_size(slint::PhysicalSize::new(1100, 760));
        panel.set_page(3);
        let alerts = data.get_alerts();
        data.set_alerts(Default::default());
        shot(&format!("alerts-empty-{theme}"), 1100, 760);
        data.set_alerts(alerts);
        panel.set_page(1);
        let rows = panel.get_session_rows();
        let waiting = panel.global::<NotchData>().get_requests();
        panel.global::<NotchData>().set_requests(Default::default());
        panel.set_session_rows(Default::default());
        panel.set_session_count(0);
        shot(&format!("sessions-empty-{theme}"), 1100, 760);
        panel.set_session_rows(rows);
        panel.global::<NotchData>().set_requests(waiting);
        panel.set_page(4);
        panel.set_pane(6);
        data.set_claude_hooks(true);
        data.set_codex_hooks(true);
        shot(&format!("connections-on-{theme}"), 1100, 760);
        panel.set_page(4);
        panel.set_pane(1);
        state.borrow_mut().set_monitors(&panel, vec!["DELL U2723QE".into(), "Built-in display".into(), "LG ULTRAWIDE".into()]);
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("screens-{theme}"), 1100, 760);
        shot(&format!("screens-{theme}-small"), 900, 580);
        window.set_size(slint::PhysicalSize::new(1100, 760));
        person::tab_to(&panel, "LG ULTRAWIDE: Left");
        shot(&format!("screens-focus-{theme}"), 1100, 760);
        state.borrow_mut().set_monitors(&panel, vec!["Display 1".into()]);
        panel.set_pane(4);
        data.invoke_edit("quiet_start".into(), "on".into());
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("quiet-{theme}"), 1100, 760);
        data.invoke_edit("quiet_end".into(), "time=22:00".into());
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("quiet-error-{theme}"), 1100, 760);
        shot(&format!("quiet-error-{theme}-small"), 900, 580);
        window.set_size(slint::PhysicalSize::new(1100, 760));
        panel.invoke_discard();
        person::settle(&panel);
        person::tab_to(&panel, "Change keys: Keys for Do not disturb");
        person::key(&panel, " ");
        shot(&format!("recording-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        data.invoke_edit("request_popup_secs".into(), "0".into());
        panel.global::<Theme>().set_reduced(true);
        data.set_settings_y(-400.);
        shot(&format!("notifications-end-{theme}"), 1100, 760);
        data.set_settings_y(0.);
        panel.invoke_discard();
        panel.set_pane(0);
        data.invoke_edit("auto_update".into(), "false".into());
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("draft-{theme}"), 1100, 760);
        shot(&format!("draft-{theme}-small"), 900, 580);
        window.set_size(slint::PhysicalSize::new(1100, 760));
        person::tab_to(&panel, "Show");
        person::key(&panel, " ");
        shot(&format!("menu-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        panel.invoke_request_close();
        shot(&format!("save-changes-{theme}"), 1100, 760);
        panel.invoke_cancel_modal();
        panel.set_status("Not saved: Another app already uses Ctrl + Alt + D. Pick different keys or turn this off.".into());
        shot(&format!("draft-error-{theme}"), 1100, 760);
        panel.invoke_discard();
        panel.set_status("Saved".into());
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("saved-{theme}"), 1100, 760);
        panel.set_status("".into());
        panel.set_pane(4);
        person::settle(&panel);
        data.invoke_edit("quiet_start".into(), "on".into());
        panel.global::<Theme>().set_reduced(true);
        person::tab_to(&panel, "Pick end time");
        person::key(&panel, " ");
        shot(&format!("time-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        data.set_clock_24(false);
        person::key(&panel, " ");
        shot(&format!("time-12h-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        data.set_clock_24(true);
        panel.invoke_discard();
        panel.set_pane(5);
        person::settle(&panel);
        person::tab_to(&panel, "Add a date: Holidays");
        person::key(&panel, " ");
        shot(&format!("calendar-{theme}"), 1100, 760);
        person::key(&panel, Key::Escape);
        for day in ["2027-01-01", "2027-01-26", "2027-08-15", "2027-10-02", "2027-12-25", "2027-12-26"] {
            data.invoke_edit("holidays".into(), day.into());
        }
        panel.global::<Theme>().set_reduced(true);
        shot(&format!("dates-{theme}"), 1100, 760);
        panel.invoke_discard();
        data.set_report_open(true);
        person::settle(&panel);
        shot(&format!("report-short-{theme}"), 1100, 760);
        data.invoke_action("manual-report".into(), "".into());
        shot(&format!("report-{theme}"), 1100, 760);
        shot(&format!("report-{theme}-small"), 900, 580);
        panel.invoke_cancel_modal();
        data.set_report_fields(false);
    }
    let theme = panel.global::<Theme>();
    theme.set_dark(true);
    theme.set_reduced(true);
    theme.set_contrast_bg(slint::Color::from_rgb_u8(0, 0, 0));
    theme.set_contrast_fg(slint::Color::from_rgb_u8(255, 255, 255));
    theme.set_contrast_accent(slint::Color::from_rgb_u8(26, 235, 255));
    theme.set_contrast_accent_ink(slint::Color::from_rgb_u8(0, 0, 0));
    theme.set_high_contrast(true);
    window.set_size(slint::PhysicalSize::new(1100, 760));
    for (page, pane, name) in [(1, 0, "sessions"), (2, 0, "usage"), (4, 1, "appearance"), (4, 4, "notifications")] {
        panel.set_page(page);
        panel.set_pane(pane);
        shot(&format!("contrast-{name}"), 1100, 760);
    }
    panel.hide().unwrap();
}

/// Compact can be cancelled, so it runs at once; closing ends a process, so it asks.
#[test]
fn a_session_row_acts_in_one_click_and_only_closing_asks() {
    use crate::ui_test::*;
    let _window = window(1100, 760);
    let panel = ParityPanel::new().unwrap();
    panel.global::<Theme>().set_reduced(true);
    panel.set_page(1);
    panel.set_session_rows(settings::model(vec![NotchSession {
        key: "claude:one".into(),
        provider: "claude".into(),
        name: "nubi".into(),
        ..Default::default()
    }]));
    panel.set_session_count(1);
    let done = Rc::new(RefCell::new(Vec::new()));
    let log = done.clone();
    panel.global::<PanelData>().on_action(move |action, key| log.borrow_mut().push(format!("{action} {key}")));
    panel.show().unwrap();
    settle(&panel);
    for (label, action) in [
        ("Open terminal: nubi", "jump claude:one"),
        ("Copy path", "copy-session-path claude:one"),
        ("New terminal", "new claude:one"),
        ("Compact", "compact claude:one"),
    ] {
        let (at, _, height) = tab_to(&panel, label);
        done.borrow_mut().clear();
        click(&panel, slint::LogicalPosition::new(at.x + 12., at.y + height / 2.));
        assert_eq!(*done.borrow(), [action]);
    }
    let (at, width, height) = tab_to(&panel, "Close session");
    done.borrow_mut().clear();
    click(&panel, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
    assert!(done.borrow().is_empty());
    assert_eq!(panel.get_confirmation_key(), "claude:one");
    key(&panel, Key::Escape);
    assert_eq!(panel.get_confirmation_key(), "");
    panel.hide().unwrap();
}

/// Tab moves to a control below the edge of the page: the page follows, for every row.
#[test]
fn tab_scrolls_each_control_into_view() {
    use crate::ui_test::*;
    let (panel, _runtime) = settings_panel(4);
    panel.window().dispatch_event(WindowEvent::Resized { size: slint::LogicalSize::new(900., 580.) });
    panel.window().set_size(slint::PhysicalSize::new(900, 580));
    settle(&panel);
    let mut last = Vec::new();
    for _ in 0..30 {
        key(&panel, Key::Tab);
        settle(&panel);
        let label = focused_label(&panel);
        if ["Answer Claude's questions in Nubi", "Ask in the terminal after"].contains(&label.as_str()) {
            last.push((label, panel.global::<PanelData>().get_settings_y()));
        }
    }
    assert_eq!(last.len(), 2, "{last:?}");
    assert!(last[1].1 < last[0].1 && last[0].1 < 0., "{last:?}");
    panel.hide().unwrap();
}

/// A page glides in once and then costs nothing: no animation may run at rest.
#[test]
fn a_page_arrives_and_then_rests() {
    use crate::ui_test::*;
    let _window = window(1100, 760);
    let panel = ParityPanel::new().unwrap();
    panel.show().unwrap();
    settle(&panel);
    for reduced in [false, true] {
        panel.global::<Theme>().set_reduced(reduced);
        for (page, pane) in [(1, 0), (4, 1), (2, 1), (4, 7)] {
            panel.set_page(page);
            panel.set_pane(pane);
            settle(&panel);
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(350));
                settle(&panel);
            }
            settle(&panel);
            assert!(!panel.window().has_active_animations(), "page {page}, reduced motion {reduced}");
        }
    }
    panel.hide().unwrap();
}

/// Owner: "that's what seamless is". A switch may add rows or the save bar, but it stays under a pointer that does not move.
#[test]
fn still_pointer_in_the_window() {
    use crate::ui_test::*;
    let (panel, _runtime) = settings_panel(0);
    let (mut tried, mut moved) = (0, Vec::new());
    for pane in 0..6 {
        panel.set_pane(pane);
        panel.invoke_discard();
        settle(&panel);
        settle(&panel);
        let mut seen = Vec::new();
        for _ in 0..60 {
            key(&panel, Key::Tab);
            settle(&panel);
            let Some(control) = focused_control(&panel) else { continue };
            if !control.checkable {
                continue;
            }
            if seen.contains(&control.label) {
                break;
            }
            seen.push(control.label.clone());
            tried += 1;
            let point = control.middle();
            for _ in 0..2 {
                click(&panel, point);
                settle(&panel);
                settle(&panel);
                match focused_control(&panel) {
                    Some(now) if now.label == control.label && now.holds(point) => {}
                    now => moved.push(format!("page {pane}: {:?} was at {point:?}, now {now:?}", control.label)),
                }
            }
        }
    }
    panel.hide().unwrap();
    assert!(tried >= 15, "only {tried} controls were tried");
    assert!(moved.is_empty(), "{} of {tried} moved away\n{}", moved.len(), moved.join("\n"));
}
