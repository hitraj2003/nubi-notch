//! The Daily summary page, its setting and its notch message.
use super::*;
use crate::daily::{Env, Watch};
use crate::{DailyData, ui_test::tab_to};
use chrono::{Local, TimeZone};
use nubi_core::daily::{self, Brief, Line, Project};
use std::sync::{Arc, Mutex};

fn line(id: &str, kind: &str, text: &str, detail: &str, state: &str) -> Line {
    Line { id: id.into(), kind: kind.into(), text: text.into(), detail: detail.into(), state: state.into(), ..Default::default() }
}

fn sample() -> Brief {
    let shop = vec![
        line("fix:shop", "Fixes", "fix the login redirect on slow connections; the date in the list is wrong; the export fails; and 4 more", "7 requests, 1 h 35 min, 4 files changed, tests passed, 2 commits", ""),
        line("test:shop", "Tests and checks", "SECRET report export", "1 request, 8 min, tests failed", "failed"),
    ];
    let notes = vec![line("build:notes", "New work", "Sort the list by date", "1 request, 3 min", "unfinished")];
    Brief {
        projects: vec![
            Project { name: "shop".into(), folder: "C:\\shop".into(), only_claude: shop.clone(), lines: shop, ..Default::default() },
            Project { name: "notes".into(), folder: "C:\\notes".into(), only_codex: notes.clone(), lines: notes, ..Default::default() },
        ],
    }
}

/// An environment in a folder of its own, with a writer that keeps the prompt it was given.
fn env(name: &str, brief: Brief, writers: &[&str], prompts: Arc<Mutex<Vec<String>>>, answer: Result<&'static str, &'static str>) -> Env {
    let data = std::env::temp_dir().join(format!("daily-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let writers: Vec<String> = writers.iter().map(|w| w.to_string()).collect();
    Env {
        data,
        brief: Arc::new(move |_| brief.clone()),
        writers: Arc::new(move || writers.clone()),
        ask: Arc::new(move |_, prompt| {
            prompts.lock().unwrap().push(prompt.into());
            answer.map(String::from).map_err(String::from)
        }),
    }
}

fn open(env: &Env) -> ParityPanel {
    crate::daily::set_env(env.clone());
    let panel = ParityPanel::new().unwrap();
    crate::daily::bind(&panel);
    panel.global::<Theme>().set_reduced(true);
    panel.show().unwrap();
    panel.set_page(5);
    crate::ui_test::settle(&panel);
    panel
}

#[test]
fn ticks_texts_and_own_lines_are_kept() {
    let _window = crate::ui_test::window(1100, 760);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let env = env("flow", sample(), &["claude"], prompts.clone(), Ok("Written by Claude."));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    let today = Local::now().date_naive();
    let day = || daily::load(&env.data, &today);
    assert_eq!(data.get_stage(), "idle");
    data.invoke_show_today();
    assert_eq!(data.get_stage(), "brief");
    assert_eq!(data.get_groups().row_count(), 2);

    data.invoke_tick("test:shop".into());
    data.invoke_add("  Call with the team  ".into());
    data.invoke_add("   ".into());
    assert_eq!(day().left_out, ["test:shop"]);
    assert_eq!(day().added.len(), 1);
    assert!(!data.get_groups().row_data(0).unwrap().rows.row_data(1).unwrap().ticked);

    data.invoke_write();
    let prompt = prompts.lock().unwrap().last().unwrap().clone();
    assert!(!prompt.contains("SECRET") && prompt.contains("Call with the team"), "{prompt}");
    assert_eq!(data.get_text(), "Written by Claude.");

    // Typing adds one text of the person's own; more typing changes only that one.
    for text in ["Mine", "Mine, better"] {
        data.invoke_edited(text.into());
        data.invoke_left();
    }
    let texts = |day: daily::Day| day.reports.into_iter().map(|r| (r.by, r.text)).collect::<Vec<_>>();
    assert_eq!(texts(day()), [("claude".into(), "Written by Claude.".into()), ("you".into(), "Mine, better".into())]);
    data.invoke_write();
    assert_eq!(texts(day()).len(), 3);
    assert_eq!(texts(day())[1].1, "Mine, better");

    // The own line is removed again, and everything unticked: nothing to write.
    let own = day().added[0].1.id.clone();
    data.invoke_remove(own.into());
    assert!(day().added.is_empty());
    for id in ["fix:shop", "build:notes"] {
        data.invoke_tick(id.into());
    }
    assert!(!data.get_any_ticked());

    // A new window shows the same day without asking again, and reads it again.
    panel.hide().unwrap();
    panel.set_page(0);
    let again = ParityPanel::new().unwrap();
    crate::daily::bind(&again);
    assert_eq!(again.global::<DailyData>().get_stage(), "brief");
    let _ = std::fs::remove_dir_all(&env.data);
}

#[test]
fn without_claude_or_codex_a_plain_list_is_made_and_new_lines_go_last() {
    let _window = crate::ui_test::window(1100, 760);
    let env = env("plain", sample(), &[], Default::default(), Err("unused"));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    data.invoke_show_today();
    assert_eq!(data.get_writer(), "");
    data.invoke_write();
    assert_eq!(data.get_text(), "");
    data.invoke_make_list();
    assert!(data.get_text().contains("Sort the list by date"), "{}", data.get_text());

    let mut more = sample();
    more.projects[0].lines.insert(0, line("build:shop", "New work", "Newest", "", ""));
    let rows = data.get_groups().row_data(0).unwrap().rows;
    crate::daily::set_env(Env { brief: Arc::new(move |_| more.clone()), ..env.clone() });
    // The env is taken when a read starts.
    data.invoke_entered();
    let ids: Vec<String> = rows.iter().map(|row| row.id.into()).collect();
    assert_eq!(ids, ["fix:shop", "test:shop", "build:shop"]);
    panel.hide().unwrap();
    let _ = std::fs::remove_dir_all(&env.data);
}

#[test]
fn the_work_of_one_agent_or_of_both_goes_in() {
    let window = crate::ui_test::window(900, 580);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let env = env("pick", sample(), &["claude", "codex"], prompts.clone(), Ok("Text."));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    data.invoke_show_today();
    crate::ui_test::settle(&panel);
    let prompt = || {
        data.invoke_write();
        prompts.lock().unwrap().last().unwrap().clone()
    };
    assert!(prompt().contains("login redirect") && prompt().contains("Sort the list"));
    assert_eq!((data.get_without(), data.get_writer()), ("".into(), "Claude".into()));

    // The bar is on show without scrolling, and stays where it is when the lines scroll.
    crate::ui_test::settle(&panel);
    let (at, width, height) = tab_to(&panel, "Claude's work");
    assert!(at.y + height <= 580.);
    panel.global::<PanelData>().set_feed_y(-60.);
    crate::ui_test::settle(&panel);
    assert_eq!(tab_to(&panel, "Claude's work").0.y, at.y);

    click(&window, at.x + width / 2., at.y + height / 2.);
    assert_eq!((data.get_without(), data.get_writer()), ("claude".into(), "Codex".into()));
    let only = prompt();
    assert!(!only.contains("login redirect") && only.contains("Sort the list"), "{only}");
    // The last one stays on; the other comes back with its ticks.
    data.invoke_pick("codex".into());
    assert_eq!(data.get_without(), "claude");
    data.invoke_pick("claude".into());
    assert_eq!((data.get_without(), data.get_groups().row_count()), ("".into(), 2));
    panel.hide().unwrap();
    let _ = std::fs::remove_dir_all(&env.data);
}

#[test]
fn a_text_is_rewritten_kept_and_follows_the_own_style() {
    let _window = crate::ui_test::window(1100, 900);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let env = env("rewrite", sample(), &["claude"], prompts.clone(), Ok("**Second** text."));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    let last = || prompts.lock().unwrap().last().unwrap().clone();
    data.invoke_show_today();
    data.invoke_rewrite("formal".into());
    assert!(prompts.lock().unwrap().is_empty(), "nothing to rewrite yet");
    data.invoke_make_list();
    let first = data.get_text();
    data.invoke_rewrite("formal".into());
    assert!(last().contains("formal") && last().contains("Sort the list by date"), "{}", last());
    assert_eq!((data.get_text(), data.get_place(), data.get_places()), ("Second text.".into(), 2, 2));

    // Back to the first; what is typed there becomes a new text, and the first stays.
    data.invoke_turn(-1);
    assert_eq!((data.get_text(), data.get_place()), (first.clone(), 1));
    data.invoke_turn(-1);
    assert_eq!(data.get_place(), 1);
    data.invoke_edited("Third".into());
    data.invoke_turn(1);
    assert_eq!((data.get_text(), data.get_place(), data.get_places()), ("Third".into(), 3, 3));
    let kept: Vec<String> = daily::load(&env.data, &Local::now().date_naive()).reports.into_iter().map(|r| r.text).collect();
    assert_eq!(kept, [first.as_str(), "Second text.", "Third"]);

    // The example goes along with every new summary, is kept, and can be forgotten.
    data.invoke_teach("Hi team, here is my day".into());
    assert_eq!(daily::load_style(&env.data), "Hi team, here is my day");
    assert_eq!((data.get_format(), data.get_formats().row_count()), (5, 6), "a new style is used at once");
    data.invoke_write();
    assert!(last().contains("Hi team, here is my day"));
    data.invoke_pick_format(2);
    data.invoke_write();
    assert!(last().contains("daily standup") && !last().contains("Hi team"));
    assert_eq!(daily::load_format(&env.data, "Hi team"), "standup");
    data.invoke_rewrite("style".into());
    assert!(last().contains("Hi team, here is my day"));
    data.invoke_teach("".into());
    data.invoke_write();
    assert!(!last().contains("Hi team") && data.get_style() == "");

    // Every button is on the page and reachable.
    crate::ui_test::settle(&panel);
    for name in ["Shorter", "Longer", "Formal", "Casual", "Bullets", "Paragraph", "Fix spelling", "Earlier text", "Copy the summary", "Format of the summary", "Teach your style"] {
        tab_to(&panel, name);
    }
    panel.hide().unwrap();
    let _ = std::fs::remove_dir_all(&env.data);
}

/// Dragging over the text marks it and does not move the page; a click deep in a long text does not jump to its top.
#[test]
fn the_mouse_selects_the_text() {
    use slint::platform::{PointerEventButton, WindowEvent};
    let window = crate::ui_test::window(900, 580);
    let long: &'static str = Box::leak((0..60).map(|i| format!("- Line {i} of the day")).collect::<Vec<_>>().join("\n").into_boxed_str());
    let env = env("select", sample(), &["claude"], Default::default(), Ok(long));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    data.invoke_show_today();
    data.invoke_write();
    let page = panel.global::<PanelData>();
    page.set_feed_y(-300.);
    crate::ui_test::settle(&panel);
    let at = |x: f32, y: f32| slint::LogicalPosition::new(x, y);
    window.dispatch_event(WindowEvent::PointerMoved { position: at(400., 160.) });
    window.dispatch_event(WindowEvent::PointerPressed { position: at(400., 160.), button: PointerEventButton::Left });
    for y in [180., 220., 260., 300.] {
        window.dispatch_event(WindowEvent::PointerMoved { position: at(400., y) });
        crate::ui_test::settle(&panel);
    }
    window.dispatch_event(WindowEvent::PointerReleased { position: at(400., 300.), button: PointerEventButton::Left });
    crate::ui_test::settle(&panel);
    assert_eq!(page.get_feed_y(), -300., "the page stays");
    let shot = panel.window().take_snapshot().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    image::save_buffer(folder.join("daily-selected.png"), shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
    // One letter takes the place of everything that was marked.
    crate::ui_test::key(&panel, "x");
    data.invoke_left();
    let kept = daily::load(&env.data, &Local::now().date_naive()).reports.pop().unwrap().text;
    assert!(kept.lines().count() < 56 && kept.contains("Line 0 ") && kept.contains("Line 59 "), "{kept}");
    panel.hide().unwrap();
    let _ = std::fs::remove_dir_all(&env.data);
}

#[test]
fn the_question_is_asked_once_and_only_with_work() {
    let env = env("asked", sample(), &[], Default::default(), Err("unused"));
    let (host, _events) = NativeHost::from_settings(Settings { daily_at: "18:00".into(), follow_quiet_time: false, ..Default::default() });
    let at = |day, hour| Local.with_ymd_and_hms(2026, 12, day, hour, 0, 0).earliest().unwrap();
    let up = |host: &NativeHost| with(host, |s| s.notices.iter().filter(|n| n.id == "daily").count());
    let mut watch = Watch::default();
    watch.tick(&host, &env, at(27, 17));
    assert_eq!(up(&host), 0);
    with(&host, |s| s.dnd_manual = true);
    watch.tick(&host, &env, at(27, 19));
    assert_eq!(up(&host), 1, "do not disturb only hides the card");
    // Answered: it does not come back that day.
    with(&host, |s| s.notices.clear());
    watch.tick(&host, &env, at(27, 20));
    assert_eq!(up(&host), 0);
    // The next day it is asked again, and taken down at midnight.
    watch.tick(&host, &env, at(28, 19));
    assert_eq!(up(&host), 1);
    watch.tick(&host, &env, at(29, 0));
    assert_eq!(up(&host), 0);
    // Turned off while it is up.
    watch.tick(&host, &env, at(29, 19));
    assert_eq!(up(&host), 1);
    with(&host, |s| s.settings.daily_at.clear());
    watch.tick(&host, &env, at(29, 20));
    assert_eq!(up(&host), 0);
    // No work: nothing is asked, and the day counts as asked.
    with(&host, |s| s.settings.daily_at = "18:00".into());
    let quiet = Env { brief: Arc::new(|_| Brief::default()), ..env.clone() };
    watch.tick(&host, &quiet, at(30, 19));
    assert_eq!(up(&host), 0);
    assert!(daily::load(&env.data, &at(30, 19).date_naive()).asked);
    let _ = std::fs::remove_dir_all(&env.data);
}

#[test]
fn the_summary_time_is_off_on_picked_or_refused() {
    let owner = Panel::new(&Settings::default());
    let mut state = owner.borrow_mut();
    state.edit("daily_at", "on").unwrap();
    assert_eq!(state.draft.value("daily_at"), "18:00");
    state.edit("daily_at", "time=9:5").unwrap();
    assert_eq!(state.draft.value("daily_at"), "09:05");
    for broken in ["time=24:00", "time=9", "time=a:00", "soon"] {
        assert!(state.edit("daily_at", broken).is_err(), "{broken}");
    }
    assert_eq!(state.draft.value("daily_at"), "09:05");
    state.edit("daily_at", "off").unwrap();
    assert_eq!(state.draft.value("daily_at"), "");
    let broken = Settings { daily_at: "7 pm".into(), ..Default::default() };
    assert!(crate::panel_settings::validate(&broken).is_err());
}

#[test]
fn every_name_in_the_side_list_opens_its_own_page() {
    let _window = crate::ui_test::window(900, 580);
    let panel = ParityPanel::new().unwrap();
    panel.global::<Theme>().set_reduced(true);
    panel.show().unwrap();
    for (name, page, pane) in [
        ("Inbox", 0, 0), ("Sessions", 1, 0), ("Usage", 2, 0), ("Alerts", 3, 0), ("Daily summary", 5, 0),
        ("General", 4, 0), ("Appearance", 4, 1), ("Notifications", 4, 4), ("Connections", 4, 6), ("About", 4, 7),
    ] {
        let (at, width, height) = tab_to(&panel, name);
        assert!(at.y + height <= 580. - 48., "{name} runs into Do not disturb");
        click(&_window, at.x + width / 2., at.y + height / 2.);
        assert_eq!(panel.get_page(), page, "{name}");
        if page == 4 {
            assert_eq!(panel.get_pane(), pane, "{name}");
        }
    }
    panel.hide().unwrap();
}

#[test]
fn daily_pictures() {
    let window = crate::ui_test::window(1100, 760);
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native/redesign");
    std::fs::create_dir_all(&folder).unwrap();
    let shoot = |panel: &ParityPanel, name: &str| {
        for dark in [false, true] {
            panel.global::<Theme>().set_dark(dark);
            let theme = if dark { "dark" } else { "light" };
            for (width, height) in [(1100, 760), (900, 580)] {
                crate::ui_test::settle(panel);
                render(&window, 1., width, height, Some(&folder.join(format!("daily-{name}-{theme}-{width}.png"))));
            }
        }
    };
    let text = "You fixed the login redirect and added a test for it.\nThe report export failed its tests.\nSorting by date is not finished.";
    let mut own = sample();
    own.projects[1].lines.push(line("write:notes", "Writing", "Write the release notes", "1 request, 12 min", ""));
    let env = env("pictures", own, &["claude", "codex"], Default::default(), Ok(text));
    let panel = open(&env);
    let data = panel.global::<DailyData>();
    shoot(&panel, "idle");
    data.invoke_show_today();
    data.invoke_add("Call with the team about next week".into());
    data.invoke_tick("test:shop".into());
    shoot(&panel, "brief");
    panel.global::<PanelData>().set_feed_y(-270.);
    shoot(&panel, "brief-end");
    data.set_writing(true);
    shoot(&panel, "writing");
    data.set_writing(false);
    data.set_error("The summary could not be written: claude took too long".into());
    crate::ui_test::settle(&panel);
    panel.global::<PanelData>().set_feed_y(-270.);
    shoot(&panel, "error");
    data.set_error("".into());
    data.invoke_write();
    panel.global::<PanelData>().set_feed_y(0.);
    shoot(&panel, "text");
    data.invoke_teach("Hi team, today I finished the login fix. Tomorrow: the export.".into());
    data.invoke_rewrite("formal".into());
    shoot(&panel, "rewritten");
    data.set_teaching(true);
    shoot(&panel, "teach");
    data.set_teaching(false);
    data.set_stage("empty".into());
    data.set_written(false);
    shoot(&panel, "empty");
    panel.hide().unwrap();

    // The two new rows of the Notifications page.
    let (host, _reply, _) = fixture();
    with(&host, |s| s.settings.daily_at = "18:00".into());
    let notch_ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&notch_ui, host.clone());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let panel = ParityPanel::new().unwrap();
    let state = Panel::new(&with(&host, |s| s.settings.clone()));
    let services = Services { host, runtime: runtime.handle().clone(), register: Rc::new(|_| Ok(())), notch, notch_ui: notch_ui.as_weak() };
    Panel::bind(&panel, state, services);
    panel.global::<Theme>().set_reduced(true);
    panel.show().unwrap();
    panel.set_page(4);
    panel.set_pane(4);
    panel.invoke_discard();
    crate::ui_test::settle(&panel);
    shoot(&panel, "setting");
    panel.global::<PanelData>().set_settings_y(-520.);
    shoot(&panel, "setting-end");
    panel.hide().unwrap();
    let _ = std::fs::remove_dir_all(&env.data);
}
