use super::*;
use nubi_core::session_actions::Target;
use nubi_core::settings::Settings;

const SHOP: &str = r"C:\Work\shop";

fn host() -> NativeHost {
    NativeHost::from_settings(Settings { phone_folders: vec![SHOP.into(), r"C:\Work\blog".into()], ..Default::default() }).0
}

fn ask(who: &str, text: &str) -> Value {
    json!({ "do": "start", "folder": id_of(SHOP), "who": who, "text": text })
}

/// A session reports itself from a terminal with this process number.
fn reports(state: &mut Inner, id: &str, cwd: &str, pid: u32) {
    state.on_event(&HookMsg { provider: "claude".into(), session_id: id.into(), event: "SessionStart".into(), cwd: Some(cwd.into()), ..Default::default() });
    let session = state.sessions.get_mut(&format!("claude:{id}")).unwrap();
    session.pids = vec![pid];
    session.action_target = Some(Target { pid, born: 1, provider: "claude".into() });
}

fn shop() -> Wanted {
    Wanted { folder: SHOP.into(), who: "claude", text: "Fix the basket".into() }
}

fn queue(host: &NativeHost, key: &str) -> Vec<String> {
    with(host, |state| state.sessions[key].queue.iter().map(|task| task.text.clone()).collect())
}

#[test]
fn a_folder_keeps_its_id_and_a_wrong_start_is_refused() {
    let host = host();
    let check = |action: Value| with(&host, |state| wanted(state, &action).map(|it| (it.folder, it.text)));
    assert_eq!(check(ask("claude", "  Fix it \n")).unwrap(), (SHOP.into(), "Fix it".into()));
    assert!(check(ask("codex", &"é".repeat(4000))).is_ok());
    for wrong in [ask("cmd", "x"), ask("claude", " \n"), ask("claude", &"x".repeat(4001)), json!({ "do": "start", "folder": SHOP, "who": "claude", "text": "x" }), json!({ "do": "start", "who": "claude", "text": "x" })] {
        assert!(check(wrong).is_err());
    }
    // Another order does not move it, and one that is off is refused.
    with(&host, |state| state.settings.phone_folders.reverse());
    assert_eq!(check(ask("claude", "x")).unwrap().0, SHOP);
    with(&host, |state| state.settings.phone_folders.retain(|folder| folder != SHOP));
    assert!(check(ask("claude", "x")).unwrap_err().contains("not turned on"));
}

#[test]
fn a_program_nubi_does_not_hear_is_refused() {
    let host = host();
    with(&host, |state| state.hooks.insert("codex".into(), false));
    assert!(with(&host, |state| wanted(state, &ask("codex", "x")).is_err() && wanted(state, &ask("claude", "x")).is_ok()));
    with(&host, |state| state.settings.providers = "codex".into());
    assert!(with(&host, |state| wanted(state, &ask("claude", "x")).is_err()));
}

#[test]
fn one_start_at_a_time_and_a_failed_one_stays() {
    let mut starts = Starts::default();
    let one = starts.begin("f1".into(), "claude").unwrap();
    assert!(starts.begin("f1".into(), "codex").is_err() && starts.forget(one).is_err());
    assert_eq!(starts.shown(Instant::now()), json!([{ "id": 1, "folder": "f1", "who": "claude", "state": "starting", "why": "", "key": null }]));
    starts.set(one, State::Failed("No answer".into()));
    let two = starts.begin("f2".into(), "codex").unwrap();
    starts.set(two, State::Running("codex:a".into()));
    let later = Instant::now() + SHOW_RUNNING;
    assert_eq!(starts.shown(Instant::now())[1]["key"], "codex:a");
    assert_eq!(starts.shown(later), json!([{ "id": 1, "folder": "f1", "who": "claude", "state": "failed", "why": "No answer", "key": null }]));
    starts.forget(one).unwrap();
    assert_eq!(starts.shown(later), json!([]));
}

#[test]
fn only_the_session_in_the_opened_terminal_gets_the_task() {
    let host = host();
    with(&host, |state| reports(state, "old", SHOP, 7));
    let before: HashSet<String> = with(&host, |state| state.sessions.keys().cloned().collect());
    with(&host, |state| {
        reports(state, "twin", SHOP, 8);
        reports(state, "elsewhere", r"C:\Work\blog", 7);
        reports(state, "ours", "c:/work/shop", 7);
    });
    let done = follow(&host, &shop(), &before, Duration::from_secs(5), |pid| pid == 7);
    assert_eq!(done, State::Running("claude:ours".into()));
    assert_eq!(queue(&host, "claude:ours"), ["Fix the basket"]);
    for other in ["claude:old", "claude:twin", "claude:elsewhere"] {
        assert!(queue(&host, other).is_empty(), "{other}");
    }
}

#[test]
fn a_start_without_a_session_says_what_may_be_wrong() {
    let host = host();
    with(&host, |state| reports(state, "twin", SHOP, 8));
    let wait = |wanted: Wanted| follow(&host, &wanted, &HashSet::new(), Duration::from_millis(50), |pid| pid == 7);
    assert!(matches!(wait(shop()), State::Failed(why) if why.contains("trust this folder")));
    assert!(matches!(wait(Wanted { who: "codex", ..shop() }), State::Failed(why) if why.contains("first message")));
    assert!(queue(&host, "claude:twin").is_empty());
}

#[test]
fn what_is_turned_off_while_it_starts_gives_no_task() {
    let host = host();
    with(&host, |state| {
        reports(state, "ours", SHOP, 7);
        state.settings.phone_can.start = false;
    });
    let run = || follow(&host, &shop(), &HashSet::new(), Duration::from_secs(5), |_| true);
    assert!(matches!(run(), State::Failed(why) if why.contains("turned off")));
    with(&host, |state| {
        state.settings.phone_can.start = true;
        state.settings.phone_folders.clear();
    });
    assert!(matches!(run(), State::Failed(why) if why.contains("turned off")));
    assert!(queue(&host, "claude:ours").is_empty());
}

#[test]
fn folders_come_last_used_first() {
    let all = ["C:\\a", "C:\\c", "C:\\b"].map(String::from).to_vec();
    assert_eq!(in_order(all, &[("c:/c/".into(), 5), ("C:\\c".into(), 9), ("C:\\x".into(), 20)]), ["C:\\c", "C:\\a", "C:\\b"]);
}

#[test]
fn the_phone_gets_only_folders_that_are_on_and_exist() {
    let here = std::env::temp_dir().to_string_lossy().into_owned();
    let host = NativeHost::from_settings(Settings { phone_folders: vec![r"C:\not\there".into(), here.clone()], ..Default::default() }).0;
    let mut seen = json!({});
    for _ in 0..200 {
        view(&host, &mut seen);
        if seen["folders"][0].is_object() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen, json!({ "folders": [{ "id": id_of(&here), "name": folders::name(&here), "path": here }], "starts": [] }));
    with(&host, |state| state.settings.phone_folders.clear());
    view(&host, &mut seen);
    assert_eq!(seen["folders"], json!([]), "at once");
}

#[test]
fn a_process_is_known_by_its_command_line() {
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new("cmd.exe").args(["/c", "pause & rem nubi-test-7-"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).creation_flags(0x0800_0000).spawn().unwrap();
    let line = command_line(child.id());
    _ = child.kill();
    _ = child.wait();
    assert!(line.unwrap().contains("nubi-test-7-"));
    assert!(!command_line(std::process::id()).unwrap().contains("nubi-test-7-"));
    assert_eq!(command_line(0), None);
}

#[test]
fn only_a_working_agent_is_stopped() {
    let host = host();
    let key = "claude:one";
    let refused = |state: &str| with(&host, |inner| {
        inner.sessions.get_mut(key).unwrap().state = state.into();
        working(inner, key).is_err()
    });
    assert!(with(&host, |state| working(state, key).is_err()));
    with(&host, |state| reports(state, "one", SHOP, 4));
    assert!(refused("idle") && refused("done") && refused("waiting") && refused("stale"));
    assert!(!refused("working"));
    // The number belongs to another process by now, so nothing is typed.
    assert!(act(&host, "phone", &json!({ "do": "stop", "key": key })).is_err());
    with(&host, |state| {
        state.sessions.get_mut(key).unwrap().turn.started_ms = 5;
        stopped(state, key, 4);
        assert_eq!(state.sessions[key].state, "working", "it works on something new");
        stopped(state, key, 5);
        assert_eq!((state.sessions[key].state.as_str(), state.sessions[key].activity.as_str()), ("idle", "Stopped by you"));
        state.sessions.get_mut(key).unwrap().action_target = None;
        state.sessions.get_mut(key).unwrap().state = "working".into();
        assert!(working(state, key).is_err());
    });
}

#[test]
fn trust_and_an_unnamed_start_are_refused() {
    let host = host();
    for action in [json!({ "do": "trust", "start": 1 }), json!({ "do": "forget-start" })] {
        assert!(act(&host, "phone", &action).is_err());
    }
    assert!(act(&host, "phone", &json!({ "do": "forget-start", "start": 9 })).is_ok(), "it is gone already");
}
