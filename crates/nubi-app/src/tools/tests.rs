//! Real compiled Slint surfaces, with synthetic data and no clipboard/locking side effects.
use super::*;
use slint::platform::{
    software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    Platform, PlatformError, WindowAdapter,
};

struct Offscreen(Rc<MinimalSoftwareWindow>);
impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}
fn surface() -> (NotchWindow, Rc<MinimalSoftwareWindow>) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let ui = NotchWindow::new().unwrap();
    ui.global::<crate::Theme>().set_reduced(true);
    ui.set_ready(true);
    ui.set_opened(true);
    ui.set_view_mode(3);
    ui.set_tab(6);
    ui.show().unwrap();
    window.set_size(slint::PhysicalSize::new(720, 700));
    (ui, window)
}

#[test]
fn all_tools_render_and_hidden_content_takes_no_space() {
    let (ui, window) = surface();
    let data = ui.global::<ToolsData>();
    data.set_clipboard(
        Rc::new(VecModel::from(vec![ClipboardRow {
            label: "Copied text".into(),
            pinned: true,
            ..Default::default()
        }]))
        .into(),
    );
    data.set_clipboard_total(1);
    data.set_colors(Rc::new(VecModel::from(vec![crate::ToolColor { hex: "#F5C842".into(), swatch: slint::Color::from_rgb_u8(245, 200, 66) }, crate::ToolColor { hex: "#24865A".into(), swatch: slint::Color::from_rgb_u8(36, 134, 90) }])).into());
    data.set_result("5000 m".into());
    data.set_expression("(2+3) km to m".into());
    data.set_clock_text("24:58".into());
    data.set_clock_live("24:58".into());
    data.set_clock_active(true);
    data.set_clock_progress(0.35);
    data.set_clock_phase("Focus".into());
    data.set_note_text("Shopping\nCoffee, bread, milk".into());
    data.set_awake_agents(true);
    data.set_awake_active(true);
    data.set_awake_choice(3600);
    data.set_awake_text("00:58:12".into());
    data.set_awake_left("58:12".into());
    data.set_clock_mode_progress(0.35);
    data.set_clock_running(true);
    data.set_has_color(true);
    data.set_color_hex("#F5C842".into());
    data.set_color_rgb("rgb(245, 200, 66)".into());
    data.set_color_hsl("hsl(45, 90%, 61%)".into());
    data.set_color_swatch(slint::Color::from_rgb_u8(245, 200, 66));
    data.set_monitor_rows(
        Rc::new(VecModel::from(vec![
            MonitorRow { label: "CPU".into(), value: "12%".into(), percent: 12., ..Default::default() },
            MonitorRow { label: "Memory".into(), value: "8.1 of 16 GB".into(), percent: 51., note: "8.1 of 16 GB".into() },
            MonitorRow { label: "Network".into(), value: "42 KB/s down\n1.2 KB/s up".into(), percent: -1., ..Default::default() },
            MonitorRow { label: "C:".into(), value: "40.0 GB".into(), percent: 92., note: "free of 512 GB".into() },
        ]))
        .into(),
    );
    data.set_shelf_rows(
        Rc::new(VecModel::from(vec![ShelfRow {
            name: "report.pdf".into(),
            detail: "1.4 MB".into(),
            path: "C:\\Users\\Owner\\Documents\\report.pdf".into(),
            kind: "PDF".into(),
            ..Default::default()
        }]))
        .into(),
    );
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/tools");
    std::fs::create_dir_all(&folder).unwrap();
    for dark in [true, false] {
        ui.global::<crate::Theme>().set_dark(dark);
        for tool in 0..=10 {
            data.set_selected(tool);
            // Lay out, then measure.
            for _ in 0..2 {
                slint::platform::update_timers_and_animations();
                let _ = ui.window().take_snapshot();
            }
            let height = ui.get_tools_content_height();
            assert!(height > 60. && height < 650., "tool {tool}: {height}");
            assert!(
                ui.get_open_width() <= 672.,
                "surface stays inside screen cap"
            );
            ui.set_open_height(height + 68.);
            ui.set_along(ui.get_open_width());
            ui.set_depth(height + 68.);
            let mut pixels = vec![PremultipliedRgbaColor::default(); 720 * 700];
            window.request_redraw();
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 720);
            }));
            let image = image::RgbaImage::from_fn(720, 700, |x, y| {
                let p = pixels[(y * 720 + x) as usize];
                image::Rgba([p.red, p.green, p.blue, p.alpha])
            });
            image
                .save(folder.join(format!(
                    "tool-{tool}-{}.png",
                    if dark { "dark" } else { "light" }
                )))
                .unwrap();
        }
    }
    data.set_selected(0);
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    let populated = ui.get_tools_content_height();
    data.set_selected(5);
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    let short = ui.get_tools_content_height();
    data.set_note_text("A note line\n".repeat(12).into());
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    assert!(ui.get_tools_content_height() > short);
    data.set_selected(0);
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    assert_eq!(
        ui.get_tools_content_height(),
        populated,
        "hidden note must take no space"
    );
    ui.hide().unwrap();
}

#[test]
fn compact_clock_hugs_and_disappears_on_all_edges() {
    let (ui, _window) = surface();
    let data = ui.global::<ToolsData>();
    ui.global::<crate::NotchData>().set_providers(
        Rc::new(VecModel::from(vec![crate::NotchProvider {
            text: "42".into(),
            ..Default::default()
        }]))
        .into(),
    );
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    let width = ui.get_compact_width();
    let height = ui.get_compact_side_height();
    data.set_compact_clock("00:24:59".into());
    data.set_clock_active(true);
    data.set_clock_progress(0.2);
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    assert!(ui.get_compact_width() > width);
    assert!(ui.get_compact_side_height() > height);
    data.set_clock_active(false);
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
    assert_eq!(ui.get_compact_width(), width);
    assert_eq!(ui.get_compact_side_height(), height);
    ui.hide().unwrap();
}

/// The words under the tool open every tool on the first click, on every edge; arrows and the wheel go to the next one.
#[test]
fn every_word_opens_its_tool_on_the_first_click_on_every_edge() {
    use crate::ui_test::{click, key, settle, tab_to};
    use slint::platform::{Key, WindowEvent};
    let (ui, window) = surface();
    let data = ui.global::<ToolsData>();
    let layout = |side: bool| {
        for _ in 0..2 {
            settle(&ui);
            settle(&ui);
            let open = ui.get_tools_content_height() + 68.;
            ui.set_open_height(open);
            ui.set_along(if side { open } else { ui.get_open_width() });
            ui.set_depth(if side { ui.get_open_width() } else { open });
        }
        settle(&ui);
    };
    let words = [
        ("Clipboard", 0, 0), ("Shelf", 8, 0), ("Timer", 2, 0), ("Stopwatch", 2, 1), ("Focus", 2, 2), ("Note", 5, 2), ("Daily summary", 10, 2), ("Calculator", 1, 2), ("Converter", 9, 2), ("Colors", 6, 2),
        ("Keep awake", 3, 2), ("Auto-lock", 4, 2), ("System", 7, 2),
    ];
    for edge in [3, 2, 0, 1] {
        let side = edge >= 2;
        ui.set_edge(edge);
        window.set_size(slint::PhysicalSize::new(if side { 420 } else { 720 }, 860));
        data.set_visible(true);
        data.set_selected(8);
        data.set_clock_mode(2);
        layout(side);
        let mut last = slint::LogicalPosition::default();
        for (name, tool, mode) in words {
            let (at, width, height) = tab_to(&ui, name);
            last = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
            click(&ui, last);
            assert_eq!(data.get_selected(), tool, "edge {edge}, {name}");
            assert!(tool != 2 || data.get_clock_mode() == mode, "edge {edge}, {name}");
            layout(side);
        }
        // Back through the words with the arrow keys, and it stops at the first.
        for (name, tool, _) in words.iter().rev().skip(1).chain([&words[0]]) {
            key(&ui, Key::LeftArrow);
            assert_eq!(data.get_selected(), *tool, "edge {edge}, arrow to {name}");
            layout(side);
        }
        let (at, _, height) = tab_to(&ui, "Clipboard");
        last.x = at.x + 12.;
        last.y = at.y + height / 2.;
        ui.window().dispatch_event(WindowEvent::PointerScrolled { position: last, delta_x: 0., delta_y: -60. });
        settle(&ui);
        assert_eq!(data.get_selected(), 8, "one notch of the wheel is one tool, edge {edge}");
    }
    ui.hide().unwrap();
}

/// Owner's recording: the words jumped away while scrolling them, because every tool has another height.
#[test]
fn a_still_pointer_scrolls_through_every_tool() {
    use crate::ui_test::{settle, tab_to};
    use slint::platform::WindowEvent;
    let (ui, window) = surface();
    let data = ui.global::<ToolsData>();
    data.set_visible(true);
    window.set_size(slint::PhysicalSize::new(720, 860));
    let layout = || {
        for _ in 0..2 {
            settle(&ui);
            settle(&ui);
            ui.set_open_height(ui.get_tools_content_height() + 68.);
            ui.set_along(ui.get_open_width());
            ui.set_depth(ui.get_open_height());
        }
        settle(&ui);
    };
    for edge in [0, 1] {
        ui.set_edge(edge);
        data.set_selected(0);
        layout();
        let (at, width, height) = tab_to(&ui, "Shelf");
        let position = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
        let tools = [(0, 0), (8, 0), (2, 0), (2, 1), (2, 2), (5, 2), (10, 2), (1, 2), (9, 2), (6, 2), (3, 2), (4, 2), (7, 2)];
        for (delta, (tool, mode)) in tools.iter().skip(1).map(|tool| (-60., tool)).chain(tools.iter().rev().skip(1).map(|tool| (60., tool))) {
            ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0., delta_y: delta });
            layout();
            assert_eq!(data.get_selected(), *tool, "edge {edge}, scrolling by {delta}");
            assert!(*tool != 2 || data.get_clock_mode() == *mode, "edge {edge}, scrolling by {delta}");
        }
    }
    ui.hide().unwrap();
}

/// Owner: simple tools that need no typing. Every view does its job by pressing, turning and scrolling, on every edge.
/// The words were rebuilt every second while a clock ran, which dropped the focus and half-done clicks.
#[test]
fn a_running_clock_keeps_the_focus_and_the_click() {
    use crate::ui_test::*;
    let (ui, _window) = surface();
    let _owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    data.set_selected(2);
    data.set_clock_mode(1);
    data.set_clock_active(true);
    data.set_clock_live_mode(1);
    data.set_clock_live("00:01".into());
    settle(&ui);
    let open = ui.get_tools_content_height() + 68.;
    ui.set_open_height(open);
    ui.set_depth(open);
    ui.set_along(ui.get_open_width());
    settle(&ui);
    let (at, width, height) = tab_to(&ui, "Shelf");
    for second in 2..5 {
        data.set_clock_live(format!("00:0{second}").into());
        settle(&ui);
        assert_eq!(focused_label(&ui), "Shelf", "second {second}");
    }
    let point = slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.);
    press(&ui, point);
    data.set_clock_live("00:05".into());
    settle(&ui);
    release(&ui, point);
    assert_eq!(data.get_selected(), 8, "a click across a tick opens the shelf");
    ui.hide().unwrap();
}

#[test]
fn every_tool_works_on_the_top_edge() {
    works_by_pressing_and_turning(0);
}
#[test]
fn every_tool_works_on_a_side_edge() {
    works_by_pressing_and_turning(3);
}
fn works_by_pressing_and_turning(edge: i32) {
    use crate::ui_test::{click, drag, focused_label, key, press, release, settle, tab_to};
    use slint::platform::{Key, WindowEvent};
    let (ui, window) = surface();
    let owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    let asked = Rc::new(RefCell::new(Vec::new()));
    // Nothing here may open files, watch the mouse or lock this PC.
    let log = asked.clone();
    data.on_shelf_action(move |index, action| log.borrow_mut().push(format!("{action} {index}")));
    let log = asked.clone();
    data.on_pick_color(move || log.borrow_mut().push("pick".into()));
    let log = asked.clone();
    data.on_awake_agents_set(move |on| log.borrow_mut().push(format!("agents {on}")));
    data.set_shelf_rows(Rc::new(VecModel::from(vec![
        ShelfRow { name: "a.pdf".into(), detail: "1 B".into(), path: "C:\\a.pdf".into(), ..Default::default() },
        ShelfRow { name: "b.svg".into(), detail: "1 B".into(), path: "C:\\b.svg".into(), ..Default::default() },
    ])).into());
    {
        let side = edge >= 2;
        ui.set_edge(edge);
        window.set_size(slint::PhysicalSize::new(if side { 420 } else { 720 }, 860));
        let open = |tool: i32| {
            data.set_selected(tool);
            for _ in 0..2 {
                settle(&ui);
                settle(&ui);
                let open = ui.get_tools_content_height() + 68.;
                ui.set_open_height(open);
                ui.set_along(if side { open } else { ui.get_open_width() });
                ui.set_depth(if side { ui.get_open_width() } else { open });
            }
            settle(&ui);
        };
        let middle = |label: &str| {
            let (at, width, height) = tab_to(&ui, label);
            slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.)
        };
        let hit = |label: &str| click(&ui, middle(label));

        // The dial: a drag to the left turns it up, the wheel goes to the next number, arrows go by one.
        open(2);
        data.set_timer_minutes("25".into());
        settle(&ui);
        let at = middle("Timer minutes");
        press(&ui, at);
        for step in 1..=9 {
            drag(&ui, slint::LogicalPosition::new(at.x - step as f32 * 5., at.y));
        }
        // Resting before the release: no flick.
        drag(&ui, slint::LogicalPosition::new(at.x - 45., at.y));
        release(&ui, slint::LogicalPosition::new(at.x - 45., at.y));
        assert_eq!(data.get_timer_minutes(), "30", "edge {edge}");
        settle(&ui);
        ui.window().dispatch_event(WindowEvent::PointerScrolled { position: at, delta_x: 0., delta_y: 60. });
        assert_eq!(data.get_timer_minutes(), "35");
        key(&ui, Key::LeftArrow);
        assert_eq!(data.get_timer_minutes(), "34");
        hit("Start");
        assert!(data.get_clock_running() && owner.borrow().clocks.timer.duration == Duration::from_secs(34 * 60));
        assert!((data.get_clock_left() - 34.).abs() < 0.1);
        // Need longer? Turning the dial gives the running timer a new time, and it goes on.
        tab_to(&ui, "Timer minutes");
        key(&ui, Key::UpArrow);
        assert!(data.get_clock_running());
        assert_eq!(owner.borrow().clocks.timer.duration, Duration::from_secs(39 * 60), "34 and one number further");
        hit("Pause");
        assert!(data.get_clock_paused());
        hit("Reset");
        assert!(!data.get_clock_paused());
        data.set_clock_mode(2);
        open(2);
        assert_eq!(data.get_clock_mode(), 2);
        hit("Set break time");
        tab_to(&ui, "Break minutes");
        key(&ui, Key::UpArrow);
        assert_eq!((data.get_work_minutes().as_str(), data.get_break_minutes().as_str()), ("25", "10"));
        data.set_break_minutes("5".into());
        data.set_clock_mode(1);
        open(2);
        hit("Start");
        assert!(data.get_clock_running());
        hit("Reset");
        data.set_clock_mode(0);

        open(3);
        tab_to(&ui, "Keep awake minutes");
        key(&ui, Key::RightArrow);
        assert_eq!(data.get_awake_minutes(), 65);
        hit("Start");
        assert!(data.get_awake_active() && data.get_awake_left() != "");
        hit("Turn off");
        hit("Keep awake until turned off");
        assert!(data.get_awake_active() && data.get_awake_left() == "");
        hit("Turn off");
        assert!(!data.get_awake_active());
        data.set_awake_minutes(60);
        hit("While an agent is working");
        open(4);
        hit("Start");
        assert!(data.get_lock_active());
        hit("Cancel lock");
        assert!(!data.get_lock_active());
        open(6);
        hit("Pick a pixel");
        open(8);
        hit("Open b.svg");
        hit("Reveal");
        hit("Remove");
        assert_eq!(asked.take(), ["agents true", "pick", "open 1", "reveal 1", "remove 1"], "edge {edge}");

        // Digits typed, signs clicked. Then the answer goes on, then a digit starts again.
        open(1);
        hit("Clear");
        key(&ui, "7");
        hit("Multiply");
        key(&ui, "8");
        assert_eq!((data.get_expression().as_str(), data.get_result().as_str()), ("7×8", "56"));
        hit("Equals");
        hit("Add");
        key(&ui, "4");
        key(&ui, Key::Return);
        assert_eq!(data.get_expression(), "60");
        key(&ui, "9");
        settle(&ui);
        key(&ui, "1");
        assert_eq!(data.get_expression(), "91");
        key(&ui, Key::Backspace);
        assert_eq!(data.get_expression(), "9");
        hit("Divide");
        assert!(!data.get_calculation_error(), "half a sum is not a mistake");
        hit("Equals");
        assert!(data.get_calculation_error());
        hit("Clear");

        // The converter: type the number, wheels for the units. The first digit replaces the old number.
        open(9);
        data.set_convert_value("5".into());
        for letter in ["1", "3", "x"] { key(&ui, letter); settle(&ui); }
        key(&ui, Key::Backspace);
        key(&ui, "2");
        tab_to(&ui, "To unit");
        for _ in 0..8 { key(&ui, Key::UpArrow); }
        assert_eq!((data.get_convert_value().as_str(), data.get_convert_to()), ("12", 0), "cm to mm");
        assert!(ui.window().take_snapshot().is_ok());
        for (value, from, to, answer) in [("12", "cm", "mm", "120"), ("12", "cm", "in", "4.7244"), ("1", "TB", "B", "1000000000000"), ("-40", "C", "F", "-40"), ("", "m", "km", "0")] {
            assert_eq!(data.invoke_convert(value.into(), from.into(), to.into()), answer, "{value} {from} to {to}");
        }
        hit("Swap units");
        assert_eq!((data.get_convert_from(), data.get_convert_to()), (0, 1));
        hit("Temp");
        assert_eq!((data.get_convert_kind(), data.get_convert_from(), data.get_convert_to()), (2, 0, 1));
        for letter in ["-", "4", "0"] { key(&ui, letter); settle(&ui); }
        assert_eq!(data.get_convert_value(), "-40");
        hit("Length");

        // A note takes what is typed at once; no field to find first.
        open(5);
        data.set_note_text("".into());
        for letter in ["h", "i"] {
            key(&ui, letter);
            settle(&ui);
        }
        assert_eq!(data.get_note_text(), "hi");
        // The caret is there before the first letter, a space and a new line count, and only writing holds the notch.
        open(1);
        data.set_note_text("".into());
        open(5);
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(45));
            settle(&ui);
        }
        assert!(crate::ui_test::focused_control(&ui).unwrap().width > 200., "the empty note has room for its caret");
        assert_eq!(crate::ui_test::focused_label(&ui), "Note");
        assert!(!data.get_editing());
        for text in [" ", "a", "\n", "b"] { key(&ui, text); }
        settle(&ui);
        assert_eq!(data.get_note_text(), " a\nb");
        assert!(data.get_editing());
        key(&ui, Key::LeftArrow);
        key(&ui, "c");
        settle(&ui);
        assert_eq!((data.get_note_text().as_str(), data.get_selected()), (" a\ncb", 5), "arrows move the caret once writing");
        // Arrows alone go on through the tools.
        open(1);
        open(5);
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(45));
            settle(&ui);
        }
        key(&ui, Key::RightArrow);
        settle(&ui);
        assert_ne!(data.get_selected(), 5);

        // A clip is one press away, and a search takes the first letter typed.
        let copied = Rc::new(RefCell::new(-1));
        let log = copied.clone();
        data.on_clipboard_copy(move |index| *log.borrow_mut() = index);
        let clip = |label: &str, index| ClipboardRow { label: label.into(), index, ..Default::default() };
        open(0);
        data.set_clipboard(Rc::new(VecModel::from(vec![clip("new", 0), clip("before", 1), clip("older", 2), clip("oldest", 3)])).into());
        data.set_clipboard_total(4);
        settle(&ui);
        hit("Copy before");
        assert_eq!(*copied.borrow(), 1);
        key(&ui, "b");
        settle(&ui);
        assert_eq!((data.get_clipboard_query().as_str(), focused_label(&ui).as_str()), ("b", "Search"));
        data.set_clipboard_query("".into());

        // Where nothing else takes keys, typing starts a command; the rest is typed into its field.
        open(8);
        for letter in ["2", "+", "3"] {
            key(&ui, letter);
            settle(&ui);
        }
        assert_eq!((data.get_command().as_str(), data.get_command_answer().as_str()), ("2+3", "5"), "edge {edge}");
        assert_eq!(focused_label(&ui), "Type a command");
        key(&ui, Key::Escape);
        assert_eq!((data.get_command().as_str(), data.get_selected()), ("", 8));
        data.set_expression("".into());
        data.set_result("".into());
    }
    ui.hide().unwrap();
}

/// Every view as used, on a wide and a narrow edge, dark and light. Look at the pictures after a change.
#[test]
fn every_view_renders_with_real_content() {
    let (ui, window) = surface();
    let _owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    let clip = |label: &str, index: i32, time: &str| ClipboardRow { label: label.into(), index, pinned: index == 2, time: time.into(), ..Default::default() };
    let clips = slint::ModelRc::from(Rc::new(VecModel::from(vec![
        clip("Ask Mira about the release date before Friday, then update the site", 0, "Just now"),
        clip("https://slint.dev/releases/1.18/docs", 1, "25 sec ago"),
        clip("Invoice 42", 2, "2 min ago"),
        clip("cargo test -p nubi-app tools::", 3, "14 min ago"),
        clip("#5AC8D8", 4, "1 hr ago"),
    ])));
    let photo = slint::Image::from_rgba8({
        let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(184, 122);
        let width = pixels.width();
        for (at, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = (at as u32 % width, at as u32 / width);
            *pixel = slint::Rgba8Pixel::new(255 - y as u8, 120 + (x / 4) as u8, 90 + y as u8, 255);
        }
        pixels
    });
    let file = |name: &str, kind: &str| ShelfRow { name: name.into(), detail: "1.4 MB".into(), kind: kind.into(), ..Default::default() };
    data.set_shelf_rows(Rc::new(VecModel::from(vec![
        ShelfRow { has_picture: true, picture: photo, ..file("Sunset at the lake.jpg", "JPG") },
        file("quarterly-report-final.pdf", "PDF"),
        file("Brand kit.zip", "ZIP"),
        ShelfRow { folder: true, ..file("Launch assets", "") },
        file("notes", ""),
    ])).into());
    data.set_note_text("Launch day\nBeta 2 goes out at 10:00. Before then: changelog, screenshots, one last pass.".into());
    data.set_timer_minutes("25".into());
    data.set_expression("128×4.5".into());
    data.set_result("576".into());
    data.set_convert_value("12".into());
    data.set_has_color(true);
    data.set_color_hex("#5AC8D8".into());
    data.set_color_rgb("rgb(90, 200, 216)".into());
    data.set_color_hsl("hsl(188, 62%, 60%)".into());
    data.set_color_swatch(slint::Color::from_rgb_u8(90, 200, 216));
    let color = |hex: &str, r, g, b| crate::ToolColor { hex: hex.into(), swatch: slint::Color::from_rgb_u8(r, g, b) };
    data.set_colors(Rc::new(VecModel::from(vec![color("#5AC8D8", 90, 200, 216), color("#24865A", 36, 134, 90), color("#0A84FF", 10, 132, 255), color("#1C1C1E", 28, 28, 30)])).into());
    data.set_monitor_rows(Rc::new(VecModel::from(vec![
        MonitorRow { label: "CPU".into(), value: "27%".into(), percent: 27., ..Default::default() },
        MonitorRow { label: "Memory".into(), value: "9.5 of 16 GB".into(), percent: 59., note: "9.5 of 16 GB".into() },
        MonitorRow { label: "Network".into(), value: "42 KB/s down\n1.2 KB/s up".into(), percent: -1., ..Default::default() },
        MonitorRow { label: "C:".into(), value: "391 GB".into(), percent: 59., note: "free of 953 GB".into() },
    ])).into());
    let wave = |base: f32| Rc::new(VecModel::from((0..HISTORY).map(|at| base + 14. * (at as f32 * 0.8).sin()).collect::<Vec<_>>()));
    data.set_cpu_history(wave(27.).into());
    data.set_memory_history(wave(59.).into());
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/look");
    std::fs::create_dir_all(&folder).unwrap();
    data.set_visible(true);
    for (edge, name, dark) in [(0, "top-dark", true), (0, "top-light", false), (3, "side-dark", true)] {
        ui.set_edge(edge);
        ui.global::<crate::Theme>().set_dark(dark);
        window.set_size(slint::PhysicalSize::new(if edge == 0 { 720 } else { 420 }, 560));
        for tool in 0..=10 {
            data.set_selected(tool);
            for _ in 0..3 {
                // Opening the view reads the real, empty history.
                data.set_clipboard(clips.clone());
                data.set_clipboard_total(5);
                crate::ui_test::settle(&ui);
                let height = ui.get_tools_content_height() + 68.;
                ui.set_open_height(height);
                ui.set_along(if edge == 0 { ui.get_open_width() } else { height });
                ui.set_depth(if edge == 0 { height } else { ui.get_open_width() });
            }
            assert!(ui.get_tools_content_height() < 450., "{name}, tool {tool} is {} high", ui.get_tools_content_height());
            let shot = ui.window().take_snapshot().unwrap();
            image::save_buffer(folder.join(format!("{name}-{tool}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
        }
    }
    ui.hide().unwrap();
}

/// The command line runs the same actions as the tools, and never leaves the notch held open.
#[test]
fn the_command_line_runs_tools_and_shows_them() {
    let (ui, _window) = surface();
    let owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    let type_in = |line: &str| {
        data.set_command(line.into());
        data.invoke_command_edited(line.into());
        let said = data.get_command_answer().to_string();
        data.invoke_command_run();
        crate::ui_test::settle(&ui);
        said
    };
    assert_eq!(type_in("25m"), "Timer for 25:00");
    assert!(data.get_clock_running() && data.get_command().is_empty());
    assert_eq!(data.get_selected(), 2, "the timer it started is on show");
    assert_eq!(type_in("10"), "Replace the timer with 10:00");
    assert!(owner.borrow().clocks.timer.duration == Duration::from_secs(600));
    data.invoke_clock_command("reset".into());
    data.set_note_text("Eggs".into());
    type_in("note Buy Milk");
    assert_eq!(data.get_note_text(), "Eggs\nBuy Milk");
    assert_eq!(owner.borrow().note.text, "Eggs\nBuy Milk");
    assert_eq!(type_in("lock 30"), "Lock Windows in 30:00");
    assert!(data.get_lock_active());
    type_in("lock off");
    assert!(!data.get_lock_active());
    assert_eq!(type_in("2+2"), "4");
    assert_eq!(data.get_command(), "2+2", "an answer stays to be read");
    data.set_editing(true);
    type_in("invoice");
    assert_eq!((data.get_selected(), data.get_clipboard_query().as_str()), (0, "invoice"));
    assert!(!data.get_editing(), "the field that was typed in is gone");
    // Coming back lists the newest clips again.
    data.set_selected(8);
    crate::ui_test::settle(&ui);
    assert_eq!(data.get_clipboard_query(), "");
    // Do not write the synthetic note to disk.
    owner.borrow_mut().note = note::Note::empty(std::env::temp_dir().join("nubi-unused-note.txt"));
    ui.hide().unwrap();
}

#[test]
fn tools_opens_on_the_tool_used_last() {
    let folder = std::env::temp_dir().join(format!("nubi-last-tool-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for (saved, tool) in [(None, 0), (Some("8"), 8), (Some("-1"), 0), (Some("10"), 10), (Some("11"), 0), (Some("x"), 0)] {
        if let Some(saved) = saved {
            std::fs::write(folder.join("last-tool"), saved).unwrap();
        }
        assert_eq!(saved_tool(&folder), tool, "{saved:?}");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_hint_on_the_last_row_stays_inside_the_pane() {
    use crate::ui_test::{settle, tab_to, window};
    let _window = window(720, 700);
    let ui = NotchWindow::new().unwrap();
    ui.global::<crate::Theme>().set_reduced(true);
    let data = ui.global::<ToolsData>();
    data.set_selected(8);
    data.set_shelf_rows(Rc::new(VecModel::from(vec![ShelfRow { name: "report.pdf".into(), detail: "1 B".into(), path: "C:\\Files\\report.pdf".into(), ..Default::default() }])).into());
    ui.set_ready(true);
    ui.set_opened(true);
    ui.set_view_mode(3);
    ui.set_tab(6);
    ui.show().unwrap();
    settle(&ui);
    let height = ui.get_tools_content_height() + 68.;
    ui.set_open_height(height);
    ui.set_along(ui.get_open_width());
    ui.set_depth(height);
    settle(&ui);
    tab_to(&ui, "Reveal");
    assert_eq!(ui.global::<crate::Kit>().get_tip(), "Show in folder");
    let before = ui.window().take_snapshot().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    settle(&ui);
    let after = ui.window().take_snapshot().unwrap();
    let rows: Vec<u32> = (0..after.height())
        .filter(|y| (0..after.width()).any(|x| {
            let at = (y * after.width() + x) as usize;
            before.as_slice()[at] != after.as_slice()[at]
        }))
        .collect();
    let (first, last) = (rows[0], rows[rows.len() - 1]);
    assert_eq!(last - first + 1, 28, "the whole 28px hint is drawn, rows {first} to {last}");
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/tools");
    std::fs::create_dir_all(&folder).unwrap();
    image::save_buffer(folder.join("hint.png"), after.as_bytes(), after.width(), after.height(), image::ColorType::Rgba8).unwrap();
    ui.hide().unwrap();
}

fn tools(ui: &NotchWindow) -> Rc<RefCell<Tools>> {
    let (host, _events) = crate::host::NativeHost::from_settings(Default::default());
    let owner = Tools::connect(ui, host);
    // No live clipboard in tests: the listener would record what the owner copies.
    owner.borrow_mut().listener = None;
    owner.borrow_mut().history = Default::default();
    owner
}

/// "Show today" stays in the notch: ticks, the text and a line of your own, without the Nubi window.
#[test]
fn the_daily_summary_is_done_in_the_notch() {
    use nubi_core::daily::{Brief, Line, Project};
    let (ui, _window) = surface();
    let (host, events) = crate::host::NativeHost::from_settings(Default::default());
    let data_dir = std::env::temp_dir().join(format!("nubi-daily-notch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_dir);
    let lines: Vec<Line> = (0..9).map(|n| Line { id: format!("k{n}"), kind: format!("Kind {n}"), text: "fix the login redirect on slow connections and the date in the list".into(), detail: "7 requests, 1 h 35 min".into(), ..Default::default() }).collect();
    let brief = Brief { projects: vec![Project { name: "shop".into(), folder: "C:\\shop".into(), lines, ..Default::default() }] };
    crate::daily::set_env(crate::daily::Env {
        data: data_dir.clone(),
        brief: std::sync::Arc::new(move |_| brief.clone()),
        writers: std::sync::Arc::new(|| vec!["claude".into()]),
        ask: std::sync::Arc::new(|_, _| Ok("Fixed the login.\nThe list shows the right date.".into())),
    });
    let owner = Tools::connect(&ui, host);
    owner.borrow_mut().listener = None;
    let data = ui.global::<ToolsData>();
    data.set_visible(true);
    data.set_selected(10);
    let layout = || for _ in 0..3 {
        // Nothing in a pane without room can take the focus.
        let open = ui.get_tools_content_height() + 68.;
        ui.set_open_height(open);
        ui.set_along(ui.get_open_width());
        ui.set_depth(open);
        crate::ui_test::settle(&ui);
    };
    let press = |label: &str| {
        // Going there with Tab scrolls it into view, so its place is asked only then.
        crate::ui_test::tab_to(&ui, label);
        crate::ui_test::settle(&ui);
        let middle = crate::ui_test::track(&ui)();
        crate::ui_test::click(&ui, middle);
        layout();
    };
    let shot = |name: &str| {
        let shot = ui.window().take_snapshot().unwrap();
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
        std::fs::create_dir_all(&folder).unwrap();
        image::save_buffer(folder.join(name), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    };
    layout();
    let closed = ui.get_tools_content_height();
    let page = ui.global::<crate::DailyData>();
    press("Show today");
    assert_eq!(page.get_stage(), "brief");
    assert!(ui.get_tools_content_height() > closed + 200., "the day is in the notch");
    assert!(ui.get_tools_content_height() < 540., "a long day scrolls inside; the button stays in sight");
    shot("daily-notch.png");
    let first = |ui: &NotchWindow| ui.global::<crate::DailyData>().get_groups().row_data(0).unwrap().rows.row_data(0).unwrap().ticked;
    press("Kind 0: fix the login redirect on slow connections and the date in the list, 7 requests, 1 h 35 min");
    assert!(!first(&ui));
    press("Email format");
    assert_eq!(page.get_format(), 4);
    press("Write summary");
    assert_eq!(page.get_text(), "Fixed the login.\nThe list shows the right date.");
    assert!(crate::ui_test::controls(&ui).iter().any(|control| control.label == "Copy the summary"));
    press("Make a list");
    assert!(page.get_text().starts_with("shop\n- Kind 1: fix the login"), "without Claude, so also without internet: {}", page.get_text());
    press("Write again");
    crate::ui_test::settle(&ui);
    shot("daily-notch-written.png");
    press("Copy the summary");
    press("Add a line");
    for letter in ["h", "i"] {
        crate::ui_test::key(&ui, letter);
    }
    crate::ui_test::key(&ui, slint::platform::Key::Return);
    layout();
    assert_eq!(page.get_own_count(), 1);
    let window = || events.try_iter().filter(|event| matches!(event, crate::host::UiEvent::Activate(crate::singleton::Action::Daily))).count();
    assert_eq!(window(), 0, "nothing opened the Nubi window");
    press("Open in the Nubi window");
    assert_eq!(window(), 1);
    // The evening message leads to the same place from any tab.
    ui.set_tab(1);
    data.set_selected(0);
    crate::daily::show_in_notch(&ui);
    assert_eq!((ui.get_tab(), data.get_selected(), ui.global::<crate::DailyData>().get_stage().as_str()), (6, 10, "brief"));
    ui.hide().unwrap();
    let _ = std::fs::remove_dir_all(data_dir);
}

#[test]
fn clipboard_search_keeps_each_rows_place_in_the_history() {
    let (ui, _window) = surface();
    let owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    data.set_selected(0);
    for text in ["cargo test", "Invoice 42", "cargo build"] {
        owner.borrow_mut().history.push(clipboard::Payload::Text(text.into()));
    }
    data.set_clipboard_query("CARGO".into());
    data.invoke_clipboard_search();
    let rows: Vec<_> = data.get_clipboard().iter().map(|row| (row.label.to_string(), row.index)).collect();
    assert_eq!(rows, [("cargo build".to_string(), 0), ("cargo test".to_string(), 2)]);
    assert_eq!(data.get_clipboard_total(), 3);
    // Pinning a found row pins that entry, not the one at its place in the results.
    data.invoke_clipboard_pin(2);
    data.set_clipboard_query("".into());
    data.invoke_clipboard_clear();
    let left: Vec<_> = data.get_clipboard().iter().map(|row| row.label.to_string()).collect();
    assert_eq!(left, ["cargo test"]);
    ui.hide().unwrap();
}

#[test]
fn a_timer_can_be_paused_resumed_and_replaced_by_a_preset() {
    let (ui, _window) = surface();
    let _owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    data.set_timer_minutes("10".into());
    data.invoke_clock_command("toggle".into());
    assert!(data.get_clock_running() && !data.get_clock_paused());
    data.invoke_clock_command("toggle".into());
    assert!(!data.get_clock_running() && data.get_clock_paused());
    data.set_timer_minutes("25".into());
    data.invoke_clock_command("reset".into());
    data.invoke_clock_command("toggle".into());
    assert!(data.get_clock_text().starts_with("2"), "{}", data.get_clock_text());
    data.invoke_clock_command("reset".into());
    assert!(!data.get_clock_running() && !data.get_clock_paused());
    ui.hide().unwrap();
}

/// The switch, the sessions and the Windows request meet in one place: `Awake`.
#[test]
fn the_pc_stays_awake_only_while_an_agent_works() {
    let (ui, _window) = surface();
    let owner = tools(&ui);
    let data = ui.global::<ToolsData>();
    let held = || owner.borrow().awake.agents;
    data.set_agents_working(true);
    crate::ui_test::settle(&ui);
    assert!(!held(), "off by default");
    data.set_awake_agents(true);
    crate::ui_test::settle(&ui);
    assert!(held());
    assert!(!data.get_awake_active(), "the timed lease is separate");
    data.set_agents_working(false);
    crate::ui_test::settle(&ui);
    assert!(!held());
    ui.hide().unwrap();
}

#[test]
fn sessions_say_what_each_agent_is_doing_with_the_blocked_one_first() {
    let (ui, window) = surface();
    let (host, _events) = crate::host::NativeHost::from_settings(Default::default());
    let send = |provider: &str, id: &str, cwd: &str, event: &str, tool: &str, input: serde_json::Value| {
        nubi_core::host::with(&host, |state| {
            state.on_event(&nubi_core::protocol::HookMsg {
                provider: provider.into(), session_id: id.into(), cwd: Some(cwd.into()), event: event.into(),
                tool_name: Some(tool.into()), tool_input: Some(input), ..Default::default()
            });
        });
    };
    send("claude", "a", "C:\\work\\billing-api", "PermissionRequest", "Bash", serde_json::json!({"command": "git push origin main"}));
    std::thread::sleep(Duration::from_millis(5));
    send("codex", "b", "C:\\work\\web-shop", "PreToolUse", "shell", serde_json::json!({"command": "npm test -- --watch=false"}));
    std::thread::sleep(Duration::from_millis(5));
    send("claude", "c", "C:\\work\\nubi", "PreToolUse", "Edit", serde_json::json!({"file_path": "C:\\work\\nubi\\src\\state.rs"}));
    let mut notch = crate::notch::Notch::connect(&ui, host.clone());
    notch.borrow_mut().update(&ui);
    let _ = &mut notch;
    ui.global::<crate::Theme>().set_reduced(true);
    ui.set_tab(1);
    let rows: Vec<_> = ui.global::<crate::NotchData>().get_sessions().iter().map(|row| (row.name.to_string(), row.activity.to_string())).collect();
    assert_eq!(rows, [
        ("billing-api".to_string(), "Asks to run git push origin main".to_string()),
        ("nubi".to_string(), "Editing state.rs".to_string()),
        ("web-shop".to_string(), "Running npm test -- --watch=false".to_string()),
    ]);
    // As high as the names and the agent on show need.
    crate::ui_test::settle(&ui);
    let height = 68. + ui.get_sessions_content_height();
    ui.set_open_height(height);
    ui.set_along(ui.get_open_width());
    ui.set_depth(height);
    let _ = window;
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(100));
        crate::ui_test::settle(&ui);
    }
    let shot = ui.window().take_snapshot().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/tools");
    std::fs::create_dir_all(&folder).unwrap();
    image::save_buffer(folder.join("sessions.png"), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    ui.hide().unwrap();
}

#[test]
fn always_allow_shows_the_rule_and_needs_a_second_click() {
    use crate::ui_test::{click, settle, tab_to};
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/tools");
    std::fs::create_dir_all(&folder).unwrap();
    let (ui, window) = surface();
    for edge in [0, 3] {
        for mode in ["system", "full"] {
            let settings = nubi_core::settings::Settings {
                edge: if edge == 0 { "top" } else { "right" }.into(),
                questions_mode: mode.into(),
                ..Default::default()
            };
            let (host, _events) = crate::host::NativeHost::from_settings(settings);
            let message = nubi_core::protocol::build_msg("claude", &serde_json::json!({
                "hook_event_name": "PermissionRequest", "session_id": "s", "cwd": "C:\\work\\billing-api", "tool_name": "Bash",
                "tool_input": {"command": "npm test"},
                "permission_suggestions": [{"type": "addRules", "behavior": "allow", "destination": "localSettings",
                    "rules": [{"toolName": "Bash", "ruleContent": "npm test"}]}]
            }), vec![]).unwrap();
            let (tx, mut rx) = tokio::sync::oneshot::channel();
            nubi_core::host::with(&host, |state| {
                state.on_event(&message);
                state.add_pending(&message, tx, 100_000);
            });
            let _notch = crate::notch::Notch::connect(&ui, host.clone());
            ui.global::<crate::NotchData>().set_always_confirm("".into());
            ui.global::<crate::Theme>().set_reduced(true);
            window.set_size(slint::PhysicalSize::new(if edge == 0 { 720 } else { 420 }, 700));
            ui.set_tab(1);
            // Two passes: wrapped text is measured at the width the first one gives it.
            let layout = || for _ in 0..2 {
                settle(&ui);
                let (wide, deep) = (ui.get_open_width(), ui.get_requests_content_height() + 68.);
                ui.set_open_height(deep);
                ui.set_along(if edge == 0 { wide } else { deep });
                ui.set_depth(if edge == 0 { deep } else { wide });
                settle(&ui);
            };
            layout();
            let closed = ui.get_requests_content_height();
            let shot = ui.window().take_snapshot().unwrap();
            image::save_buffer(folder.join(format!("always-{edge}-{mode}-closed.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
            let (at, width, height) = tab_to(&ui, "Always allow…");
            click(&ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
            layout();
            assert!(rx.try_recv().is_err(), "the first click must not answer");
            assert!(ui.get_requests_content_height() > closed);
            let shot = ui.window().take_snapshot().unwrap();
            image::save_buffer(folder.join(format!("always-{edge}-{mode}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
            let (at, width, height) = tab_to(&ui, "Save and allow");
            click(&ui, slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.));
            assert_eq!(rx.try_recv().unwrap().decision, "always", "edge {edge}, {mode}");
        }
    }
    ui.hide().unwrap();
}

/// Motion plays when a tool opens, then ends: an animation left running would redraw forever.
#[test]
fn opening_a_tool_moves_and_then_rests() {
    let (ui, _window) = surface();
    let data = ui.global::<ToolsData>();
    data.set_monitor_rows(Rc::new(VecModel::from(vec![MonitorRow { label: "CPU".into(), value: "60%".into(), percent: 60., ..Default::default() }])).into());
    ui.set_open_height(300.);
    ui.set_along(ui.get_open_width());
    ui.set_depth(300.);
    let frame = |wait: u64| {
        std::thread::sleep(Duration::from_millis(wait));
        crate::ui_test::settle(&ui);
        ui.window().take_snapshot().unwrap().as_bytes().to_vec()
    };
    for (reduced, moves) in [(false, true), (true, false)] {
        ui.global::<crate::Theme>().set_reduced(reduced);
        // A busy PC can miss the whole motion between two frames, so it gets a few tries to be seen.
        let mut late = Vec::new();
        let moved = (0..if moves { 5 } else { 1 }).any(|_| {
            data.set_selected(0);
            frame(700);
            frame(700);
            data.set_selected(7);
            frame(0);
            let early = frame(60);
            late = frame(900);
            early != late
        });
        assert_eq!(moved, moves, "reduced motion {reduced}");
        assert!(late == frame(300), "still moving after it should rest, reduced motion {reduced}");
        assert!(!ui.window().has_active_animations(), "an animation never ends, reduced motion {reduced}");
    }
    ui.hide().unwrap();
}

#[test]
fn tools_fit_the_side_edge() {
    let (ui, window) = surface();
    let data = ui.global::<ToolsData>();
    data.set_monitor_rows(Rc::new(VecModel::from(vec![
        MonitorRow { label: "CPU".into(), value: "12%".into(), percent: 12., ..Default::default() },
        MonitorRow { label: "C:".into(), value: "415 GB".into(), percent: 57., note: "free of 953 GB".into() },
    ])).into());
    data.set_shelf_rows(Rc::new(VecModel::from(vec![ShelfRow { name: "report.pdf".into(), detail: "1.4 MB".into(), path: "C:\\Users\\Owner\\Documents\\report.pdf".into(), ..Default::default() }])).into());
    window.set_size(slint::PhysicalSize::new(420, 860));
    ui.set_edge(3);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/tools");
    std::fs::create_dir_all(&folder).unwrap();
    for tool in 0..=10 {
        data.set_selected(tool);
        crate::ui_test::settle(&ui);
        crate::ui_test::settle(&ui);
        assert!(ui.get_open_width() <= 396., "tool {tool} is {} wide", ui.get_open_width());
        let deep = ui.get_tools_content_height() + 68.;
        ui.set_open_height(deep);
        ui.set_along(deep);
        ui.set_depth(ui.get_open_width());
        crate::ui_test::settle(&ui);
        let shot = ui.window().take_snapshot().unwrap();
        image::save_buffer(folder.join(format!("side-{tool}.png")), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    }
    ui.hide().unwrap();
}
