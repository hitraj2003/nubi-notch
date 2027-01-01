//! Tells a phone that is not connected that something happened, through ntfy.sh. Others can read that, so it is
//! always one of four fixed sentences: never a name, a folder, a command or a question.
use crate::host::NativeHost;
use nubi_core::host::with;
use nubi_core::state::now_ms;
use nubi_phone::Push;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

const KINDS: [(&str, &str); 4] = [
    ("needs", "An agent needs you"),
    ("done", "An agent is finished"),
    ("limit", "A limit is almost reached"),
    ("battery", "The PC battery is low"),
];
/// ntfy takes 250 messages a day, so all but "needs" are rare.
const RARE_MS: u64 = 5 * 60_000;
/// Two questions at once are one message.
const NEEDS_MS: u64 = 10_000;
const LOW: u8 = 15;

/// `push` from the phone. Without a topic: off.
pub fn wanted(action: &Value) -> Result<Option<Push>, String> {
    let Some(topic) = action["topic"].as_str() else { return Ok(None) };
    let secret = topic.strip_prefix("nubi-").unwrap_or_default();
    // It becomes part of an address, so nothing else is let through.
    if secret.len() != 26 || !secret.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return Err("This topic is not one of the Nubi app".into());
    }
    let asked = action["kinds"].as_array().ok_or("What should it tell?")?;
    let kinds = KINDS.iter().map(|(kind, _)| *kind).filter(|kind| asked.iter().any(|a| a == kind)).map(String::from).collect();
    Ok(Some(Push { topic: topic.into(), kinds }))
}

/// What waits, what finished and which limits are high: compared with the look before.
#[derive(Default, Clone, PartialEq)]
struct Seen {
    asks: Vec<String>,
    done: HashMap<String, u64>,
    limits: Vec<String>,
    low: bool,
}

/// What is new since the look before, the important first.
fn news(old: &Seen, new: &Seen) -> Vec<&'static str> {
    let mut all = Vec::new();
    if new.asks.iter().any(|ask| !old.asks.contains(ask)) {
        all.push("needs");
    }
    // An agent seen for the first time may have finished long ago.
    if new.done.iter().any(|(key, at)| old.done.get(key).is_some_and(|before| at > before)) {
        all.push("done");
    }
    if new.limits.iter().any(|limit| !old.limits.contains(limit)) {
        all.push("limit");
    }
    if new.low && !old.low {
        all.push("battery");
    }
    all
}

fn look(host: &NativeHost) -> Seen {
    let low = crate::controls::sys::power::read().0.is_some_and(|b| !b.plugged && b.percent <= LOW);
    with(host, |state| {
        let mut seen = Seen { low, ..Default::default() };
        seen.asks = state.pending.values().filter(|p| state.settings.wants(&p.provider)).map(|p| p.id.to_string()).collect();
        for s in state.sessions.values().filter(|s| state.settings.wants(&s.provider)) {
            if !s.stuck.is_empty() {
                seen.asks.push(format!("stuck {}", s.key));
            }
            // 0: it is known, but has not finished yet.
            seen.done.insert(s.key.clone(), s.done.as_ref().map_or(0, |done| done.ended_ms));
        }
        for usage in state.usage.values().filter(|u| state.settings.wants(&u.provider)) {
            seen.limits.extend(usage.windows.iter().filter(|w| w.used_percent >= 90.0).map(|w| format!("{} {}", nubi_core::accounts::key(&usage.provider, &usage.account), w.id)));
        }
        seen
    })
}

/// When each phone was last told each kind.
#[derive(Default)]
struct Told(HashMap<(String, &'static str), u64>);
impl Told {
    fn may(&mut self, phone: &str, kind: &'static str, now: u64) -> bool {
        let wait = if kind == "needs" { NEEDS_MS } else { RARE_MS };
        let last = self.0.entry((phone.into(), kind)).or_default();
        let may = now.saturating_sub(*last) >= wait;
        if may {
            *last = now;
        }
        may
    }
}

/// Runs as long as Nubi does; does nothing while no phone wants to be told.
pub fn start(host: NativeHost) {
    std::thread::spawn(move || {
        let (mut old, mut told) = (None::<Seen>, Told::default());
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let phones: Vec<_> = host.phone.server().map(|server| server.phones().into_iter().filter(|p| p.push.is_some() && !server.online(&p.id)).collect()).unwrap_or_default();
            if phones.is_empty() {
                // What happens while a phone is connected, it sees itself.
                old = None;
                continue;
            }
            let new = look(&host);
            let kinds = old.as_ref().map(|old| news(old, &new)).unwrap_or_default();
            old = Some(new);
            for phone in phones {
                let Some(push) = phone.push else { continue };
                for kind in &kinds {
                    if push.kinds.iter().any(|k| k == kind) && told.may(&phone.id, kind, now_ms()) {
                        // A failure is not repeated: the next event tells again.
                        _ = send(&push.topic, kind);
                    }
                }
            }
        }
    });
}

fn send(topic: &str, kind: &str) -> Result<(), String> {
    let text = KINDS.iter().find(|(k, _)| *k == kind).ok_or("unknown")?.1;
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
    agent.post(&format!("https://ntfy.sh/{topic}")).set("Click", "nubi://agents").send_string(text).map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_topic_of_the_app_is_taken() {
        let good = "nubi-abcdefghijkmnpqrstuvwxyz23";
        let push = wanted(&json!({ "do": "push", "topic": good, "kinds": ["done", "needs", "everything"] })).unwrap().unwrap();
        assert_eq!((push.topic.as_str(), push.kinds), (good, vec!["needs".to_string(), "done".into()]));
        assert_eq!(wanted(&json!({ "do": "push" })), Ok(None));
        for bad in ["nubi-short", "../../x", "nubi-abcdefghijkmnpqrstuvwx/z", "other-abcdefghijkmnpqrstuvwxyz"] {
            assert!(wanted(&json!({ "topic": bad, "kinds": [] })).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_what_is_new_is_told() {
        let done = |at: u64| HashMap::from([("claude:one".to_string(), at)]);
        let old = Seen { asks: vec!["1".into()], done: done(5), ..Default::default() };
        assert!(news(&old, &old).is_empty());
        let new = Seen { asks: vec!["1".into(), "2".into()], done: done(9), limits: vec!["claude week".into()], low: true };
        assert_eq!(news(&old, &new), ["needs", "done", "limit", "battery"]);
        assert!(news(&Seen::default(), &Seen { done: done(9), ..Default::default() }).is_empty(), "finished before anyone looked");
    }

    #[test]
    fn a_phone_is_not_told_too_often() {
        let mut told = Told::default();
        let now = 100 * RARE_MS;
        assert!(told.may("a", "done", now) && !told.may("a", "done", now + 60_000) && told.may("b", "done", now + 60_000));
        assert!(told.may("a", "done", now + RARE_MS));
        assert!(told.may("a", "needs", now) && !told.may("a", "needs", now + 1000) && told.may("a", "needs", now + NEEDS_MS));
    }
}
