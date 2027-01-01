//! Background loop: usage polling (5-minute floor, persisted 429 backoff) and session sweep.
use crate::host::Host;
use crate::state::Usage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static KICK: AtomicBool = AtomicBool::new(false);
/// Set by the user's Refresh button: fetch every provider now, even during a 429 backoff and
/// while Claude's status line is live.
static FORCE: AtomicBool = AtomicBool::new(false);

pub fn force(_app: &impl Host) {
    FORCE.store(true, Ordering::SeqCst);
    KICK.store(true, Ordering::SeqCst);
}

/// Ask for a refresh on the next tick. Backoff from a 429 is still honoured.
pub fn kick(_app: &impl Host) {
    KICK.store(true, Ordering::SeqCst);
}

pub fn start(app: impl Host) {
    let history = crate::forecast::load();
    app.shared().0.lock().unwrap_or_else(|e| e.into_inner()).pace.restore(&history);
    std::thread::spawn(move || {
        let mut next = crate::usage::load_backoff();
        loop {
            let kicked = KICK.swap(false, Ordering::SeqCst);
            let forced = FORCE.swap(false, Ordering::SeqCst);
            let now = (crate::state::now_ms() / 1000) as i64;
            // Files are read outside the lock.
            let open = crate::accounts::open_sessions();
            let settings = {
                let st = app.shared();
                let mut g = st.0.lock().unwrap_or_else(|e| e.into_inner());
                g.sweep();
                g.meet(&open);
                g.settings.clone()
            };
            let mut keys: Vec<String> = crate::accounts::all().iter().map(|(name, _)| crate::accounts::key("claude", name)).collect();
            keys.push("codex".into());
            for p in keys.iter().map(String::as_str) {
                let claude = p != "codex";
                if !settings.wants(crate::accounts::parts(p).0) {
                    continue;
                }
                let due = next.get(p).copied().unwrap_or(0);
                let backing_off = {
                    let st = app.shared();
                    let g = st.0.lock().unwrap_or_else(|e| e.into_inner());
                    g.usage.get(p).is_some_and(|u| u.status == "backoff")
                };
                if now < due && !forced && !(kicked && !backing_off) {
                    continue;
                }
                // Claude numbers arrive from the status line while a session is open; the API is
                // only a fallback when none has reported for 30 minutes.
                if claude && !forced {
                    let st = app.shared();
                    let live =
                        st.0.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .live_ms.get(p).copied().unwrap_or(0);
                    if live > 0 && crate::state::now_ms().saturating_sub(live) < 30 * 60 * 1000 {
                        continue;
                    }
                }
                let out = crate::usage::fetch(p);
                let st = app.shared();
                let mut g = st.0.lock().unwrap_or_else(|e| e.into_inner());
                let (u, n): (Usage, i64) = crate::usage::apply(p, out, g.usage.get(p));
                if u.status == "ok" {
                    g.pace.note(p, &u.windows, crate::state::now_ms());
                }
                g.usage.insert(p.to_string(), u);
                // Claude's API is only a fallback now: ask it at most every 30 minutes.
                let n = if claude {
                    n.max(now + 30 * 60)
                } else {
                    n
                };
                next.insert(p.to_string(), n);
                let mut persisted = next.clone();
                persisted.retain(|k, _| g.usage.get(k).is_some_and(|x| x.status == "backoff"));
                drop(g);
                crate::usage::save_backoff(&persisted);
            }
            // The status line adds readings too, so this does not depend on a poll above.
            let history = app.shared().0.lock().unwrap_or_else(|e| e.into_inner()).pace.unsaved();
            if let Some(history) = history {
                crate::forecast::save(&history);
            }
            app.emit_state();
            for _ in 0..30 {
                if KICK.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
}
