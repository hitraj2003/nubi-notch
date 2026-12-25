//! Live island state and ordered core decisions. UI drafts survive snapshots.
pub(crate) mod actions;
pub(crate) mod models;
pub(crate) mod session;
mod update;
pub(crate) use update::connect_update;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod render_tests;
use crate::{
    host::NativeHost, DeskSection, NotchData, NotchProvider, NotchRequest, NotchSession,
    NotchWindow, Theme,
};
use models::*;
use nubi_core::{
    host::{with, Host},
    protocol::Reply,
    state::{now_ms, Alert, Inner},
};
use slint::{ComponentHandle, Model, VecModel};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

pub struct Notch {
    host: NativeHost,
    sessions: Rc<VecModel<NotchSession>>,
    providers: Rc<VecModel<NotchProvider>>,
    requests: Rc<VecModel<NotchRequest>>,
    desk: Rc<VecModel<DeskSection>>,
    drafts: BTreeMap<u64, Draft>,
    holds: Rc<Holds>,
    seen: BTreeSet<u64>,
    // When each running session began this stretch of work.
    working: BTreeMap<String, u64>,
    pub hovering: bool,
    pub clicked: bool,
    pub dragging: bool,
    fold_since: Instant,
    popup: Option<Instant>,
    alerts: VecDeque<Alert>,
    alert: Option<(Alert, Instant)>,
    alert_gap: Option<Instant>,
    delayed: Vec<(Alert, Instant)>,
    refresh: Option<(Instant, u64)>,
    refresh_error: String,
    pub drag_requested: bool,
    update_id: Option<u64>,
    update_shown: Option<Instant>,
    // The agent on show in the Sessions tab, by key. Empty: what happened while the person was away, or no agents.
    opened: String,
    // The names in the order they stand in.
    order: Vec<String>,
    // Is the folder of this agent under git?
    repo: (String, bool),
    story: Rc<VecModel<crate::StoryRow>>,
    files: Rc<VecModel<slint::SharedString>>,
    tasks: Rc<VecModel<crate::NotchTask>>,
    // Unsent words per session.
    words: BTreeMap<String, String>,
    away: Rc<VecModel<crate::AwayAgent>>,
    away_shown: u64,
}

impl Notch {
    pub fn connect(ui: &NotchWindow, host: NativeHost) -> Rc<RefCell<Self>> {
        ui.global::<crate::Fixture>()
            .on_usage_color(|percent, soft| crate::usage_color::color(f64::from(percent), soft));
        let this = Rc::new(RefCell::new(Self {
            host,
            sessions: Rc::default(),
            providers: Rc::default(),
            requests: Rc::default(),
            desk: Rc::default(),
            drafts: BTreeMap::new(),
            holds: Rc::default(),
            seen: BTreeSet::new(),
            working: BTreeMap::new(),
            hovering: false,
            clicked: false,
            dragging: false,
            fold_since: Instant::now(),
            popup: None,
            alerts: VecDeque::new(),
            alert: None,
            alert_gap: None,
            delayed: Vec::new(),
            refresh: None,
            refresh_error: String::new(),
            drag_requested: false,
            update_id: None,
            update_shown: None,
            opened: String::new(),
            order: Vec::new(),
            repo: Default::default(),
            story: Rc::default(),
            files: Rc::default(),
            tasks: Rc::default(),
            words: BTreeMap::new(),
            away: Rc::default(),
            away_shown: 0,
        }));
        session::connect(ui, &this);
        let data = ui.global::<NotchData>();
        data.set_sessions(this.borrow().sessions.clone().into());
        data.set_providers(this.borrow().providers.clone().into());
        data.set_requests(this.borrow().requests.clone().into());
        data.set_desk_sections(this.borrow().desk.clone().into());
        let weak = ui.as_weak();
        data.on_request_key(move |key, control| {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            let data = ui.global::<NotchData>();
            let requests = data.get_requests();
            let focused = data.get_focused_request();
            let Some(request) = requests
                .iter()
                .find(|row| !row.missed && row.id == focused)
                .or_else(|| {
                    requests
                        .iter()
                        .find(|row| !row.missed && row.id == data.get_keyboard_request())
                })
                .or_else(|| requests.iter().find(|row| !row.missed))
            else {
                return false;
            };
            if !request.question {
                let decision = match (control, key.to_lowercase().as_str()) {
                    (true, "y") => "allow", (true, "n") => "deny", _ => return false,
                };
                data.invoke_answer(request.id, decision.into());
                return true;
            }
            if control || data.get_input_focused() { return false; }
            let count = request.options.row_count() as i32;
            let previous = if data.get_keyboard_request() == request.id || focused == request.id {
                data.get_keyboard_option()
            } else { -1 };
            let direction = if key == slint::SharedString::from(slint::platform::Key::UpArrow) {
                -1
            } else if key == slint::SharedString::from(slint::platform::Key::DownArrow) {
                1
            } else {
                0
            };
            if direction != 0 && count > 0 {
                let index = if previous < 0 {
                    if direction > 0 {
                        0
                    } else {
                        count - 1
                    }
                } else {
                    (previous + direction).rem_euclid(count)
                };
                data.set_keyboard_request(request.id.clone());
                data.set_keyboard_option(index);
                data.set_focused_request(request.id);
                return true;
            }
            // Tab-focused buttons and option scopes handle their own activation.
            if (key == "\n" || key == " ") && data.get_keyboard_request() != request.id {
                return false;
            }
            if key == "\n" {
                if request.can_submit { data.invoke_submit(request.id); }
                return true;
            }
            if key != " " || previous < 0 || previous >= count { return false; }
            data.set_keyboard_request(request.id.clone());
            data.set_keyboard_option(previous);
            data.invoke_select_option(request.id, previous);
            true
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_answer(move |id, decision| {
            if let (Ok(id), Some(ui)) = (id.parse(), weak.upgrade()) {
                let mut this = owner.borrow_mut();
                this.answer(id, &decision, None, &ui);
                this.update(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_choose(move |id, index| {
            if let (Ok(id), Some(ui)) = (id.parse(), weak.upgrade()) {
                let mut this = owner.borrow_mut();
                let host = this.host.clone();
                let advance = with(&host, |state| {
                    let Some(pending) = state.pending.get(&id) else {
                        return false;
                    };
                    let draft = this.drafts.entry(id).or_default();
                    let question = draft.question(pending);
                    let Ok(index) = usize::try_from(index) else {
                        return false;
                    };
                    let Some(label) = question["options"][index]["label"].as_str() else {
                        return false;
                    };
                    let multi = question["multiSelect"].as_bool().unwrap_or(false);
                    let key = question["question"].as_str().unwrap_or("").to_owned();
                    let selected = draft.answers.entry(key).or_default();
                    if !multi {
                        selected.clear();
                    }
                    if selected.iter().any(|item| item == label) {
                        selected.retain(|item| item != label);
                    } else {
                        selected.push(label.into());
                    }
                    !multi
                });
                if advance {
                    this.advance(id, &ui);
                }
                this.update(&ui);
            }
        });
        // Keyboard selection does not advance single-select questions until Enter.
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_select_option(move |id, index| {
            if let (Ok(id), Some(ui), Ok(index)) = (id.parse(), weak.upgrade(), usize::try_from(index)) {
                let mut this = owner.borrow_mut();
                let host = this.host.clone();
                with(&host, |state| {
                    let Some(pending) = state.pending.get(&id) else { return };
                    let draft = this.drafts.entry(id).or_default();
                    let question = draft.question(pending);
                    let Some(label) = question["options"][index]["label"].as_str() else { return };
                    let multi = question["multiSelect"].as_bool().unwrap_or(false);
                    let key = question["question"].as_str().unwrap_or("").to_owned();
                    let selected = draft.answers.entry(key).or_default();
                    if !multi { selected.clear(); }
                    if multi && selected.iter().any(|item| item == label) {
                        selected.retain(|item| item != label);
                    } else { selected.push(label.into()); }
                });
                this.update(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_custom(move |id, text| {
            if let Ok(id) = id.parse::<u64>() {
                let mut this = owner.borrow_mut();
                this.edit_custom(id, &text);
                if let Some(ui) = weak.upgrade() {
                    this.update(&ui);
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_submit_custom(move |id, text| {
            if let (Ok(id), Some(ui)) = (id.parse(), weak.upgrade()) {
                if text.trim().is_empty() {
                    return;
                }
                let mut this = owner.borrow_mut();
                // Enter reapplies the visible text, just like updateTyped in the source.
                this.edit_custom(id, &text);
                this.advance(id, &ui);
                this.update(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        data.on_submit(move |id| {
            if let (Ok(id), Some(ui)) = (id.parse(), weak.upgrade()) {
                let mut this = owner.borrow_mut();
                this.advance(id, &ui);
                this.update(&ui);
            }
        });
        let holds = this.borrow().holds.clone();
        let host = this.borrow().host.clone();
        data.on_hold(move |id, held| {
            if let Ok(id) = id.parse::<u64>() {
                set_hold(&host, &holds, Surface::Notch, id, held);
            }
        });
        let host = this.borrow().host.clone();
        let weak = ui.as_weak();
        let owner = this.clone();
        data.on_terminal(move |key| {
            let key = if key.is_empty() {
                with(&host, |state| {
                    state
                        .missed
                        .iter()
                        .find(|item| state.settings.wants(&item.provider))
                        .map(|item| item.session_key.clone())
                        .unwrap_or_default()
                })
            } else {
                key.into()
            };
            if let Err(error) = actions::session_action(&host, &key, "jump") {
                with(&host, |state| {
                    if let Some(session) = state.sessions.get_mut(&key) {
                        session.action_error = Some(error.clone());
                    }
                });
                if let Some(ui) = weak.upgrade() {
                    ui.global::<NotchData>().set_request_error(error.into());
                }
                host.emit_state();
            } else {
                // A toast that did its job leaves.
                let mut this = owner.borrow_mut();
                if this.alert.as_ref().is_some_and(|(alert, _)| alert.session_key.as_ref() == Some(&key)) {
                    this.alert = None;
                    this.alert_gap = Some(Instant::now());
                }
            }
        });
        let host = this.borrow().host.clone();
        data.on_dismiss(move |id| {
            let id = if id.is_empty() {
                None
            } else {
                let Ok(id) = id.parse::<u64>() else {
                    return;
                };
                Some(id)
            };
            with(&host, |state| {
                state.missed.retain(|item| match id {
                    Some(id) => item.id != id,
                    None => !state.settings.wants(&item.provider),
                })
            });
            host.emit_state();
        });
        let weak = ui.as_weak();
        let host = this.borrow().host.clone();
        data.on_session_menu(move |key| {
            if let Some(ui) = weak.upgrade() {
                let (queued, tokens) = with(&host, |state| {
                    let session = state.sessions.get(key.as_str());
                    (session.is_some_and(|session| session.compact_queued), session.and_then(|session| session.context_tokens).unwrap_or(0))
                });
                ui.set_compact_queued(queued);
                ui.set_menu_size(if tokens == 0 { String::new() } else { format!("{:.0}k tokens", (tokens as f64 / 1000.).ceil()) }.into());
                ui.set_menu_key(key);
                ui.set_menu_error("".into());
                ui.set_menu_index(0);
                ui.set_confirmation(0);
                crate::ui::focus_notch(&ui);
                ui.invoke_focus_menu();
            }
        });
        let weak = ui.as_weak();
        let host = this.borrow().host.clone();
        data.on_close_menu(move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_menu_key().is_empty() {
                    return;
                }
                ui.global::<NotchData>()
                    .set_restore_session(ui.get_menu_key());
                ui.set_menu_key("".into());
                ui.set_confirmation(0);
                host.emit_state();
            }
        });
        let weak = ui.as_weak();
        let host = this.borrow().host.clone();
        data.on_session_action(move |key, action| {
            if let Some(ui) = weak.upgrade() {
                ui.set_menu_busy(true);
                let host = host.clone();
                let weak = ui.as_weak();
                std::thread::spawn(move || {
                    let result = actions::session_action(&host, &key, &action);
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.set_menu_busy(false);
                        match result {
                            Ok(()) => ui.set_menu_key("".into()),
                            Err(error) => ui.set_menu_error(error.into()),
                        }
                    });
                });
            }
        });
        let host = this.borrow().host.clone();
        let weak = ui.as_weak();
        data.on_desk_action(move |action| {
            if action == "extension_download" {
                let _ = std::process::Command::new("explorer").arg("https://github.com/hitraj2003/nubi-notch/releases/latest/download/nubi-desktime-extension.zip").spawn();
            } else {
                host.desktime.lock().unwrap_or_else(|error| error.into_inner()).error = Some("DeskTime integration is unavailable in this native build.".into());
                if let Some(ui) = weak.upgrade() { ui.global::<NotchData>().set_desk_message("DeskTime integration is unavailable in this native build.".into()); }
                host.emit_state();
            }
        });
        let owner = this.clone();
        ui.on_drag_start(move || owner.borrow_mut().drag_requested = true);
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.on_pill_clicked(move || {
            let mut this = owner.borrow_mut();
            if !this.dragging {
                this.clicked = true;
                this.hovering = true;
                if let Some(ui) = weak.upgrade() {
                    crate::ui::focus_notch(&ui);
                    ui.invoke_focus_requests();
                }
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.on_close_notch(move || {
            if let Some(ui) = weak.upgrade() {
                let mut this = owner.borrow_mut();
                ui.global::<NotchData>().set_focused_request("".into());
                ui.global::<NotchData>().set_input_focused(false);
                // The pointer may still be over it; the next enter or click opens it again.
                this.pointer(false, &ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.on_tab_selected(move |_| {
            if let Some(ui) = weak.upgrade() {
                if nubi_core::isolation::development()
                    && std::env::var_os("NUBI_TRACE_FRAMES").is_some()
                {
                    eprintln!("[nubi dev] selected tab: {}", ui.get_tab());
                }
                owner.borrow_mut().release_holds();
                owner.borrow_mut().close_session(&ui);
                ui.global::<NotchData>().set_focused_request("".into());
                ui.global::<NotchData>().set_input_focused(false);
                ui.global::<NotchData>().set_detail_tip("".into());
                ui.set_menu_key("".into());
                owner.borrow_mut().update(&ui);
            }
        });
        let owner = this.clone();
        let weak = ui.as_weak();
        ui.on_refresh_usage(move || {
            if let Some(ui) = weak.upgrade() {
                owner.borrow_mut().refresh(&ui);
            }
        });
        this.borrow_mut().update(ui);
        this
    }

    fn answer(
        &mut self,
        id: u64,
        decision: &str,
        answers: Option<serde_json::Map<String, serde_json::Value>>,
        ui: &NotchWindow,
    ) {
        ui.global::<NotchData>().set_request_error("".into());
        let result = with(&self.host, |state| {
            state.answer(
                id,
                Reply {
                    decision: decision.into(),
                    message: (decision == "deny").then(|| "Denied from Nubi".into()),
                    answers: if decision == "skip" {
                        Some(Default::default())
                    } else {
                        answers
                    },
                },
            )
        });
        if let Err(error) = result {
            ui.global::<NotchData>().set_request_error(error.into());
        }
        self.host.emit_state();
    }
    fn edit_custom(&mut self, id: u64, text: &str) {
        let host = self.host.clone();
        with(&host, |state| {
            let Some(pending) = state.pending.get(&id) else {
                return;
            };
            let draft = self.drafts.entry(id).or_default();
            let question = draft.question(pending);
            let key = question["question"].as_str().unwrap_or("").to_owned();
            let multi = question["multiSelect"].as_bool().unwrap_or(false);
            let options = question["options"].as_array();
            let selected = draft.answers.entry(key).or_default();
            selected.retain(|label| {
                options.is_some_and(|items| {
                    items
                        .iter()
                        .any(|option| option["label"].as_str() == Some(label))
                })
            });
            let text_answer = text.trim();
            if !text_answer.is_empty() {
                if !multi {
                    selected.clear();
                }
                // The original uses a Set: a typed option label must not be duplicated.
                if !selected.iter().any(|label| label == text_answer) {
                    selected.push(text_answer.into());
                }
            }
            draft.custom = text.into();
        });
    }
    fn advance(&mut self, id: u64, ui: &NotchWindow) {
        let host = self.host.clone();
        let answers = with(&host, |state| {
            let pending = state.pending.get(&id)?;
            let draft = self.drafts.entry(id).or_default();
            if draft.selected(pending).is_empty() {
                return None;
            }
            let questions = pending.tool_input.as_ref()?.get("questions")?.as_array()?;
            if draft.step + 1 < questions.len() {
                draft.step += 1;
                draft.custom.clear();
                return None;
            }
            Some(
                draft
                    .answers
                    .iter()
                    .map(|(key, labels)| {
                        (key.clone(), serde_json::Value::String(labels.join(", ")))
                    })
                    .collect(),
            )
        });
        if let Some(answers) = answers {
            self.answer(id, "answer", Some(answers), ui);
        }
    }
    pub fn release_holds(&self) {
        release_holds(&self.host, &self.holds, Surface::Notch);
    }
    pub(crate) fn window_hold(&mut self, surface: Surface, id: u64, held: bool) {
        set_hold(&self.host, &self.holds, surface, id, held);
    }
    pub(crate) fn release_window_holds(&mut self, surface: Surface) {
        release_holds(&self.host, &self.holds, surface);
    }
    /// Since when an agent works on what it does now.
    pub(crate) fn working_since(&self, key: &str, now: u64) -> u64 {
        self.working.get(key).copied().unwrap_or(now)
    }
    pub(crate) fn panel_requests(&mut self) -> Vec<NotchRequest> {
        with(&self.host, |state| {
            for held in self.holds.iter() {
                held.borrow_mut().retain(|id| state.pending.contains_key(id));
            }
        });
        let host = self.host.clone();
        with(&host, |state| {
            let mut pending: Vec<_> = state
                .pending
                .values()
                .filter(|p| state.settings.wants(&p.provider))
                .collect();
            pending.sort_by_key(|p| (p.created_ms, p.id));
            pending
                .into_iter()
                .map(|p| request_row(p, self.drafts.entry(p.id).or_default(), false, now_ms()))
                .collect()
        })
    }
    pub fn pointer(&mut self, inside: bool, ui: &NotchWindow) {
        self.hovering = inside;
        if inside {
            // An agent that asks comes into view, unless the one on show asks too. The news from the time away go first.
            if !models::busy(ui) {
                let asking = with(&self.host, |state| {
                    let mut asking: Vec<_> = state.pending.values().filter(|pending| state.settings.wants(&pending.provider)).map(|pending| (pending.created_ms, pending.id, pending.session_key.clone())).collect();
                    asking.sort();
                    asking
                });
                if let Some((_, _, first)) = asking.first() {
                    let news = self.away.row_count() > 0 && self.opened.is_empty();
                    if !news && !asking.iter().any(|(_, _, key)| *key == self.opened) {
                        self.opened = first.clone();
                    }
                    ui.set_tab(1);
                    self.update(ui);
                }
            }
        } else {
            self.clicked = false;
            ui.global::<NotchData>().set_detail_tip("".into());
            self.popup = None;
            self.fold_since = Instant::now();
            if ui.global::<NotchData>().get_focused_request().is_empty() {
                self.release_holds();
            }
        }
    }
    pub fn alert(&mut self, alert: Alert) {
        if self.delayed.len() + self.alerts.len() >= 50 {
            return;
        }
        if matches!(alert.kind.as_str(), "permission" | "question") {
            self.delayed.push((alert, Instant::now()));
        } else {
            self.alerts.push_back(alert);
        }
    }
    fn newest(state: &Inner) -> u64 {
        state
            .usage
            .values()
            .filter(|usage| state.settings.wants(&usage.provider))
            .filter_map(|usage| usage.fetched_ms)
            .max()
            .unwrap_or(0)
    }
    fn refresh(&mut self, ui: &NotchWindow) {
        if ui.get_tab() == 3 {
            self.host
                .desktime
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .error = Some("DeskTime integration is unavailable in this native build.".into());
            self.update(ui);
            return;
        }
        if self.refresh.is_none() {
            self.refresh = Some((
                Instant::now(),
                with(&self.host, |state| Self::newest(state)),
            ));
            self.refresh_error.clear();
            nubi_core::poller::force(&self.host);
        }
    }
}

/// Where a request is shown.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Surface {
    Notch,
    Panel,
    Watch,
}
/// The requests each surface holds, in the order of `Surface`.
type Holds = [RefCell<BTreeSet<u64>>; 3];
// Holds belong to each surface. Only a change to the combined hold dirties state.
fn set_hold(host: &NativeHost, holds: &Holds, surface: Surface, id: u64, held: bool) {
    let changed = with(host, |state| {
        for held in holds {
            held.borrow_mut().retain(|id| state.pending.contains_key(id));
        }
        let Some(pending) = state.pending.get_mut(&id) else {
            return false;
        };
        if held {
            holds[surface as usize].borrow_mut().insert(id);
        } else {
            holds[surface as usize].borrow_mut().remove(&id);
        }
        let combined = holds.iter().any(|held| held.borrow().contains(&id));
        let changed = pending.held != combined;
        pending.held = combined;
        changed
    });
    if changed {
        host.emit_state();
    }
}
fn release_holds(host: &NativeHost, holds: &Holds, surface: Surface) {
    let held = holds[surface as usize].borrow().clone();
    for id in held {
        set_hold(host, holds, surface, id, false);
    }
    holds[surface as usize].borrow_mut().clear();
}
