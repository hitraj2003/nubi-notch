use super::*;
use crate::ui_test::{click, controls, focused_label, key, settle, tab_to, Control};
use slint::platform::Key;

fn connections() -> (ParityPanel, tokio::runtime::Runtime, Rc<RefCell<Vec<String>>>) {
    page(6)
}
fn page(pane: i32) -> (ParityPanel, tokio::runtime::Runtime, Rc<RefCell<Vec<String>>>) {
    let (panel, runtime) = settings_panel(pane);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    // Nothing here may reach the settings files of this PC.
    panel.global::<PanelData>().on_action(move |action, id| {
        if action != "reveal-focus" {
            seen.borrow_mut().push(format!("{action} {id}"));
        }
    });
    panel.global::<PanelData>().set_claude_hooks(true);
    panel.global::<PanelData>().set_codex_hooks(true);
    settle(&panel);
    (panel, runtime, calls)
}
fn find(all: &[Control], label: &str) -> Option<Control> {
    all.iter().find(|control| control.label == label).cloned()
}

#[test]
fn turning_a_connection_off_asks_first_in_the_same_row() {
    let (panel, _runtime, calls) = connections();
    let switch = find(&controls(&panel), "Claude connection").unwrap();
    let below = find(&controls(&panel), "Codex connection").unwrap().at;

    click(&panel, switch.middle());
    assert!(calls.borrow().is_empty(), "one click changes nothing");
    assert_eq!(focused_label(&panel), "Keep on");
    let asked = controls(&panel);
    let keep = find(&asked, "Keep on").unwrap();
    assert!(keep.holds(switch.middle()), "Keep on stands where the switch was");
    assert!(!find(&asked, "Turn off").unwrap().holds(switch.middle()));
    assert!(find(&asked, "Claude connection").is_none());
    assert_eq!(find(&asked, "Codex connection").unwrap().at, below, "the row keeps its height");
    // A second click under the resting pointer keeps it on.
    click(&panel, switch.middle());
    assert!(calls.borrow().is_empty());
    assert!(find(&controls(&panel), "Turn off").is_none());

    click(&panel, switch.middle());
    click(&panel, find(&controls(&panel), "Turn off").unwrap().middle());
    assert_eq!(*calls.borrow(), ["hooks claude"]);
    assert!(find(&controls(&panel), "Keep on").is_none());
}

#[test]
fn the_connection_question_works_with_keys_and_is_left_behind() {
    let (panel, _runtime, calls) = connections();
    tab_to(&panel, "Claude connection");
    key(&panel, " ");
    assert_eq!(focused_label(&panel), "Keep on");
    key(&panel, Key::Escape);
    assert_eq!(focused_label(&panel), "Claude connection", "the keyboard stays where it was");
    // One question at a time.
    key(&panel, " ");
    let codex = find(&controls(&panel), "Codex connection").unwrap();
    click(&panel, codex.middle());
    let asked = controls(&panel);
    assert_eq!(asked.iter().filter(|control| control.label == "Keep on").count(), 1);
    assert!(find(&asked, "Claude connection").is_some());
    // Leaving the page cancels.
    panel.set_pane(0);
    settle(&panel);
    panel.set_pane(6);
    settle(&panel);
    assert!(find(&controls(&panel), "Keep on").is_none());
    assert!(calls.borrow().is_empty());
}

#[test]
fn turning_a_connection_on_is_one_click() {
    let (panel, _runtime, calls) = connections();
    panel.global::<PanelData>().set_codex_hooks(false);
    settle(&panel);
    let switch = find(&controls(&panel), "Codex connection").unwrap();
    click(&panel, switch.middle());
    assert_eq!(*calls.borrow(), ["hooks codex"]);
}

#[test]
fn connection_question_pictures() {
    let (panel, _runtime, _calls) = connections();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    tab_to(&panel, "Claude connection");
    key(&panel, " ");
    for dark in [false, true] {
        panel.global::<Theme>().set_dark(dark);
        for (width, height) in [(900, 580), (1100, 760)] {
            panel.window().set_size(slint::PhysicalSize::new(width, height));
            settle(&panel);
            let picture = panel.window().take_snapshot().unwrap();
            let theme = if dark { "dark" } else { "light" };
            let path = folder.join(format!("connections-ask-{theme}-{width}.png"));
            image::save_buffer(path, picture.as_bytes(), picture.width(), picture.height(), image::ColorType::Rgba8).unwrap();
        }
    }
}

fn picture_of(panel: &ParityPanel, name: &str) {
    settle(panel);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    let shot = panel.window().take_snapshot().unwrap();
    image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec()).unwrap().save(folder.join(name)).unwrap();
}
fn a_phone(data: &PanelData) {
    data.set_phone_state("on".into());
    data.set_phone_detail("On, from anywhere".into());
    data.set_phones(crate::panel_settings::model(vec![crate::PanelPhone { id: "a1".into(), name: "My iPhone".into(), detail: "Used 2 minutes ago, on your Wi-Fi".into() }]));
}

#[test]
fn a_phone_is_added_with_a_picture_and_removed_after_a_question() {
    let (panel, _runtime, calls) = page(8);
    let data = panel.global::<PanelData>();
    assert!(find(&controls(&panel), "Show the code").is_none(), "off: there is nothing to add to");
    a_phone(&data);
    settle(&panel);
    click(&panel, find(&controls(&panel), "Show the code").unwrap().middle());
    let code = format!("nubi:{}:ABCDEFGHJKLMNPQR", "0".repeat(64));
    data.set_phone_picture(crate::phone::picture(&code).unwrap());
    data.set_phone_typed(crate::phone::typed(&code).into());
    data.set_phone_code(code.clone().into());
    panel.window().set_size(slint::PhysicalSize::new(1100, 900));
    picture_of(&panel, "phone-code.png");
    click(&panel, find(&controls(&panel), "Copy the code").unwrap().middle());
    click(&panel, find(&controls(&panel), "Remove My iPhone").unwrap().middle());
    assert_eq!(calls.borrow().len(), 2, "removing asks first");
    click(&panel, find(&controls(&panel), "Yes, remove My iPhone").unwrap().middle());
    assert_eq!(*calls.borrow(), ["phone-code ".to_string(), format!("copy {code}"), "phone-remove a1".into()]);
}

#[test]
fn the_phone_page_opens_from_connections_and_leads_back() {
    let (panel, _runtime, calls) = connections();
    let data = panel.global::<PanelData>();
    assert!(find(&controls(&panel), "Open the Phone page").is_none(), "off: nothing to open");
    a_phone(&data);
    data.set_development(true);
    data.set_settings_y(-260.);
    settle(&panel);
    click(&panel, find(&controls(&panel), "Open the Phone page").unwrap().middle());
    assert_eq!(panel.get_pane(), 8);
    settle(&panel);
    click(&panel, find(&controls(&panel), "Change the folders for new agents").unwrap().middle());
    assert_eq!((panel.get_pane(), calls.borrow().last().unwrap().as_str()), (9, "phone-folders "));
    let folder = |name: &str, on| crate::PanelFolder { name: name.into(), path: format!("C:\\Work\\{name}").into(), on };
    data.set_phone_folders(crate::panel_settings::model(vec![folder("invoices", true), folder("website", false)]));
    settle(&panel);
    click(&panel, find(&controls(&panel), "website, C:\\Work\\website").unwrap().middle());
    assert_eq!(calls.borrow().last().unwrap(), "phone-folder C:\\Work\\website");
    picture_of(&panel, "phone-folders.png");
    for pane in [8, 6] {
        click(&panel, find(&controls(&panel), "Back").unwrap().middle());
        settle(&panel);
        assert_eq!(panel.get_pane(), pane);
    }
    assert!(find(&controls(&panel), "Back").is_none());
}

#[test]
fn the_wifi_line_shows_only_while_windows_blocks() {
    let (panel, _runtime, calls) = page(8);
    let data = panel.global::<PanelData>();
    a_phone(&data);
    settle(&panel);
    assert!(find(&controls(&panel), "Allow").is_none());
    data.set_phone_start(false);
    settle(&panel);
    assert!(find(&controls(&panel), "Change the folders for new agents").is_none(), "only when starting agents is on");
    for built in ["Start new agents", "Terminal"] {
        assert!(find(&controls(&panel), built).is_some(), "{built}");
    }
    for later in ["Change rules and memory", "Unlock this PC"] {
        assert!(find(&controls(&panel), later).is_none(), "{later}");
    }
    data.set_phone_wifi("closed".into());
    let did = |text: &str, time: &str| crate::PanelDid { text: text.into(), time: time.into() };
    data.set_phone_did(crate::panel_settings::model(vec![did("Allowed a command in website", "13:04"), did("Answered billing-api", "11:30")]));
    settle(&panel);
    click(&panel, find(&controls(&panel), "Allow").unwrap().middle());
    click(&panel, find(&controls(&panel), "Allow commands").unwrap().middle());
    assert_eq!(*calls.borrow(), ["phone-wifi ", "phone-can allow"]);
    for dark in [false, true] {
        panel.global::<Theme>().set_dark(dark);
        for (width, height) in [(900, 580), (1100, 760)] {
            panel.window().set_size(slint::PhysicalSize::new(width, height));
            picture_of(&panel, &format!("phone-{}-{width}.png", if dark { "dark" } else { "light" }));
        }
    }
}
