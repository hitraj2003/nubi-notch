//! The Agents window: the story of every terminal, what it is doing now, and what it did when it is done.
//! Answers go through the notch's own handlers, so a request has one answer wherever it is given.
use crate::{
    AgentsWindow, NotchData, NotchRequest, NotchWindow, StoryRow, Theme, WatchData, WatchRow,
    host::{NativeHost, UiEvent},
    notch::{Notch, Surface, models, session},
};
use nubi_core::{host::with, state::now_ms};
use slint::{ComponentHandle, Model, VecModel};
use std::{cell::RefCell, cmp::Reverse, collections::{HashMap, HashSet}, rc::Rc, time::{Duration, Instant}};

pub struct Watch {
    host: NativeHost,
    notch: Rc<RefCell<Notch>>,
    rows: Rc<VecModel<WatchRow>>,
    requests: Rc<VecModel<NotchRequest>>,
    /// The lists inside a row. They stay the same objects, so a tick does not rebuild a row.
    inside: HashMap<String, (Rc<VecModel<StoryRow>>, Rc<VecModel<NotchRequest>>)>,
    /// The error on show, and since when.
    error: Option<(slint::SharedString, Instant)>,
    /// The open rows. One stays open until it is closed.
    opened: HashSet<String>,
    /// What is written in the message boxes. Closing a row keeps its words.
    drafts: HashMap<String, String>,
    /// The agents that waited for the person at the last look.
    asking: Vec<slint::SharedString>,
}

impl Watch {
    pub fn connect(ui: &AgentsWindow, host: NativeHost, notch: Rc<RefCell<Notch>>, notch_ui: slint::Weak<NotchWindow>) -> Rc<RefCell<Self>> {
        let watch = Self { host: host.clone(), notch: notch.clone(), rows: Rc::default(), requests: Rc::default(), inside: HashMap::new(), opened: HashSet::new(), error: None, drafts: HashMap::new(), asking: Vec::new() };
        let data = ui.global::<WatchData>();
        data.set_rows(watch.rows.clone().into());
        data.set_requests(watch.requests.clone().into());
        let this = Rc::new(RefCell::new(watch));

        let weak = ui.as_weak();
        let saver = host.clone();
        data.on_keep_on_top(move |on| {
            let mut settings = with(&saver, |state| state.settings.clone());
            settings.agents_on_top = on;
            let Some(ui) = weak.upgrade() else { return };
            match saver.save_settings(settings) {
                Ok(()) => ui.global::<WatchData>().set_on_top(on),
                Err(error) => ui.global::<NotchData>().set_request_error(format!("Cannot save: {error}").into()),
            }
        });
        data.on_open_settings(move || {
            let _ = host.post(UiEvent::Activate(crate::singleton::Action::Settings));
        });

        let (owner, weak) = (this.clone(), ui.as_weak());
        data.on_write(move |key, open| {
            let Some(ui) = weak.upgrade() else { return };
            let mut owner = owner.borrow_mut();
            if open {
                // Only an agent that is free waits for words. Looking at the others must not take the keyboard.
                if owner.rows.iter().any(|row| row.key == key && row.free && row.can_send) {
                    ui.global::<WatchData>().set_fresh(key.clone());
                }
                owner.opened.insert(key.into());
            } else {
                owner.opened.remove(key.as_str());
            }
            owner.tick(&ui);
        });
        let owner = this.clone();
        data.on_edited(move |key, text| {
            let drafts = &mut owner.borrow_mut().drafts;
            if text.is_empty() {
                drafts.remove(key.as_str());
            } else {
                drafts.insert(key.into(), text.into());
            }
        });
        let owner = this.clone();
        data.on_draft(move |key| owner.try_borrow().ok().and_then(|owner| owner.drafts.get(key.as_str()).cloned()).unwrap_or_default().into());

        // The same handlers as the notch.
        let shared = ui.global::<NotchData>();
        macro_rules! forward {
            ($name:ident, $invoke:ident, ($($arg:ident),*)) => {{
                let (notch_ui, weak, owner) = (notch_ui.clone(), ui.as_weak(), this.clone());
                shared.$name(move |$($arg),*| {
                    let (Some(notch), Some(ui)) = (notch_ui.upgrade(), weak.upgrade()) else { return Default::default() };
                    let theirs = notch.global::<NotchData>();
                    // An error shows where the button was pressed.
                    let before = theirs.get_request_error();
                    theirs.set_request_error("".into());
                    let result = theirs.$invoke($($arg),*);
                    ui.global::<NotchData>().set_request_error(theirs.get_request_error());
                    theirs.set_request_error(before);
                    let mut owner = owner.borrow_mut();
                    // The same error again gets its full time.
                    owner.error = None;
                    owner.tick(&ui);
                    result
                });
            }};
        }
        forward!(on_answer, invoke_answer, (id, decision));
        forward!(on_choose, invoke_choose, (id, index));
        forward!(on_custom, invoke_custom, (id, text));
        forward!(on_submit_custom, invoke_submit_custom, (id, text));
        forward!(on_submit, invoke_submit, (id));
        forward!(on_terminal, invoke_terminal, (key));
        forward!(on_dismiss, invoke_dismiss, (id));
        forward!(on_tell, invoke_tell, (key, text));
        shared.on_hold(move |id, held| {
            if let Ok(id) = id.parse() {
                notch.borrow_mut().window_hold(Surface::Watch, id, held);
            }
        });
        this
    }

    /// While the window is on show: after every change, and once a second for the times.
    pub fn tick(&mut self, ui: &AgentsWindow) {
        let data = ui.global::<WatchData>();
        let now = now_ms();
        // An error is about the last click. It goes by itself.
        let shared = ui.global::<NotchData>();
        let error = shared.get_request_error();
        if self.error.as_ref().is_none_or(|(known, _)| *known != error) {
            self.error = Some((error, Instant::now()));
        } else if !error.is_empty() && self.error.as_ref().is_some_and(|(_, since)| since.elapsed() >= Duration::from_secs(6)) {
            shared.set_request_error("".into());
        }
        let requests = self.notch.borrow_mut().panel_requests();
        let settings = with(&self.host, |state| state.settings.clone());
        // It belongs to the notch, so it is made of the same.
        let provider = with(&self.host, |state| crate::surface::follows(state));
        crate::surface::apply(ui.global::<Theme>(), &settings, &provider);
        crate::backdrop::window(crate::ui::hwnd(ui.window()), ui.global::<Theme>().get_skinned() && ui.global::<Theme>().get_skin().blur);
        ui.global::<Theme>().set_panel_accent(settings.notch_accent.as_str().into());
        ui.global::<Theme>().set_reduced(settings.reduce_motion || crate::native::system_reduced_motion());
        data.set_on_top(settings.agents_on_top);

        with(&self.host, |state| {
            self.drafts.retain(|key, _| state.sessions.contains_key(key));
            self.opened.retain(|key| state.sessions.contains_key(key));
            self.inside.retain(|key, _| state.sessions.contains_key(key));
        });
        let mut known = HashSet::new();
        let mut rows: Vec<WatchRow> = with(&self.host, |state| {
            let mut sessions: Vec<_> = state.sessions.values().filter(|session| settings.wants(&session.provider)).collect();
            // Those that ask, blocked agents, the working ones, then those that finished, the last one first. A step does not move a row.
            sessions.sort_by_key(|session| {
                let working = session.state == "working";
                let asks = requests.iter().position(|request| request.session_key == session.key && !request.missed).unwrap_or(usize::MAX);
                (asks, session.state != "waiting", session.stuck.is_empty(), !working, session.state != "done", Reverse(if working { session.turn.started_ms } else { session.last_event_ms }))
            });
            let notch = self.notch.borrow();
            sessions
                .into_iter()
                .map(|session| {
                    known.insert(session.key.clone());
                    let mut detail = session::detail(state, session, notch.working_since(&session.key, now), now, false);
                    let row = models::session_row(session, now, now);
                    let own: Vec<_> = requests.iter().filter(|request| request.session_key == session.key).cloned().collect();
                    let asking = own.iter().find(|request| !request.missed);
                    if let Some(request) = asking {
                        detail.state = "Needs you".into();
                        detail.attention = true;
                        // The time left to answer here; then it moves to the terminal.
                        detail.ago = if request.held { "Paused".into() } else if request.countdown.is_empty() { "".into() } else { slint::format!("{} left", request.countdown) };
                    }
                    let open = self.opened.contains(&session.key);
                    let (steps, asks) = self.inside.entry(session.key.clone()).or_default();
                    models::sync(steps, session::story(session, now, if open { 9 } else if own.is_empty() { 2 } else { 1 }));
                    let asked_here = !own.is_empty();
                    models::sync_requests(asks, own);
                    WatchRow {
                        key: row.key,
                        provider: row.provider,
                        name: row.name,
                        state: detail.state,
                        ago: detail.ago,
                        folder: detail.folder,
                        can_send: detail.can_send,
                        free: detail.free,
                        open,
                        working: row.working,
                        attention: detail.attention,
                        asked: detail.asked,
                        steps: steps.clone().into(),
                        requests: asks.clone().into(),
                        now: detail.now,
                        lasts: detail.lasts,
                        trouble: detail.trouble,
                        report: if asked_here { Default::default() } else { detail.message },
                        facts: detail.facts,
                        more: row.context,
                    }
                })
                .collect()
        });
        // A request of an agent Nubi does not know. It must never be out of sight.
        let held = requests.iter().any(|request| request.held);
        let strangers: Vec<_> = requests.into_iter().filter(|request| !known.contains(request.session_key.as_str())).collect();
        let strange = strangers.iter().filter(|request| !request.missed).count();
        data.set_summary(summary(&rows, strange).into());
        // Everyone who waits: a new one also blinks in the taskbar.
        let mut asking: Vec<_> = strangers.iter().filter(|request| !request.missed).map(|request| request.session_key.clone()).collect();
        asking.extend(rows.iter().filter(|row| row.state == "Needs you").map(|row| row.key.clone()));
        if asking.iter().any(|key| !self.asking.contains(key)) {
            flash(ui.window());
        }
        data.set_asking(!asking.is_empty());
        self.asking = asking;
        // Neither what someone reads or writes in, nor a request with the keyboard in it, may move.
        let typing = data.get_typing();
        let writes = !self.drafts.is_empty() || rows.iter().any(|row| row.can_send && row.key == typing);
        if data.get_listing() || !self.opened.is_empty() || writes || held {
            // Nothing moves under the pointer; new ones go to the end.
            let before: Vec<_> = self.rows.iter().map(|row| row.key).collect();
            rows.sort_by_key(|row| before.iter().position(|key| *key == row.key).unwrap_or(usize::MAX));
        }
        // An agent that is gone takes its own row along, not the last one.
        for index in (0..self.rows.row_count()).rev() {
            if self.rows.row_data(index).is_some_and(|old| !rows.iter().any(|row| row.key == old.key)) {
                self.rows.remove(index);
            }
        }
        models::sync(&self.rows, rows);
        models::sync_requests(&self.requests, strangers);
    }

    /// Words that were not sent yet: the window must not be thrown away.
    pub fn writing(&self) -> bool {
        !self.drafts.is_empty()
    }

    pub fn release(&self) {
        self.notch.borrow_mut().release_window_holds(Surface::Watch);
    }
}

/// Blinks the taskbar button until the window is looked at. Does nothing when it is in front.
fn flash(window: &slint::Window) {
    use slint::winit_030::{WinitWindowAccessor, winit::window::UserAttentionType};
    window.with_winit_window(|window| {
        if !window.has_focus() {
            window.request_user_attention(Some(UserAttentionType::Critical));
        }
    });
}

/// "1 needs you, 1 stuck, 2 working, 3 finished". The rest is on show below.
fn summary(rows: &[WatchRow], asking: usize) -> String {
    let count = |test: &dyn Fn(&&WatchRow) -> bool| rows.iter().filter(test).count();
    let needs = asking + count(&|row| row.state == "Needs you");
    let parts = [
        (needs, if needs == 1 { "needs you" } else { "need you" }),
        (count(&|row| row.state == "May be stuck"), "stuck"),
        (count(&|row| row.working && !row.attention), "working"),
        (count(&|row| row.state == "Stopped early"), "stopped early"),
        (count(&|row| row.state == "Finished"), "finished"),
    ];
    let said: Vec<_> = parts.iter().filter(|(count, _)| *count > 0).map(|(count, word)| format!("{count} {word}")).collect();
    if !said.is_empty() {
        said.join(", ")
    } else if rows.is_empty() {
        String::new()
    } else {
        "Nothing is working".into()
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
