use super::*;
use crate::notch::NotchKeys;

#[test]
fn the_keys_open_and_close_the_notch_and_give_the_keyboard_back() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let (host, _events) = NativeHost::from_settings(Settings::default());
    let ui = NotchWindow::new().unwrap();
    let notch = Notch::connect(&ui, host.clone());
    let data = ui.global::<NotchData>();
    ui.global::<Theme>().set_reduced(true);
    ui.set_ready(true);
    ui.set_along(620.);
    ui.set_depth(440.);
    ui.set_open_height(440.);
    ui.show().unwrap();
    window.set_size(slint::PhysicalSize::new(720, 700));
    let mut keys = NotchKeys::default();
    let (app, mine) = (7, 9);
    // What the main loop does after an event.
    let follow = || {
        let view = notch.borrow_mut().view(&ui).0;
        ui.set_view_mode(view);
        ui.set_opened(view == 3);
        slint::platform::update_timers_and_animations();
    };
    follow();
    assert!(!ui.get_opened());

    assert_eq!(keys.press(&ui, &notch, app, mine), None);
    follow();
    assert!(ui.get_opened() && ui.get_typing(), "open, with the keyboard in it");

    assert_eq!(keys.press(&ui, &notch, mine, mine), Some(app), "the keyboard goes back");
    follow();
    assert!(!ui.get_opened());

    // Another window is clicked: it goes. Only the one the keys opened, and not while the pointer is over it.
    assert_eq!(keys.press(&ui, &notch, app, mine), None);
    follow();
    keys.left(&ui, false);
    follow();
    assert!(!ui.get_opened());
    keys.press(&ui, &notch, app, mine);
    follow();
    keys.left(&ui, true);
    keys.left(&ui, false);
    follow();
    assert!(ui.get_opened());
    keys.press(&ui, &notch, mine, mine);
    follow();
    assert!(!ui.get_opened());

    // Open because of the pointer only: the keys put the keyboard in it and leave it open.
    notch.borrow_mut().pointer(true, &ui);
    notch.borrow_mut().clicked = true;
    follow();
    assert!(ui.get_opened());
    assert_eq!(keys.press(&ui, &notch, app, mine), None);
    follow();
    assert!(ui.get_opened() && ui.get_typing());

    // Words in a text box do not keep it open, and they stay.
    let message = question_message(serde_json::json!([{"question":"Why?", "options":[]}]));
    let (tx, _rx) = tokio::sync::oneshot::channel();
    host.add_pending(&message, tx, 60_000);
    notch.borrow_mut().update(&ui);
    ui.set_tab(1);
    let settle = || {
        for _ in 0..3 {
            let mut pixels = vec![PremultipliedRgbaColor::default(); 720 * 700];
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 720);
            });
            slint::platform::update_timers_and_animations();
        }
    };
    let key = |text: slint::SharedString| {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    };
    settle();
    for _ in 0..32 {
        if data.get_input_focused() {
            break;
        }
        key(slint::platform::Key::Tab.into());
        settle();
    }
    assert!(data.get_input_focused());
    key("because".into());
    settle();
    assert_eq!(keys.press(&ui, &notch, mine, mine), Some(app));
    settle();
    notch.borrow_mut().update(&ui);
    follow();
    assert!(!ui.get_opened(), "one press closes it");
    assert_eq!(data.get_requests().row_data(0).unwrap().custom, "because");
    ui.hide().unwrap();
}
