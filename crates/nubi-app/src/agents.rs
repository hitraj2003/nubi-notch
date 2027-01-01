//! Looks after the agents in the background: types waiting tasks, notices silence and limits that
//! will not last, and tells when the person comes back.
use crate::host::NativeHost;
use chrono::{DateTime, Local};
use nubi_core::{
    host::{with, Host},
    state::{now_ms, Alert},
    winutil,
};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(500);
/// Someone typing in the agent's terminal goes first.
const TYPING_MS: u64 = 5000;
const IDLE_MS: u64 = 10 * 60_000;
const AWAY_MS: u64 = 5 * 60_000;

/// Away: the screen is locked, or nobody touched the PC for a while.
#[derive(Default)]
struct Presence {
    since: Option<u64>,
}
impl Presence {
    /// Returns from when to when the person was away, once they are back.
    fn step(&mut self, now: u64, idle_ms: u64, locked: bool, watching: bool) -> Option<(u64, u64)> {
        match self.since {
            None => {
                if locked || (idle_ms >= IDLE_MS && !watching) {
                    self.since = Some(now.saturating_sub(idle_ms));
                }
                None
            }
            Some(from) if !locked && idle_ms < TYPING_MS => {
                self.since = None;
                (now.saturating_sub(from) >= AWAY_MS).then_some((from, now))
            }
            _ => None,
        }
    }
}

/// "Used up at about 4:10 PM, 50 min before it resets."
fn limit_words(out: i64, resets_at: i64) -> String {
    let out = crate::notch::models::rough(out);
    let at = DateTime::from_timestamp(out, 0).map(|at| crate::tools::time_of_day(at.with_timezone(&Local))).unwrap_or_default();
    let early = nubi_core::work::duration((resets_at - out).max(0) as u64 * 1000);
    format!("At this pace it is used up around {at}, {early} before it resets.")
}

pub fn start(host: NativeHost) {
    let spawned = std::thread::Builder::new().name("nubi-agents".into()).spawn(move || {
        let mut presence = Presence::default();
        let (mut last, mut awake) = (now_ms(), 0);
        let mut ticks = 0u64;
        loop {
            std::thread::sleep(TICK);
            let now = now_ms();
            // A gap means that the PC slept.
            if now.saturating_sub(last) > 60_000 {
                awake = now;
            }
            last = now;
            ticks += 1;
            send_tasks(&host);
            if ticks.is_multiple_of(2) && with(&host, |state| state.settings.away_card) {
                if let Some((from, to)) = presence.step(now, winutil::input_idle_ms(), winutil::session_locked(), winutil::fullscreen_active()) {
                    with(&host, |state| state.away = state.away(from, to).or(state.away.take()));
                    host.emit_state();
                }
            }
            if ticks.is_multiple_of(20) {
                watch(&host, now, awake);
            }
        }
    });
    if let Err(error) = spawned {
        eprintln!("[nubi] agents: {error}");
    }
}

fn send_tasks(host: &NativeHost) {
    let now = now_ms();
    if with(host, |state| state.check_typed(now)) {
        host.emit_state();
    }
    let waiting: Vec<_> = with(host, |state| {
        state
            .sessions
            .values()
            .filter_map(|session| Some((session.key.clone(), session.queue.first()?.now, session.window, session.pids.clone())))
            .collect()
    });
    for (key, asked, window, pids) in waiting {
        if !asked && winutil::input_idle_ms() < TYPING_MS && winutil::pids_focused(window, &pids) {
            continue;
        }
        let Some((target, task)) = with(host, |state| state.next_task(&key, now)) else {
            continue;
        };
        host.emit_state();
        let result = target.type_text(&task.text);
        with(host, |state| state.task_typed(&key, task, result));
        host.emit_state();
    }
}

fn watch(host: &NativeHost, now: u64, awake: u64) {
    let alerts = with(host, |state| {
        let mut alerts = state.check_silence(now, awake);
        if !state.settings.warn_stuck {
            alerts.clear();
        }
        alerts.retain(|alert| state.settings.wants(&alert.provider));
        if state.settings.warn_limit {
            for usage in state.usage.values().filter(|usage| usage.status == "ok" && state.settings.wants(&usage.provider)) {
                let key = nubi_core::accounts::key(&usage.provider, &usage.account);
                for window in &usage.windows {
                    let Some(out) = state.pace.should_warn(&key, window, now) else { continue };
                    alerts.push(Alert {
                        ts: now,
                        provider: usage.provider.clone(),
                        kind: "limit".into(),
                        title: if usage.account.is_empty() { "Limit will not last".into() } else { format!("Limit of {} will not last", nubi_core::accounts::title(&key)) },
                        body: limit_words(out, window.resets_at.unwrap_or(out)),
                        session_key: None,
                        queued: false,
                    });
                }
            }
        }
        alerts
    });
    for alert in alerts {
        host.alert(alert);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIN: u64 = 60_000;
    const NOW: u64 = 1_000 * MIN;

    #[test]
    fn coming_back_is_told_once_and_only_after_a_real_absence() {
        let mut presence = Presence::default();
        assert_eq!(presence.step(NOW, 9 * MIN, false, false), None);
        assert_eq!(presence.step(NOW, 0, false, false), None, "never left");
        // Locked: typing the password is not coming back.
        assert_eq!(presence.step(NOW, 0, true, false), None);
        assert_eq!(presence.step(NOW + 20 * MIN, 100, true, false), None);
        assert_eq!(presence.step(NOW + 21 * MIN, 100, false, false), Some((NOW, NOW + 21 * MIN)));
        assert_eq!(presence.step(NOW + 21 * MIN, 100, false, false), None);
        // A short lock.
        presence.step(NOW, 0, true, false);
        assert_eq!(presence.step(NOW + 2 * MIN, 0, false, false), None);
        // No lock, just gone. A film in full screen is not an absence.
        assert_eq!(presence.step(NOW, 11 * MIN, false, true), None);
        assert_eq!(presence.step(NOW + MIN, 0, false, true), None);
        presence.step(NOW, 11 * MIN, false, false);
        assert_eq!(presence.step(NOW + 5 * MIN, 0, false, false), Some((NOW - 11 * MIN, NOW + 5 * MIN)));
    }

    #[test]
    fn the_limit_warning_says_when_and_how_early() {
        let out = 1_800_000_000;
        let words = limit_words(out, out + 50 * 60);
        assert!(words.contains(&crate::tools::time_of_day(DateTime::from_timestamp(out, 0).unwrap().with_timezone(&Local))), "{words}");
        assert!(words.ends_with("50 min before it resets."), "{words}");
        assert!(limit_words(out, out + 95 * 60).ends_with("1 h 35 min before it resets."));
    }

    #[test]
    fn windows_answers_the_presence_questions() {
        assert!(winutil::input_idle_ms() < 60 * 24 * 60 * MIN);
        winutil::session_locked();
    }
}
