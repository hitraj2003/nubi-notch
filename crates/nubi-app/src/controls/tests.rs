use crate::{ui_test::*, ControlTile, ControlsData, MediaData, NotchWindow, OutputDevice, Theme};
use slint::{platform::Key, ComponentHandle, LogicalPosition, VecModel};
use std::{cell::RefCell, rc::Rc};

fn tile(id: &str, name: &str, at: i32, toggle: bool, available: bool, sub: &str) -> ControlTile {
    ControlTile {
        id: id.into(),
        name: name.into(),
        icon: "wifi".into(),
        shown: true,
        toggle,
        available,
        sub: sub.into(),
        col: at % 8,
        row: at / 8,
        w: 2,
        h: if id == "vol" { 2 } else { 1 },
        value: 50.,
        ..Default::default()
    }
}

/// A notch open on Controls, with taps recorded instead of reaching Windows.
fn surface() -> (NotchWindow, Rc<RefCell<Vec<String>>>) {
    let _window = window(720, 700);
    let ui = NotchWindow::new().unwrap();
    ui.global::<Theme>().set_reduced(true);
    let tiles = vec![
        tile("wifi", "Wi-Fi", 0, true, true, "Off"),
        tile("rotate", "Rotation lock", 2, true, false, "Not available"),
        tile("output", "Sound output", 4, false, true, "Speakers"),
        tile("vol", "Volume", 6, false, true, ""),
    ];
    let log = Rc::new(RefCell::new(Vec::new()));
    let data = ui.global::<ControlsData>();
    data.set_tiles(Rc::new(VecModel::from(tiles)).into());
    let taps = log.clone();
    data.on_toggle(move |id| taps.borrow_mut().push(id.to_string()));
    let taps = log.clone();
    let weak = ui.as_weak();
    // The list opens under the tiles, which are all in the first row, so none of them moves from under the pointer.
    data.set_list_row(1);
    data.set_fold_list_row(1);
    data.on_open_list(move |kind, tile| { let ui = weak.unwrap(); let data = ui.global::<ControlsData>(); data.set_list(kind); data.set_list_tile(tile); });
    data.on_set_value(move |id, value| taps.borrow_mut().push(format!("{id}={value}")));
    let device = |id: &str, default| OutputDevice { id: id.into(), name: id.into(), default, ..Default::default() };
    ui.global::<MediaData>().set_devices(Rc::new(VecModel::from(vec![device("Desk speakers", true), device("Headset", false)])).into());
    let taps = log.clone();
    ui.global::<MediaData>().on_set_default_device(move |id| taps.borrow_mut().push(id.to_string()));
    ui.set_ready(true);
    ui.set_opened(true);
    ui.set_view_mode(3);
    ui.set_tab(super::TAB);
    ui.set_open_height(500.);
    ui.set_along(ui.get_open_width());
    ui.set_depth(500.);
    ui.show().unwrap();
    settle(&ui);
    (ui, log)
}
fn centre((at, width, height): (LogicalPosition, f32, f32)) -> LogicalPosition {
    LogicalPosition::new(at.x + width / 2., at.y + height / 2.)
}

#[test]
fn tiles_work_with_the_keyboard_and_skip_what_windows_will_not_switch() {
    let (ui, log) = surface();
    let wifi = tab_to(&ui, "Wi-Fi");
    key(&ui, " ");
    // The disc is as wide as the tile is high.
    click(&ui, LogicalPosition::new(wifi.0.x + wifi.2 / 2., wifi.0.y + wifi.2 / 2.));
    assert_eq!(log.take(), ["wifi", "wifi"], "Space and one click on the disc both switch the tile");
    tab_to(&ui, "Volume");
    key(&ui, Key::UpArrow);
    key(&ui, Key::DownArrow);
    assert_eq!(log.take(), ["vol=52", "vol=48"]);
    // The unavailable tile sits right of Wi-Fi: a click there does nothing.
    let mut beside = centre(wifi);
    beside.x += wifi.1 + 8.;
    click(&ui, beside);
    let data = ui.global::<ControlsData>();
    assert!(log.borrow().is_empty() && data.get_list().is_empty());
    // The words beside the disc open the list and switch nothing.
    click(&ui, centre(wifi));
    settle(&ui);
    assert_eq!(data.get_list(), "wifi");
    assert!(log.borrow().is_empty());
    ui.hide().unwrap();
}

#[test]
fn sound_output_tile_lists_devices_and_escape_closes_it() {
    let (ui, log) = surface();
    let data = ui.global::<ControlsData>();
    let output = tab_to(&ui, "Sound output");
    click(&ui, centre(output));
    settle(&ui);
    assert!(data.get_list() == "output", "one click opens the list");
    let headset = tab_to(&ui, "Headset");
    click(&ui, centre(headset));
    key(&ui, "\n");
    assert_eq!(log.take(), ["Headset", "Headset"]);
    key(&ui, Key::Escape);
    assert!(data.get_list().is_empty());
    ui.hide().unwrap();
}

/// Draws the tab with this PC's real state, to look at. Reads Windows; changes nothing.
#[test]
#[ignore]
fn live_state_captures() {
    let canvas = window(720, 860);
    let ui = NotchWindow::new().unwrap();
    ui.global::<Theme>().set_reduced(true);
    let controls = super::Controls::connect(&ui);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/controls");
    std::fs::create_dir_all(&folder).unwrap();
    ui.set_ready(true);
    ui.set_opened(true);
    ui.set_view_mode(3);
    ui.set_tab(super::TAB);
    ui.show().unwrap();
    for (name, edge, width, output) in [("top", 0, 720, false), ("top-output", 0, 720, true), ("right", 3, 420, false)] {
        ui.set_edge(edge);
        canvas.set_size(slint::PhysicalSize::new(width, 860));
        ui.global::<ControlsData>().set_list(if output { "output" } else { "" }.into());
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            controls.borrow_mut().poll(&ui);
            settle(&ui);
            let height = ui.get_controls_content_height() + 74.;
            ui.set_open_height(height);
            ui.set_along(if edge >= 2 { height } else { ui.get_open_width() });
            ui.set_depth(if edge >= 2 { ui.get_open_width() } else { height });
        }
        let shot = ui.window().take_snapshot().unwrap();
        image::save_buffer(folder.join(format!("{name}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    }
    ui.hide().unwrap();
}

#[test]
fn sound_output_disc_switches_in_one_click() {
    let (ui, log) = surface();
    let media = ui.global::<MediaData>();
    let taps = log.clone();
    media.on_use_next_device(move || taps.borrow_mut().push("next".into()));
    let (at, _, height) = tab_to(&ui, "Sound output");
    let disc = LogicalPosition::new(at.x + height / 2., at.y + height / 3.);
    click(&ui, disc);
    assert!(ui.global::<ControlsData>().get_list() == "output", "with no other output the disc opens the list");
    click(&ui, disc);
    media.set_next_device("Headset".into());
    settle(&ui);
    click(&ui, disc);
    key(&ui, Key::RightArrow);
    assert_eq!(log.take(), ["next", "next"]);
    assert!(ui.global::<ControlsData>().get_list().is_empty());
    ui.hide().unwrap();
}

#[test]
fn small_brightness_tile_steps_on_click() {
    let (ui, log) = surface();
    let mut bri = tile("bri", "Brightness", 0, false, true, "");
    bri.w = 1;
    ui.global::<ControlsData>().set_tiles(Rc::new(VecModel::from(vec![bri])).into());
    settle(&ui);
    let area = tab_to(&ui, "Brightness");
    click(&ui, centre(area));
    key(&ui, " ");
    assert_eq!(log.take(), ["bri=75", "bri=75"]);
    ui.hide().unwrap();
}

/// A Controls that never reaches Windows, showing `layout`.
pub(crate) fn offline(layout: super::Layout, battery: Option<super::sys::Battery>) -> super::Controls {
    let toggle = |on, note: Option<&str>| super::Toggle { on, available: true, note: note.map(Into::into) };
    super::Controls {
        layout,
        preview: None,
        levels: super::Levels { values: [("bri", 70.), ("vol", 42.)].into(), muted: false },
        toggles: [("wifi", toggle(true, None)), ("bt", toggle(true, None)), ("night", toggle(true, None)), ("rotate", super::Toggle::default())].into(),
        pending: Default::default(),
        failed: Default::default(),
        apps: Vec::new(),
        app_events: std::sync::mpsc::channel().0,
        history: Vec::new(),
        toggle_commands: std::sync::mpsc::channel().0,
        next_read: std::time::Instant::now(),
        phone_read: std::time::Instant::now(),
        awake: Default::default(),
        tiles: Rc::new(VecModel::default()),
        system: super::sys::State {
            volume: Some(42.),
            brightness: Some(70.),
            output: Some("Speakers (Realtek(R) Audio)".into()),
            network: Some("Home 5G".into()),
            bluetooth: Some("WH-1000XM5".into()),
            battery,
            ..Default::default()
        },
        commands: std::sync::mpsc::channel().0,
        list: Default::default(),
        news: super::News { states: std::sync::mpsc::channel().1, toggles: std::sync::mpsc::channel().1, apps: std::sync::mpsc::channel().1 },
    }
}

/// The person's own apps: picked, drawn with their picture, opened with a click, and kept after a removal to add again.
#[test]
fn own_apps_are_tiles() {
    use super::{apps::{Event, Icon}, layout::{Item, Layout, Size::*}};
    let (ui, log) = surface();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    let data = ui.global::<ControlsData>();
    let id = |name: &str| format!("app:{name}\nC:\\{name}.exe");
    let item = |id: &str, size| Item { id: id.into(), size, at: None };
    let layout = Layout { items: vec![item("wifi", S21), item(&id("Paint"), S11), item(&id("Visual Studio Code"), S21), item("lock", S11), item(&id("Gone"), S11)], ..Default::default() };
    let mut controls = offline(layout, None);
    controls.apps = ["Paint", "Visual Studio Code", "Gone"].map(|name| (id(name), Default::default())).into();
    let icon = |red| Icon { width: 64, height: 64, pixels: (0..64 * 64).flat_map(|_| [red, 90, 200, 255]).collect() };
    controls.app(Event::Icon(id("Paint"), icon(230)));
    controls.app(Event::Icon(id("Visual Studio Code"), icon(20)));
    controls.app(Event::Failed(id("Gone")));
    data.set_tiles(controls.tiles.clone().into());
    controls.update(&ui);
    let shot = |name: &str| {
        ui.set_open_height(74. + ui.get_controls_content_height());
        ui.set_along(ui.get_open_width());
        ui.set_depth(ui.get_open_height());
        settle(&ui);
        settle(&ui);
        let shot = ui.window().take_snapshot().unwrap();
        image::save_buffer(folder.join(format!("{name}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    };
    ui.global::<Theme>().set_dark(true);
    shot("controls-apps-dark");
    let paint = tab_to(&ui, "Paint");
    click(&ui, centre(paint));
    assert_eq!(log.take(), [id("Paint")]);
    let asked = log.clone();
    data.on_pick_app(move || asked.borrow_mut().push("pick".into()));
    data.set_editing(true);
    data.set_gallery(true);
    shot("controls-apps-gallery-dark");
    let own = tab_to(&ui, "Add an app of your own");
    click(&ui, centre(own));
    assert_eq!(log.take(), ["pick"]);
    controls.layout.remove(&id("Paint"));
    controls.update(&ui);
    let rows: Vec<ControlTile> = slint::Model::iter(&data.get_tiles()).filter(|row| row.app).collect();
    assert_eq!(rows.iter().map(|row| (row.name.as_str(), row.shown)).collect::<Vec<_>>(), [("Paint", false), ("Visual Studio Code", true), ("Gone", true)]);
    assert!(rows[2].problem && !rows[1].problem);
    ui.hide().unwrap();
}

/// Draws both tabs at every edge and theme, to look at.
#[test]
fn controls_and_music_captures() {
    use super::layout::{Item, Layout, Size::*, CATALOG};
    let canvas = window(720, 700);
    let ui = NotchWindow::new().unwrap();
    ui.global::<Theme>().set_reduced(true);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    ui.set_ready(true);
    ui.set_opened(true);
    ui.set_view_mode(3);
    ui.show().unwrap();
    let data = ui.global::<ControlsData>();
    let media = ui.global::<MediaData>();
    let shot = |name: &str, edge: i32, dark: bool| {
        ui.global::<Theme>().set_dark(dark);
        ui.set_edge(edge);
        let side = edge >= 2;
        canvas.set_size(if side { slint::PhysicalSize::new(420, 860) } else { slint::PhysicalSize::new(720, 700) });
        for _ in 0..3 {
            settle(&ui);
            let pane = if ui.get_tab() == 5 { ui.get_music_content_height() } else { ui.get_controls_content_height() };
            let height = (68. + pane).min(if side { 812. } else { 652. });
            ui.set_open_height(height);
            ui.set_along(if side { height } else { ui.get_open_width() });
            ui.set_depth(if side { ui.get_open_width() } else { height });
        }
        let shot = ui.window().take_snapshot().unwrap();
        image::save_buffer(folder.join(format!("{name}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
        assert!(ui.get_open_width() <= if side { 396. } else { 672. }, "{name} fits its window");
    };
    let show = |controls: &super::Controls| {
        data.set_tiles(controls.tiles.clone().into());
        controls.update(&ui);
    };
    let laptop = || Some(super::sys::Battery { percent: 78, charging: false, plugged: false, minutes: Some(180) });
    ui.set_tab(super::TAB);

    let first = offline(Layout::default(), laptop());
    show(&first);
    // A hint waits before it shows, so point first and look later.
    let point = |x: f32, y: f32| {
        ui.set_edge(0);
        canvas.set_size(slint::PhysicalSize::new(720, 700));
        settle(&ui);
        ui.set_along(ui.get_open_width());
        settle(&ui);
        ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        settle(&ui);
        settle(&ui);
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    shot("controls-dark", 0, true);
    shot("controls-light", 0, false);
    shot("controls-side-dark", 3, true);
    shot("controls-side-light", 2, false);
    let device = |full: &str, default| {
        let said = crate::media::describe(full);
        OutputDevice { id: full.into(), name: said.name.into(), detail: said.detail.into(), icon: said.icon.into(), default }
    };
    media.set_devices(Rc::new(VecModel::from(vec![device("Speakers (Realtek(R) Audio)", true), device("Headphones (WH-1000XM5 Stereo)", false), device("2 - LG ULTRAGEAR (NVIDIA High Definition Audio)", false)])).into());
    media.set_device("Speakers".into());
    media.set_device_icon("vol".into());
    media.set_next_device("WH-1000XM5".into());
    // The words of the Bluetooth tile, then the disc of the Wi-Fi tile.
    point(400., 90.);
    shot("controls-hint-dark", 0, true);
    point(56., 90.);
    shot("controls-hint-light", 0, false);
    point(2., 600.);
    data.set_list("output".into());
    shot("controls-output-dark", 0, true);
    shot("controls-output-side", 3, true);
    data.set_list("".into());
    data.set_editing(true);
    shot("controls-edit-dark", 0, true);
    shot("controls-edit-side", 3, true);
    data.set_gallery(true);
    shot("controls-gallery-light", 0, false);
    shot("controls-gallery-side", 3, true);
    data.set_editing(false);
    data.set_gallery(false);

    // The layout from the owner's screenshot, and every tile in every size.
    let item = |id: &str, size| Item { id: id.into(), size, at: None };
    let at = |id: &str, size, col, row| Item { id: id.into(), size, at: Some((col, row)) };
    let small = offline(
        Layout { items: vec![at("wifi", S11, 0, 0), at("bt", S11, 1, 0), at("air", S11, 2, 0), at("bri", S12, 3, 0), at("vol", S12, 4, 0), at("night", S11, 0, 1), at("settings", S11, 1, 1), at("batt", S11, 2, 1), at("output", S21, 0, 2), at("saver", S11, 2, 2)], ..Default::default() },
        laptop(),
    );
    show(&small);
    shot("controls-small-dark", 0, true);
    shot("controls-small-light", 0, false);
    let mut plugged = offline(Layout::default(), Some(super::sys::Battery { percent: 80, charging: false, plugged: true, minutes: None }));
    plugged.levels.muted = true;
    show(&plugged);
    shot("controls-plugged-dark", 0, true);
    let sizes = offline(
        Layout { items: vec![item("bri", S22), item("vol", S41), item("batt", S22), item("output", S11), item("wifi", S21), item("rotate", S21), item("air", S21), item("captions", S11), item("bt", S31)], ..Default::default() },
        laptop(),
    );
    show(&sizes);
    shot("controls-sizes-dark", 0, true);
    // The large sound tile, at a low level: name and level over a slider.
    let mut quiet = offline(Layout { items: vec![item("vol", S22), item("bri", S21), item("wifi", S11), item("bt", S11)], ..Default::default() }, laptop());
    quiet.levels.values.insert("vol", 14.);
    show(&quiet);
    shot("controls-sound-dark", 0, true);
    shot("controls-sound-light", 0, false);
    let rest = offline(Layout { items: vec![item("bri", S11), item("vol", S11), item("batt", S21), item("output", S41)], ..Default::default() }, laptop());
    show(&rest);
    shot("controls-sizes2-dark", 0, true);
    let all = offline(Layout { items: CATALOG.iter().filter(|tile| tile.sizes.contains(&S11)).map(|tile| item(tile.id, S11)).collect(), ..Default::default() }, None);
    show(&all);
    shot("controls-all-dark", 0, true);
    let mut broken = offline(Layout::starter(false), None);
    broken.failed.insert("night".into(), ("Windows refused".into(), std::time::Instant::now()));
    broken.system.brightness = None;
    show(&broken);
    shot("controls-desktop-dark", 0, true);
    shot("controls-desktop-side", 3, true);
    show(&offline(Layout { items: Vec::new(), ..Default::default() }, None));
    shot("controls-empty-dark", 0, true);
    ui.global::<Theme>().set_high_contrast(true);
    show(&first);
    ui.global::<Theme>().set_contrast_bg(slint::Color::from_rgb_u8(0, 0, 0));
    ui.global::<Theme>().set_contrast_fg(slint::Color::from_rgb_u8(255, 255, 255));
    shot("controls-contrast", 0, true);
    ui.global::<Theme>().set_high_contrast(false);

    let art: Vec<u8> = (0..160 * 128).flat_map(|i| [(i % 160 + 90) as u8, (i / 160) as u8, 150, 255]).collect();
    ui.set_tab(5);
    shot("music-empty-dark", 0, true);
    media.set_active(true);
    media.set_title("Midnight City".into());
    media.set_artist("M83".into());
    media.set_app("Spotify".into());
    media.set_playing(true);
    media.set_position(74.);
    media.set_duration(243.);
    ui.set_tab(5);
    shot("music-noart-light", 0, false);
    crate::media::show_cover(&ui, 160, 128, art);
    shot("music-dark", 0, true);
    shot("music-light", 0, false);
    shot("music-side-dark", 3, true);
    let line = |at: f32, text: &str| crate::MediaLine { at, text: text.into() };
    media.set_lines(Rc::new(VecModel::from(vec![line(60., "Waiting in a car"), line(68., "Waiting for a ride in the dark"), line(80., "The night city grows"), line(88., "Look and see her eyes, they glow")])).into());
    media.set_lyrics_state(1);
    media.set_show_lyrics(true);
    media.set_current_line(1);
    media.set_line_progress(0.6);
    shot("music-lyrics-dark", 0, true);
    shot("music-lyrics-side", 3, false);
    media.set_current_line(3);
    shot("music-lyrics-later-dark", 0, true);
    media.set_lyrics_state(3);
    shot("music-nolyrics-dark", 0, true);
    media.set_show_lyrics(false);
    media.set_show_output(true);
    let app = |name: &str, volume, muted| crate::OutputApp { name: name.into(), volume, muted };
    media.set_apps(Rc::new(VecModel::from(vec![app("Chrome", 64., false), app("Spotify", 100., false), app("System sounds", 30., true)])).into());
    shot("music-output-dark", 0, true);
    shot("music-output-light", 0, false);
    shot("music-output-side", 3, true);
    ui.hide().unwrap();
}

#[test]
fn edit_mode_is_one_click_away_and_works_with_the_keyboard() {
    let (ui, _log) = surface();
    let data = ui.global::<ControlsData>();
    data.set_rows(2);
    let steps = Rc::new(RefCell::new(Vec::new()));
    macro_rules! record {
        ($($setter:ident($($arg:ident),*) $text:expr),*) => {$(
            let log = steps.clone();
            data.$setter(move |$($arg),*| log.borrow_mut().push($text));
        )*};
    }
    record!(on_place(id, col, row) format!("{id} {col},{row}"), on_commit_preview() "keep".into(), on_cycle(id) format!("size {id}"), on_remove(id) format!("remove {id}"));
    let edit = tab_to(&ui, "Edit controls");
    click(&ui, centre(edit));
    assert!(data.get_editing());
    tab_to(&ui, "Wi-Fi");
    key(&ui, Key::RightArrow);
    key(&ui, "\n");
    key(&ui, Key::Delete);
    assert_eq!(steps.take(), ["wifi 1,0", "keep", "size wifi", "remove wifi"]);
    key(&ui, Key::Escape);
    assert!(!data.get_editing(), "Escape leaves edit mode");
    ui.hide().unwrap();
}

#[test]
fn tiles_say_why_they_cannot_act() {
    let mut controls = offline(super::Layout::default(), None);
    controls.toggles.insert("project", super::Toggle { on: false, available: false, note: Some("One screen".into()) });
    assert_eq!(controls.hint("project", true), "Connect a second screen first");
    assert_eq!(controls.hint("batt", true), "This PC has no battery");
    assert_eq!(controls.hint("wifi", true), "Connected to Home 5G");
    assert_eq!(controls.hint("lock", true), "", "the name says it");
    controls.system.brightness = None;
    assert!(controls.hint("bri", false).starts_with("Windows cannot dim this screen"));
    // Windows does not let apps switch these, so a tap opens the page that can.
    for id in ["saver", "rotate", "filter", "mono"] {
        assert!(controls.available(id) && super::settings_page(id).is_some());
        assert!(controls.hint(id, true).contains("Windows Settings"));
    }
}

#[test]
fn a_phone_gets_only_the_tiles_that_work_from_afar() {
    let mut controls = offline(super::Layout::default(), Some(super::sys::Battery { percent: 78, charging: false, plugged: false, minutes: Some(180) }));
    controls.toggles.insert("hot", super::Toggle { on: false, available: false, note: Some("No internet".into()) });
    controls.awake = (true, "00:12:41".into());
    let tiles = controls.show_phone();
    let ids: Vec<_> = tiles.iter().map(|tile| tile["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["wifi", "bt", "bri", "vol", "night", "lock", "sleep", "awake", "batt"], "nothing that opens a window or is not there");
    assert_eq!(tiles[0], serde_json::json!({ "id": "wifi", "name": "Wi-Fi", "kind": "toggle", "on": true, "value": null, "detail": "Home 5G" }));
    assert_eq!((&tiles[3]["value"], &tiles[8]["detail"]), (&42.into(), &"78%, 3 h left".into()));
    assert!(tiles[7]["on"] == true && tiles[7]["detail"].is_null(), "no time that ticks");
    controls.awake.1 = "00:12:40".into();
    assert_eq!(controls.show_phone(), tiles);
    controls.system.brightness = None;
    controls.system.battery = None;
    assert_eq!(controls.show_phone().len(), tiles.len() - 2);
}
