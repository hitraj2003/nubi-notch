//! Native adapter. Core state owns decisions; UI snapshots are coalesced.
use crate::singleton::Action;
use nubi_core::host::{with, Host, Shared};
use nubi_core::protocol::{HookMsg, Reply};
use nubi_core::state::{now_ms, Alert, Inner, Missed};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
    Arc, Mutex,
};
use tokio::sync::oneshot;

#[derive(Clone)]
pub enum UiEvent {
    Activate(Action),
    LauncherReady(Result<String, String>),
    Alert(Alert),
    OverlayAlert(Alert),
    /// Shows a session in the notch, by key.
    OpenSession(String),
    /// Shows today's work in the notch, under Tools.
    ShowDay,
    Update,
}

#[derive(Clone)]
pub struct NativeHost {
    shared: Shared,
    sender: SyncSender<UiEvent>,
    dirty: Arc<AtomicBool>,
    pub updates: Arc<Mutex<crate::updater::Inner>>,
    /// Gmail, Slack and the to-do list.
    pub today: crate::today::Today,
}

impl NativeHost {
    pub fn new() -> (Self, Receiver<UiEvent>) {
        Self::from_settings(nubi_core::settings::load())
    }

    pub fn from_settings(settings: nubi_core::settings::Settings) -> (Self, Receiver<UiEvent>) {
        let (sender, receiver) = mpsc::sync_channel(64);
        let shared = Shared::default();
        shared.0.lock().unwrap().settings = settings;
        (
            Self {
                shared,
                sender,
                dirty: Arc::new(AtomicBool::new(true)),
                updates: Arc::default(),
                today: Default::default(),
            },
            receiver,
        )
    }

    pub fn post(&self, event: UiEvent) -> Result<(), &'static str> {
        self.sender.try_send(event).map_err(|error| match error {
            TrySendError::Full(_) => "UI event queue is full",
            TrySendError::Disconnected(_) => "UI event loop stopped",
        })?;
        crate::pace::wake();
        Ok(())
    }
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }
    pub fn toggle_dnd(&self) {
        with(self, |state| state.dnd_manual = !state.dnd_manual);
        self.emit_state();
    }

    pub fn save_settings(&self, settings: nubi_core::settings::Settings) -> Result<(), String> {
        nubi_core::settings::save(&settings)?;
        with(self, |state| state.settings = settings);
        nubi_core::poller::kick(self);
        self.emit_state();
        Ok(())
    }

    pub fn alert(&self, mut alert: Alert) {
        let (dnd, settings) = with(self, |state| (dnd_active(state), state.settings.clone()));
        alert.queued = dnd;
        with(self, |state| state.push_alert(alert.clone()));
        self.emit_state();
        if dnd {
            return;
        }
        let fullscreen = !settings.notifications_inside_notch
            && settings.toast_when_fullscreen
            && nubi_core::winutil::fullscreen_active();
        if fullscreen {
            if settings.sounds {
                nubi_core::winutil::beep(&alert.kind);
            }
            let title = format!(
                "{} · {}",
                alert_source(&alert.provider),
                alert.title
            );
            // Installer supplies the production AUMID. Development never registers one.
            if let Err(error) = crate::notifications::show(&title, &alert.body) {
                eprintln!("[nubi] toast: {error}");
            }
        } else {
            let event = if settings.notifications_inside_notch || settings.edge == "top" {
                UiEvent::Alert(alert)
            } else {
                UiEvent::OverlayAlert(alert)
            };
            let _ = self.post(event);
        }
    }
}

/// Writes the note for the daily summary, away from the pipe and the state lock.
fn remember(entry: nubi_core::activity::Entry) {
    static WRITING: Mutex<()> = Mutex::new(());
    std::thread::spawn(move || {
        let _one = WRITING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        nubi_core::activity::note(&nubi_core::settings::data_dir(), &entry);
    });
}

pub(crate) fn alert_source(provider: &str) -> &'static str {
    match provider {
        "codex" => "Codex",
        "nubi" => "Nubi",
        _ => "Claude",
    }
}

pub fn dnd_active(state: &Inner) -> bool {
    if state.dnd_manual {
        return true;
    }
    if let (Some(start), Some(end)) = (state.settings.quiet_start, state.settings.quiet_end) {
        use chrono::Timelike;
        let now = chrono::Local::now();
        let now = now.hour() * 60 + now.minute();
        let start = start as u32 * 60 + state.settings.quiet_start_min as u32;
        let end = end as u32 * 60 + state.settings.quiet_end_min as u32;
        if if start <= end {
            now >= start && now < end
        } else {
            now >= start || now < end
        } {
            return true;
        }
    }
    state.settings.follow_quiet_time && nubi_core::winutil::quiet_time_active()
}

impl Host for NativeHost {
    fn shared(&self) -> &Shared {
        &self.shared
    }
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }
    fn emit_state(&self) {
        self.dirty.store(true, Ordering::Release);
        crate::pace::wake();
    }

    fn on_hook(&self, message: &HookMsg) -> bool {
        if message.event == "StatusLine" {
            if let Some(input) = &message.tool_input {
                let windows = nubi_core::usage::parse_statusline(input);
                if !windows.is_empty() {
                    with(self, |state| {
                        state.claude_live_ms = now_ms();
                        let windows = state.pace.current("claude", windows, now_ms());
                        state.pace.note("claude", &windows, now_ms());
                        state.usage.insert(
                            "claude".into(),
                            nubi_core::state::Usage {
                                provider: "claude".into(),
                                status: "ok".into(),
                                message: None,
                                windows,
                                fetched_ms: Some(now_ms()),
                            },
                        );
                    });
                    self.emit_state();
                }
            }
            return false;
        }
        let terminal = nubi_core::protocol::is_question(
            &message.provider,
            &message.event,
            message.tool_name.as_deref(),
        ) && nubi_core::protocol::question_in_terminal(
            message,
            nubi_core::winutil::pids_focused(message.window, &message.pids),
        );
        let (alert, wanted, note) = with(self, |state| {
            let alert = state.on_event(message);
            let wanted = state.settings.wants(&message.provider)
                && (state.settings.warn_stuck || alert.as_ref().is_none_or(|alert| alert.kind != "stuck"));
            let note = (matches!(message.event.as_str(), "Stop" | "StopFailure")
                && state.settings.remember_day
                && state.settings.wants(&message.provider))
            .then(|| state.sessions.get(&format!("{}:{}", message.provider, message.session_id)))
            .flatten()
            .and_then(nubi_core::activity::of_turn);
            (alert, wanted, note)
        });
        if let Some(note) = note {
            remember(note);
        }
        let key = format!("{}:{}", message.provider, message.session_id);
        with(self, |state| state.take_tasks(&key));
        if let (Some(alert), true) = (alert, wanted) {
            if terminal {
                with(self, |state| state.push_alert(alert));
            } else {
                self.alert(alert);
            }
        }
        self.emit_state();
        terminal
    }

    fn add_pending(&self, message: &HookMsg, reply: oneshot::Sender<Reply>, ttl_ms: u64) -> u64 {
        let id = with(self, |state| state.add_pending(message, reply, ttl_ms));
        self.emit_state();
        id
    }

    fn pending_tick(&self, id: u64, step_ms: u64, hard_ms: u64) -> bool {
        let now = now_ms();
        let (expired, moved) = with(self, |state| match state.pending.get_mut(&id) {
            Some(pending) => {
                let moved = pending.held && pending.expires_ms < hard_ms;
                if moved {
                    pending.expires_ms = pending.expires_ms.saturating_add(step_ms).min(hard_ms);
                }
                (now >= pending.expires_ms, moved)
            }
            None => (true, false),
        });
        if moved && now % 1000 < step_ms {
            self.emit_state();
        }
        expired
    }

    fn remove_pending(&self, id: u64, timed_out: bool) {
        with(self, |state| {
            if let Some(pending) = state.pending.remove(&id) {
                if timed_out {
                    state.missed.push(Missed {
                        id: pending.id,
                        kind: pending.kind,
                        provider: pending.provider,
                        session_key: pending.session_key,
                        folder: pending.folder,
                        name: pending.name,
                        created_ms: pending.created_ms,
                    });
                }
            }
        });
        self.emit_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_decisions_survive_coalesced_ui_updates_and_timeout_moves_to_terminal() {
        let (host, _events) = NativeHost::from_settings(Default::default());
        let message = HookMsg {
            provider: "claude".into(),
            session_id: "test".into(),
            event: "PermissionRequest".into(),
            ..Default::default()
        };
        let (tx, mut rx) = oneshot::channel();
        let id = host.add_pending(&message, tx, 1000);
        with(&host, |state| {
            state.pending.get_mut(&id).unwrap().held = true
        });
        let expiry = with(&host, |state| state.pending[&id].expires_ms);
        host.pending_tick(id, 250, expiry + 100);
        assert_eq!(
            with(&host, |state| state.pending[&id].expires_ms),
            expiry + 100
        );
        with(&host, |state| {
            state.answer(
                id,
                Reply {
                    decision: "allow".into(),
                    message: None,
                    answers: None,
                },
            )
        })
        .unwrap();
        assert_eq!(rx.try_recv().unwrap().decision, "allow");
        host.remove_pending(id, false);
        let (tx, _rx) = oneshot::channel();
        let id = host.add_pending(&message, tx, 1000);
        host.remove_pending(id, true);
        assert_eq!(with(&host, |state| state.missed[0].id), id);
    }
}

#[cfg(test)]
mod alert_routing_tests {
    use super::*;
    use nubi_core::settings::Settings;
    #[test]
    fn ordinary_alerts_use_notch_or_overlay_and_dnd_only_queues() {
        for (edge, inside) in ["top", "bottom", "left", "right"]
            .into_iter()
            .flat_map(|edge| [(edge, false), (edge, true)])
        {
            let settings = Settings {
                edge: edge.into(),
                sounds: false,
                toast_when_fullscreen: false,
                notifications_inside_notch: inside,
                follow_quiet_time: false,
                quiet_start: None,
                quiet_end: None,
                ..Default::default()
            };
            let (host, events) = NativeHost::from_settings(settings);
            let alert = Alert {
                ts: 0,
                provider: "claude".into(),
                kind: "done".into(),
                title: "Done".into(),
                body: "Example".into(),
                session_key: None,
                queued: false,
            };
            host.alert(alert.clone());
            match events.try_recv().unwrap() {
                UiEvent::Alert(_) => assert!(inside || edge == "top"),
                UiEvent::OverlayAlert(_) => assert!(!inside && edge != "top"),
                _ => panic!("wrong ordinary alert event"),
            }
            assert!(events.try_recv().is_err());
            with(&host, |state| {
                assert_eq!(state.alerts.len(), 1);
                state.dnd_manual = true;
            });
            host.alert(alert);
            assert!(events.try_recv().is_err());
            with(&host, |state| {
                assert!(state.alerts.iter().any(|alert| alert.queued))
            });
        }
    }
}
