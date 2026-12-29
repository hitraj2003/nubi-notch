use super::*;
use nubi_core::inbox::Item;
use nubi_core::settings::Settings;
use serde_json::{json, Value};

/// Slack with one unread chat that names a meeting in four minutes. `gone`: the person took the permission back.
#[derive(Default)]
struct Fake { gone: Mutex<bool>, asked: Mutex<Vec<String>> }
impl Net for Fake {
    fn get(&self, url: &str, token: &str) -> Result<Value, Fault> {
        self.asked.lock().unwrap().push(format!("{url} {token}"));
        if *self.gone.lock().unwrap() {
            return Ok(json!({"ok": false, "error": "token_revoked"}));
        }
        Ok(if url.contains("users.conversations") {
            json!({"ok": true, "channels": [{"id": "D1", "user": "U1"}]})
        } else if url.contains("users.info") {
            json!({"ok": true, "user": {"profile": {"display_name": "Ann"}}})
        } else {
            json!({"ok": true, "channel": {"unread_count_display": 1, "latest": {"user": "U1", "ts": format!("{}.1", now_ms() / 1000), "text": "join <https://zoom.us/j/1>"}}})
        })
    }
    fn post(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, Fault> {
        Ok(json!({"ok": true, "access_token": "second", "refresh_token": "r2", "expires_in": 43200}))
    }
}
fn host(name: &str) -> (NativeHost, Arc<Fake>, PathBuf) {
    let (host, _) = NativeHost::from_settings(Settings { follow_quiet_time: false, sounds: false, notifications_inside_notch: true, ..Default::default() });
    let data = std::env::temp_dir().join(format!("nubi-today-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let net = Arc::new(Fake::default());
    host.today.set_env(Env { data: data.clone(), net: net.clone(), open: |_| true, client: |_| Some("me".into()) });
    (host, net, data)
}
impl Today {
    /// As if this had been read just now.
    pub(crate) fn pretend(&self, service: Service, batch: Batch) {
        let mut book = self.book();
        *book.place(service) = Place { stage: Stage::On, batch, next: Some(Instant::now() + EVERY), key: Key { access: "k".into(), account: "me@acme.com".into(), ..Default::default() }, ..Default::default() };
    }
}

#[test]
fn a_saved_sign_in_is_renewed_read_and_forgotten() {
    let (host, net, data) = host("life");
    keys::save(&data, "slack", &Key { access: "first".into(), refresh: "r1".into(), expires: 10, user: "ME".into(), account: "Acme".into() }).unwrap();
    host.today.load();
    let mut readers = Readers::default();
    let now = now_ms() as i64;
    host.today.tick(&host, &mut readers, now);
    assert!(keys::load::<Key>(&data, "slack").is_some_and(|key| key.access == "second" && key.refresh == "r2"), "the renewed key is kept");
    assert!(net.asked.lock().unwrap().iter().all(|asked| asked.ends_with("second")));
    assert_eq!(host.today.state(Service::Slack), ("on", "Acme".to_string()));
    assert_eq!(host.today.book().places[1].batch.items.len(), 1);
    // Within the minute it does not ask again.
    let asked = net.asked.lock().unwrap().len();
    host.today.tick(&host, &mut readers, now);
    assert_eq!(net.asked.lock().unwrap().len(), asked);
    // Off: the file, the messages and the card are gone, and Slack is told.
    assert!(with(&host, |state| state.notices.iter().any(|notice| notice.id == "meeting")));
    host.today.disconnect(&host, Service::Slack);
    assert!(!data.join("slack.bin").exists() && host.today.book().places[1].batch == Batch::default());
    assert!(with(&host, |state| state.notices.is_empty()));
    assert!(net.asked.lock().unwrap().last().unwrap().contains("auth.revoke"));
    let _ = std::fs::remove_dir_all(data);
}

#[test]
fn a_permission_that_was_taken_back_asks_for_a_new_sign_in() {
    let (host, net, data) = host("gone");
    keys::save(&data, "slack", &Key { access: "a".into(), user: "ME".into(), ..Default::default() }).unwrap();
    host.today.load();
    *net.gone.lock().unwrap() = true;
    host.today.tick(&host, &mut Readers::default(), now_ms() as i64);
    assert_eq!(host.today.state(Service::Slack).0, "again");
    let _ = std::fs::remove_dir_all(data);
}

fn meeting(id: &str, start_ms: i64, join: &str) -> Meeting {
    Meeting { id: id.into(), source: "gmail".into(), title: "Weekly sync".into(), from: "Ann Lee".into(), start_ms, end_ms: start_ms + 3_600_000, join: join.into(), open: "https://mail.google.com/mail/#all/1".into() }
}

#[test]
fn a_meeting_is_announced_once_and_its_card_goes_when_it_moves() {
    let (host, _, data) = host("meeting");
    let now = now_ms() as i64;
    let set = |start| host.today.pretend(Service::Gmail, Batch { items: vec![], meetings: vec![meeting("gmail:1", start, "https://zoom.us/j/1")] });
    let cards = || with(&host, |state| state.notices.len());
    set(now + 20 * 60_000);
    host.today.remind(&host, now);
    assert_eq!((cards(), with(&host, |state| state.alerts.len())), (0, 0));
    for _ in 0..2 {
        host.today.remind(&host, now + 16 * 60_000);
    }
    assert_eq!((cards(), with(&host, |state| state.alerts.len())), (1, 1));
    assert_eq!(with(&host, |state| state.alerts[0].title.clone()), "Weekly sync starts in 4 min");
    set(now + 90 * 60_000);
    host.today.remind(&host, now + 16 * 60_000);
    assert_eq!(cards(), 0, "moved: the old card goes");
    let _ = std::fs::remove_dir_all(data);
}

#[test]
fn to_dos_are_kept_encrypted_and_strange_addresses_do_not_open() {
    let (host, _, data) = host("list");
    host.today.add("  buy \n milk ", "");
    host.today.add("Ann: invoice", "https://mail.google.com/mail/#all/1");
    host.today.add("Ann: invoice", "https://mail.google.com/mail/#all/1");
    host.today.add("   ", "");
    assert_eq!(host.today.book().todos.iter().map(|todo| todo.text.clone()).collect::<Vec<_>>(), ["buy milk", "Ann: invoice"]);
    assert!(!std::fs::read(data.join("todos.bin")).unwrap().windows(4).any(|part| part == b"milk"));
    host.today.done("1");
    host.today.load();
    assert_eq!(host.today.book().todos.len(), 1);
    assert!(host.today.open("https://zoom.us/j/1") && !host.today.open("https://evil.com/") && !host.today.open("file:///C:/x.exe"));
    let _ = std::fs::remove_dir_all(data);
}

#[test]
fn times_are_said_as_people_say_them() {
    let now = Local::now().date_naive().and_hms_opt(10, 0, 0).unwrap().and_local_timezone(Local).unwrap().timestamp_millis();
    assert_eq!(when(now, now), "Now");
    assert_eq!(when(now + 12 * 60_000, now), "in 12 min");
    assert!(when(now + DAY_MS, now).starts_with("Tomorrow "));
    assert_eq!(short("abcdef", 4), "abc…");
}

pub(crate) fn example(now: i64) -> (Batch, Batch) {
    let item = |id: &str, source: &str, from: &str, text: &str, ago: i64, open: &str| Item { id: id.into(), source: source.into(), from: from.into(), text: text.into(), at_ms: now - ago * 60_000, open: open.into(),
        reply: (source == "gmail").then(|| nubi_core::inbox::Reply { to: "ann@acme.com".into(), subject: text.into() }) };
    (
        Batch {
            items: vec![
                item("1", "gmail", "Ann Lee", "Invoice for December, please check it before Friday so that we can pay in time", 3, "https://mail.google.com/mail/#all/1"),
                item("2", "gmail", "A very long name of a person or a company that writes", "Hi", 190, "https://mail.google.com/mail/#all/2"),
            ],
            meetings: vec![meeting("gmail:1", now + 4 * 60_000, "https://zoom.us/j/1"), meeting("gmail:2", now + 26 * 3_600_000, "")],
        },
        Batch { items: vec![item("3", "slack", "Ravi", "can you look at the pull request?", 12, "https://slack.com/app_redirect?channel=D1")], meetings: vec![] },
    )
}

/// A new mail, a wrong address, a browser that does not open, and a text that is too long: words are never lost.
#[test]
fn a_mail_written_in_the_notch_opens_filled_in() {
    static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let _window = crate::ui_test::window(720, 700);
    let (host, net, data) = host("mail");
    let ui = NotchWindow::new().unwrap();
    host.today.bind(&ui, &host);
    host.today.pretend(Service::Gmail, example(now_ms() as i64).0);
    let set_open = |open| host.today.set_env(Env { data: data.clone(), net: net.clone(), open, client: |_| Some("me".into()) });
    let copied = Rc::new(std::cell::RefCell::new(String::new()));
    let seen = copied.clone();
    ui.global::<crate::ToolsData>().on_copy_text(move |_, text| *seen.borrow_mut() = text.into());
    let page = ui.global::<TodayData>();
    let go = |to: &str, body: &str| {
        page.set_writing(true);
        page.set_mail_to(to.into());
        page.set_mail_body(body.into());
        page.invoke_mail(page.get_mail_to(), page.get_mail_subject(), page.get_mail_body());
        host.today.show(&ui);
        (page.get_mail_error().to_string(), page.get_mail_body().to_string(), page.get_writing())
    };
    set_open(|_| false);
    let (error, body, writing) = go("bob", "Hello");
    assert!(error.contains("not a mail address") && body == "Hello" && writing);
    let (error, body, writing) = go("bob@acme.com", "Hello");
    assert!(error.contains("did not open") && body == "Hello" && writing);
    set_open(|url| { OPENED.lock().unwrap().push(url.into()); true });
    assert_eq!(go("bob@acme.com", "Hello"), (String::new(), String::new(), false));
    let url = OPENED.lock().unwrap().last().unwrap().clone();
    assert!(url.contains("authuser=me%40acme.com") && url.contains("to=bob%40acme.com") && url.ends_with("body=Hello"), "{url}");
    let long = "word ".repeat(3000);
    let (error, body, writing) = go("bob@acme.com", &long);
    assert!(error.contains("Ctrl+V") && body == long && writing);
    assert_eq!(*copied.borrow(), long);
    assert!(!OPENED.lock().unwrap().last().unwrap().contains("body="));
    let _ = std::fs::remove_dir_all(data);
}
