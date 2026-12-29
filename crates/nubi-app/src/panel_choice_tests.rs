//! What Windows is told about the open choice list, against where it is drawn.
use super::*;
use crate::ui_test::{click, key, popups, settle, tab_to};
use i_slint_core::{accessibility::accessible_descendents, window::PopupWindowLocation};
use slint::private_unstable_api::re_exports::{AccessibleStringProperty, ItemRc, WindowInner};
use slint::{platform::Key, Model};

type Choice = (String, slint::LogicalPosition, f32, f32);

fn walk(item: ItemRc, location: (f32, f32), found: &mut Vec<Choice>) {
    if let Some(label) = item.accessible_string_property(AccessibleStringProperty::Label).filter(|label| !label.is_empty()) {
        let area = item.geometry();
        let at = item.map_to_window(area.origin);
        found.push((label.into(), slint::LogicalPosition::new(at.x + location.0, at.y + location.1), area.width(), area.height()));
    }
    for child in accessible_descendents(&item) {
        walk(child, location, found);
    }
}

/// Label, top left and size of every choice, computed as the winit backend computes them for Windows.
fn boxes(panel: &ParityPanel) -> Vec<Choice> {
    let mut found = Vec::new();
    for popup in WindowInner::from_pub(panel.window()).active_popups().iter() {
        let PopupWindowLocation::ChildWindow(location) = popup.location else { panic!("offscreen popups are drawn in the window") };
        walk(ItemRc::new_root(popup.component.clone()), (location.x, location.y), &mut found);
    }
    found
}

/// The open list's choice called `name` must answer to a click just inside each edge of its box.
fn box_is_the_row(panel: &ParityPanel, chosen: &Rc<RefCell<Vec<String>>>, name: &str, index: usize, open: &dyn Fn()) {
    for edge in [2., -2.] {
        open();
        let found: Vec<_> = boxes(panel).into_iter().filter(|row| row.0 == name).collect();
        assert_eq!(found.len(), 1, "one box for {name}: {found:?}");
        let (at, width, height) = (found[0].1, found[0].2, found[0].3);
        assert_eq!(height, 32.);
        let y = if edge > 0. { at.y + edge } else { at.y + height + edge };
        chosen.borrow_mut().clear();
        click(panel, slint::LogicalPosition::new(at.x + width / 2., y));
        assert_eq!(*chosen.borrow(), [format!("@{index}")], "{name}, {edge}px from the edge of its box");
        assert_eq!(popups(panel), 0);
    }
}

#[test]
fn a_choice_is_reported_where_it_is_drawn() {
    let (panel, _runtime) = settings_panel(0);
    let chosen = Rc::new(RefCell::new(Vec::new()));
    let seen = chosen.clone();
    panel.global::<PanelData>().on_edit(move |_, value| seen.borrow_mut().push(value.to_string()));
    let open = || {
        tab_to(&panel, "Show");
        key(&panel, " ");
        settle(&panel);
        assert_eq!(popups(&panel), 1);
    };
    box_is_the_row(&panel, &chosen, "Claude and Codex", 0, &open);
    box_is_the_row(&panel, &chosen, "Codex", 2, &open);

    // A list longer than its window, scrolled to the end.
    let fields = panel.global::<PanelData>().get_fields();
    let row = (0..fields.row_count()).find(|&row| fields.row_data(row).unwrap().key == "providers").unwrap();
    let mut field = fields.row_data(row).unwrap();
    let names: Vec<slint::SharedString> = (0..20).map(|index| format!("Choice {index}").into()).collect();
    field.options = settings::model(names);
    fields.set_row_data(row, field);
    settle(&panel);
    let scrolled = || {
        open();
        key(&panel, Key::End);
    };
    box_is_the_row(&panel, &chosen, "Choice 19", 19, &scrolled);
    box_is_the_row(&panel, &chosen, "Choice 14", 14, &scrolled);

    // A choice far down the list is in view when the list opens.
    let mut field = fields.row_data(row).unwrap();
    field.selected = 15;
    fields.set_row_data(row, field);
    settle(&panel);
    box_is_the_row(&panel, &chosen, "Choice 15", 15, &open);
}
