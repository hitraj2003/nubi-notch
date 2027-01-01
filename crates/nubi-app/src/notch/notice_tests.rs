//! The question card under the closed notch, on every edge.
use super::*;
use crate::{host::UiEvent, notch::notice, singleton::Action};
use nubi_core::state::{Alert, Notice};

fn crashed() -> Notice {
    Notice { id: "crash".into(), title: "Nubi closed by itself. Report it?".into(), yes: "See the report".into(), no: "Not now".into() }
}

#[test]
fn a_question_hangs_under_the_closed_notch_top() { hangs("top"); }
#[test]
fn a_question_hangs_under_the_closed_notch_right() { hangs("right"); }
#[test]
fn a_question_hangs_under_the_closed_notch_bottom() { hangs("bottom"); }
#[test]
fn a_question_hangs_under_the_closed_notch_left() { hangs("left"); }

fn hangs(edge: &str) {
    let window = crate::ui_test::window(720, 700);
    for theme in ["dark", "light"] {
        let (host, events) = NativeHost::from_settings(Settings {
            edge: edge.into(),
            notch_theme: theme.into(),
            follow_quiet_time: false,
            reduce_motion: true,
            notifications_inside_notch: true,
            notch_on_hover: false,
            ..Default::default()
        });
        let ui = NotchWindow::new().unwrap();
        let notch = Notch::connect(&ui, host.clone());
        notice::connect(&ui, host.clone());
        let side = edge == "left" || edge == "right";
        window.set_size(if side { slint::PhysicalSize::new(420, 860) } else { slint::PhysicalSize::new(720, 700) });
        ui.set_ready(true);
        ui.show().unwrap();
        let stage = Stage { ui, notch, host };
        assert_eq!(stage.layout(false).0, 1);

        notice::ask(&stage.host, crashed());
        notice::ask(&stage.host, crashed());
        assert_eq!(with(&stage.host, |state| state.notices.len()), 1, "one of each");
        let (view, [along, depth, ..]) = stage.layout(false);
        assert_eq!(view, 2, "{edge}");
        let (width, height) = if side { (depth, along) } else { (along, depth) };
        assert_eq!((width, height), (f64::from(stage.ui.get_question_width()), f64::from(stage.ui.get_question_height())));
        assert!(width <= if side { 336. } else { 528. } && height <= 104., "{edge}: {width} x {height}");
        assert!(stage.ui.get_question_card_shown(), "{edge}: all of it is inside the shape");
        stage.save(&format!("notice-{edge}-{theme}"));

        // The keyboard and a screen reader reach both answers, and a resting pointer moves neither.
        let spot = |label: &str| {
            let (at, width, height) = tab_to(&stage.ui, label);
            slint::LogicalPosition::new(at.x + width / 2., at.y + height / 2.)
        };
        let before = [spot("See the report"), spot("Not now")];
        stage.notch.borrow_mut().hovering = true;
        stage.notch.borrow_mut().update(&stage.ui);
        assert_eq!(stage.notch.borrow_mut().view(&stage.ui).0, 2, "{edge}: the pointer does not open the notch");
        settle(&stage.ui);
        assert_eq!([spot("See the report"), spot("Not now")], before, "{edge}");

        // Do not disturb hides it and gives it back.
        stage.host.toggle_dnd();
        assert_ne!(stage.layout(false).0, 2, "{edge}: nothing hangs during Do not disturb");
        stage.host.toggle_dnd();
        assert_eq!(stage.layout(false).0, 2);

        // The update offer goes before it, and an alert before both.
        let data = stage.ui.global::<NotchData>();
        data.set_update(crate::NotchUpdate { id: "1".into(), version: "0.2.0".into(), phase: "available".into(), ..Default::default() });
        stage.layout(false);
        assert!(stage.ui.get_update_card_shown() && !stage.ui.get_question_card_shown(), "{edge}");
        data.set_update(Default::default());

        stage.press("Not now");
        assert!(with(&stage.host, |state| state.notices.is_empty()));
        assert!(events.try_recv().is_err(), "Not now does nothing more");
        stage.notch.borrow_mut().hovering = false;
        assert_ne!(stage.layout(false).0, 2);

        notice::ask(&stage.host, crashed());
        stage.layout(false);
        stage.press("See the report");
        assert!(with(&stage.host, |state| state.notices.is_empty()));
        assert!(matches!(events.try_recv(), Ok(UiEvent::Activate(Action::Crash))));

        // A click on the next question counts only 400 ms after the last one, so a double click does not answer it.
        std::thread::sleep(std::time::Duration::from_millis(450));
        notice::ask(&stage.host, Notice { id: "daily".into(), title: "Your day is ready to look at".into(), yes: "Look".into(), no: "Not today".into() });
        stage.layout(false);
        stage.save(&format!("notice-daily-{edge}-{theme}"));
        stage.press("Look");
        assert!(matches!(events.try_recv(), Ok(UiEvent::ShowDay)));

        notice::ask(&stage.host, crashed());
        stage.layout(false);
        stage.notch.borrow_mut().alert(Alert { ts: now_ms(), provider: "claude".into(), kind: "done".into(), title: "Task complete".into(), body: "Review ready".into(), session_key: None, queued: false });
        stage.layout(false);
        assert!(!stage.ui.get_question_card_shown(), "{edge}: the alert goes first");
        stage.ui.hide().unwrap();
    }
}
