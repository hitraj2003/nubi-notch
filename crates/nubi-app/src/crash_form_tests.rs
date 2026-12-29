//! "See the report" opens the About form with the crash already written in it.
use super::*;

#[test]
fn see_the_report_opens_the_filled_form() {
    let window = crate::ui_test::window(1100, 760);
    let (host, _reply, _) = fixture();
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    let services = Services { host, runtime: runtime.handle().clone(), register: Rc::new(|_| Ok(())), notch, notch_ui: notch_ui.as_weak() };
    Panel::bind(&panel, state.clone(), services);
    panel.show().unwrap();
    crate::crash::pend_for_test(crate::crash::Facts {
        kind: "panic".into(),
        file: r"crates\nubi-app\src\notch.rs".into(),
        line: 214,
        message: "index out of bounds: the len is 2 but the index is 2".into(),
        thread: "main".into(),
        version: "0.1.6".into(),
        windows: "10.0.26100".into(),
        at_ms: 1_800_000_000_000,
        ..Default::default()
    });
    crate::crash::open_form(&panel, &state);
    let data = panel.global::<PanelData>();
    assert!(data.get_report_open() && data.get_report_fields());
    assert_eq!((panel.get_page(), panel.get_pane()), (4, 7));
    let rows: Vec<_> = data.get_report_rows().iter().collect();
    let logs = rows.iter().find(|row| row.key == "report:logs").expect("what Nubi wrote down");
    assert!(logs.value.contains(r"notch.rs:214"));
    assert_eq!(rows.iter().find(|row| row.key == "report:area").unwrap().value, "Other");

    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    let screen = window;
    for (theme, dark) in [("dark", true), ("light", false)] {
        panel.global::<Theme>().set_dark(dark);
        panel.global::<Theme>().set_reduced(true);
        crate::ui_test::settle(&panel);
        data.set_report_y(0.);
        render(&screen, 1., 1100, 1100, Some(&folder.join(format!("crash-form-{theme}.png"))));
        // The end of the form: what Nubi wrote down.
        data.set_report_y(-2000.);
        crate::ui_test::settle(&panel);
        data.set_report_y(-260.);
        render(&screen, 1., 1100, 1100, Some(&folder.join(format!("crash-form-end-{theme}.png"))));
    }
    // Without a crash there is no such box.
    assert!(!crate::panel_services::report_rows(&Default::default()).iter().any(|row| row.key == "report:logs"));
    panel.hide().unwrap();
}
