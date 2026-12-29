use super::*;
use crate::ui_test::{click, controls, focused_label, key, settle, tab_to, Control};
use slint::platform::Key;

fn connections() -> (ParityPanel, tokio::runtime::Runtime, Rc<RefCell<Vec<String>>>) {
    let (panel, runtime) = settings_panel(6);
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

#[test]
fn gmail_connects_with_one_click_and_asks_before_it_goes() {
    let (panel, _runtime, calls) = connections();
    let data = panel.global::<PanelData>();
    assert!(find(&controls(&panel), "Gmail connection").is_none(), "a version that is not registered cannot connect");
    data.set_gmail_state("off".into());
    settle(&panel);
    click(&panel, find(&controls(&panel), "Gmail connection").unwrap().middle());
    data.set_gmail_state("signing".into());
    settle(&panel);
    click(&panel, find(&controls(&panel), "Cancel").unwrap().middle());
    data.set_gmail_state("on".into());
    settle(&panel);
    click(&panel, find(&controls(&panel), "Gmail connection").unwrap().middle());
    assert_eq!(calls.borrow().len(), 2, "off asks first");
    // For the eye: both groups, one with its question open.
    data.set_slack_state("again".into());
    data.set_slack_detail("The sign-in ran out".into());
    settle(&panel);
    let shot = panel.window().take_snapshot().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec()).unwrap().save(folder.join("connections.png")).unwrap();
    assert_eq!(focused_label(&panel), "Keep on");
    click(&panel, find(&controls(&panel), "Turn off").unwrap().middle());
    assert_eq!(*calls.borrow(), ["connect gmail", "disconnect gmail", "disconnect gmail"]);
}
