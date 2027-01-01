use super::*;
use crate::{RequestOption, UsageWindow};
use nubi_core::state::Pending;
use slint::ModelRc;
pub fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    for (index, row) in rows.iter().enumerate() {
        if index >= model.row_count() {
            model.push(row.clone());
        } else if model.row_data(index).as_ref() != Some(row) {
            model.set_row_data(index, row.clone());
        }
    }
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
}
fn title(name: &str, folder: &str) -> String {
    if name.is_empty() { folder } else { name }.into()
}
pub fn clock(ms: u64) -> String {
    let seconds = ms.div_ceil(1000);
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}
// The moment a limit starts over, as people plan: "at 2:35 PM", "tomorrow 9:00 AM", "Sun 9:00 AM", "Jan 4".
fn reset(at: Option<i64>, now: u64) -> String {
    use chrono::{DateTime, Local};
    let Some(at) = at.filter(|at| *at != 0) else {
        return String::new();
    };
    let local = |ms: i64| DateTime::from_timestamp_millis(ms).map(|time| time.with_timezone(&Local));
    let (Some(at), Some(now)) = (local(at * 1000), local(now as i64)) else {
        return String::new();
    };
    if at <= now {
        return "now".into();
    }
    match (at.date_naive() - now.date_naive()).num_days() {
        0 => format!("at {}", crate::tools::time_of_day(at)),
        1 => format!("tomorrow {}", crate::tools::time_of_day(at)),
        2..=6 => format!("{} {}", at.format("%a"), crate::tools::time_of_day(at)),
        _ => at.format("%b %-d").to_string(),
    }
}
/// A forecast to ten minutes: closer than that it is not known.
pub(crate) fn rough(at: i64) -> i64 {
    (at + 300) / 600 * 600
}
/// "around 15:40", "tomorrow around 09:10".
fn around(at: i64, now: u64) -> String {
    let words = reset(Some(rough(at).max(now as i64 / 1000 + 60)), now);
    match words.split_once(' ') {
        Some(("at", time)) => format!("around {time}"),
        Some((day, time)) => format!("{day} around {time}"),
        None => words,
    }
}
// Whole minutes and up. Seconds would tick in the corner of the eye.
pub(crate) fn span(ms: u64) -> String {
    match ms / 60_000 {
        minutes @ 0..60 => format!("{minutes} min"),
        minutes @ 60..1440 => format!("{} h", minutes / 60),
        minutes if minutes < 2880 => "1 day".into(),
        minutes => format!("{} days", minutes / 1440),
    }
}
pub(crate) fn ago(ms: u64) -> String {
    if ms < 60_000 { "just now".into() } else { format!("{} ago", span(ms)) }
}
/// A session's state and for how long, in words. The flag: it cannot go on without the person.
/// A finished turn is not such a case, though the core marks both for attention.
pub(super) fn mood(session: &nubi_core::state::Session, working_ms: u64, now: u64) -> (&'static str, String, bool) {
    let quiet = now.saturating_sub(session.last_event_ms);
    let ago = || ago(quiet);
    let lasting = |ms: u64| if ms < 60_000 { String::new() } else { format!("for {}", span(ms)) };
    match session.state.as_str() {
        "working" if !session.stuck.is_empty() => ("May be stuck", String::new(), true),
        "idle" if session.done.as_ref().is_some_and(|done| done.failed) => ("Stopped early", ago(), true),
        "working" => ("Working", lasting(now.saturating_sub(working_ms)), false),
        "waiting" => ("Needs you", lasting(quiet), true),
        "done" => ("Finished", ago(), false),
        "stale" => ("Last used", ago(), false),
        _ if session.attention && !session.activity.is_empty() => ("Finished", ago(), false),
        _ if session.activity == "Stopped by you" => ("Stopped", ago(), false),
        _ => ("Ready", String::new(), false),
    }
}
/// A session in a list: the notch and the Agents window.
pub(crate) fn session_row(session: &nubi_core::state::Session, working_ms: u64, now: u64) -> NotchSession {
    let (mood, ago, needs) = mood(session, working_ms, now);
    NotchSession {
        key: session.key.as_str().into(),
        name: title(&session.name, &session.folder).into(),
        provider: session.provider.as_str().into(),
        state: mood.into(),
        context: if session.compact_queued {
            "compacts next".into()
        } else {
            match session.subagents {
                0 if session.queue.len() == 1 => "1 task next".into(),
                0 if !session.queue.is_empty() => format!("{} tasks next", session.queue.len()),
                0 => String::new(),
                1 => "1 helper".into(),
                count => format!("{count} helpers"),
            }
        }
        .into(),
        ago: ago.into(),
        working: session.state == "working",
        attention: needs,
        queued: session.compact_queued,
        error: session.action_error.as_deref().unwrap_or("").into(),
        activity: if session.stuck.is_empty() { &session.activity } else { &session.stuck }.as_str().into(),
    }
}
/// What a request wants, as the end of the sentence "billing-api ...". None: a tool Nubi has no words for.
fn wants(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "Bash" | "PowerShell" | "shell" | "local_shell" | "exec_command" => "wants to run a command",
        "Write" => "wants to write a file",
        "Edit" | "MultiEdit" | "NotebookEdit" => "wants to edit a file",
        "apply_patch" => "wants to edit files",
        "Read" => "wants to read a file",
        "WebFetch" => "wants to open a web page",
        _ => return None,
    })
}
fn wants_words(tool: Option<&str>) -> String {
    let plain = |name: &str| name.replace(['_', '-'], " ");
    match tool.filter(|tool| !tool.is_empty()) {
        None => "wants to use a tool".into(),
        Some("Grep" | "Glob") => "wants to search your files".into(),
        Some("WebSearch") => "wants to search the web".into(),
        Some("Task" | "Agent") => "wants to start a helper".into(),
        Some("ExitPlanMode") => "wants to start on its plan".into(),
        Some(tool) => wants(tool).map(Into::into).unwrap_or_else(|| {
            match tool.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
                Some((server, action)) => format!("wants to use {}: {}", plain(server), plain(action)),
                None => format!("wants to use {}", plain(tool)),
            }
        }),
    }
}
// What the person judges, word for word. A command, a path or an address says it all for the tools
// `wants` knows. For any other tool every value is shown: one of them alone could hide the risky part.
fn summary(tool: Option<&str>, input: Option<&serde_json::Value>) -> String {
    use serde_json::Value;
    let Some(object) = input.and_then(Value::as_object) else {
        return String::new();
    };
    let text = |value: &Value| match value {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_owned(),
        Value::Array(parts) if parts.iter().all(Value::is_string) => {
            parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
        }
        value => value.to_string(),
    };
    if tool.is_none_or(|tool| wants(tool).is_some()) {
        let exact = ["command", "cmd", "file_path", "notebook_path", "path", "url"]
            .into_iter()
            .filter_map(|key| object.get(key).map(text))
            .find(|text| !text.is_empty());
        if let Some(exact) = exact {
            return exact;
        }
    }
    let mut values: Vec<_> = object
        .iter()
        .map(|(key, value)| (key.replace('_', " "), text(value)))
        .filter(|(_, value)| !value.is_empty())
        .collect();
    if values.len() == 1 {
        return values.remove(0).1;
    }
    values.into_iter().map(|(key, value)| format!("{key}: {value}")).collect::<Vec<_>>().join("\n")
}
/// Why there is no usage to show, and what to do about it.
fn usage_problem(provider: &str, usage: &nubi_core::state::Usage) -> String {
    let (name, app) = if provider == "codex" { ("Codex", "Codex") } else { ("Claude", "Claude Code") };
    let message = usage.message.as_deref().unwrap_or("");
    if usage.status == "needs_auth" {
        return format!("Your {name} sign-in has expired. Open {app} once to renew it.");
    }
    if message.starts_with("no auth.json") {
        return format!("{name} is not signed in on this PC.");
    }
    if usage.status == "loading" {
        return "Reading usage…".into();
    }
    let mut letters = message.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
        .unwrap_or_else(|| "No usage to show right now".into())
}
#[derive(Default)]
pub struct Draft {
    pub step: usize,
    pub answers: BTreeMap<String, Vec<String>>,
    pub custom: String,
    pub total_ms: u64,
    pub held_left_ms: Option<u64>,
}
impl Draft {
    pub fn selected(&self, pending: &Pending) -> Vec<String> {
        let question = self.question(pending);
        self.answers
            .get(question["question"].as_str().unwrap_or(""))
            .cloned()
            .unwrap_or_default()
    }
    pub fn question<'a>(&self, pending: &'a Pending) -> &'a serde_json::Value {
        pending
            .tool_input
            .as_ref()
            .map(|input| &input["questions"][self.step])
            .unwrap_or(&serde_json::Value::Null)
    }
}
impl Notch {
    pub fn update(&mut self, ui: &NotchWindow) {
        let now = now_ms();
        self.sync_notice(ui);
        let data = ui.global::<NotchData>();
        let host = self.host.clone();
        let folder = with(&host, |state| {
            self.update_away(ui, state, now);
            let settings = &state.settings;
            ui.set_edge(match settings.edge.as_str() {
                "top" => 0,
                "bottom" => 1,
                "left" => 2,
                _ => 3,
            });
            ui.global::<Theme>()
                .set_reduced(settings.reduce_motion || crate::native::system_reduced_motion());
            let mut sessions: Vec<_> = state
                .sessions
                .values()
                .filter(|session| settings.wants(&session.provider))
                .collect();
            data.set_session_count(sessions.len() as i32);
            self.working.retain(|key, _| sessions.iter().any(|session| &session.key == key && session.state == "working"));
            for session in sessions.iter().filter(|session| session.state == "working") {
                self.working.entry(session.key.clone()).or_insert(session.last_event_ms);
            }
            let tools = ui.global::<crate::ToolsData>();
            tools.set_awake_agents(settings.awake_with_agents);
            tools.set_agents_working(sessions.iter().any(|session| session.state == "working"));
            // A blocked agent comes first: it cannot go on without the user.
            sessions.sort_by_key(|session| (session.state != "waiting", session.stuck.is_empty(), std::cmp::Reverse(session.last_event_ms)));
            let urgent = sessions.first().map(|session| session.key.clone()).unwrap_or_default();
            // While the notch is open the names keep their places, and the agent on show stays.
            let keep = self.hovering || self.popup.is_some() || ui.get_opened() || busy(ui);
            if keep {
                sessions.sort_by_key(|session| self.order.iter().position(|key| *key == session.key).unwrap_or(usize::MAX));
            } else {
                self.opened.clear();
            }
            self.order = sessions.iter().map(|session| session.key.clone()).collect();
            sync(&self.sessions, sessions.iter().map(|session| session_row(session, self.working.get(&session.key).copied().unwrap_or(now), now)).collect());
            sync(
                &self.providers,
                state.usage_keys()
                    .iter()
                    .map(|key| provider_row(state, key, now))
                    .collect(),
            );
            data.set_dnd(crate::host::dnd_active(state));
            // Removing a filtered card must release its hold, like requestClock.release().
            for pending in state
                .pending
                .values_mut()
                .filter(|pending| !settings.wants(&pending.provider))
            {
                pending.held = false;
            }
            let mut pending: Vec<_> = state
                .pending
                .values()
                .filter(|pending| settings.wants(&pending.provider))
                .collect();
            pending.sort_by_key(|pending| (pending.created_ms, pending.id));
            let missed: Vec<_> = state
                .missed
                .iter()
                .filter(|missed| settings.wants(&missed.provider))
                .collect();
            let ids: BTreeSet<_> = pending
                .iter()
                .map(|item| item.id)
                .chain(missed.iter().map(|item| item.id))
                .collect();
            let fresh = ids.iter().any(|id| !self.seen.contains(id)) && !crate::host::dnd_active(state);
            // Someone typing a note or dragging a file keeps their place. The request opens right after.
            if !(fresh && busy(ui)) {
                if fresh {
                    ui.invoke_land(ui.get_opened());
                    let asking: Vec<_> = pending.iter().map(|item| (item.id, &item.session_key)).chain(missed.iter().map(|item| (item.id, &item.session_key))).collect();
                    // A request that is being read keeps its place; the new one shows in the line of names.
                    if !(keep && asking.iter().any(|(_, key)| **key == self.opened)) {
                        if let Some((_, key)) = asking.iter().find(|(id, _)| !self.seen.contains(id)) {
                            self.opened = (*key).clone();
                        }
                    }
                    data.set_input_focused(false);
                    ui.set_tab(1);
                    self.popup = Some(Instant::now());
                }
                self.seen = ids;
            }
            if !sessions.iter().any(|session| session.key == self.opened) {
                // The agent on show has ended. Another one takes its place, so a click on its way must not land.
                // A request of an agent Nubi does not know keeps its place: landing takes the keyboard away.
                let next = if self.away.row_count() > 0 { String::new() } else { urgent };
                if !self.opened.is_empty() && self.opened != next && ui.get_opened() {
                    ui.invoke_land(true);
                }
                self.opened = next;
            }
            let shown = state.sessions.get(&self.opened).filter(|_| ui.get_opened() && ui.get_tab() == 1).map_or_else(|| crate::surface::follows(state), |session| session.provider.clone());
            crate::surface::apply(ui.global::<Theme>(), settings, &shown);
            self.update_session(ui, state, now);
            // Only what the agent on show asks. A request must never hide because its agent is not known.
            let here = |key: &str| key == self.opened || self.opened.is_empty() || !sessions.iter().any(|session| session.key == key);
            self.drafts.retain(|id, _| state.pending.contains_key(id));
            if data
                .get_focused_request()
                .parse::<u64>()
                .ok()
                .is_some_and(|id| {
                    !state
                        .pending
                        .get(&id)
                        .is_some_and(|pending| settings.wants(&pending.provider))
                })
            {
                data.set_focused_request("".into());
                data.set_input_focused(false);
            }
            if pending.is_empty() && missed.is_empty() && state.away.is_none() {
                self.popup = None;
            }
            data.set_pending_count(pending.len() as i32);
            data.set_missed_count(missed.len() as i32);
            data.set_compact_text(
                pending
                    .first()
                    .map(|pending| {
                        if pending.kind == "question" {
                            "Question"
                        } else {
                            "Needs your OK"
                        }
                    })
                    .unwrap_or("")
                    .into(),
            );
            let mut y = 0.;
            let mut rows = Vec::new();
            for pending in pending.into_iter().filter(|pending| here(&pending.session_key)) {
                let draft = self.drafts.entry(pending.id).or_default();
                if draft.total_ms == 0 {
                    draft.total_ms = pending.expires_ms.saturating_sub(pending.created_ms).max(1);
                }
                if pending.held {
                    draft
                        .held_left_ms
                        .get_or_insert_with(|| pending.expires_ms.saturating_sub(now));
                } else {
                    draft.held_left_ms = None;
                }
                let mut row = request_row(pending, draft, settings.questions_mode != "full", now);
                row.side = ui.get_edge() >= 2;
                if row.side && row.slim {
                    row.height = 76.;
                }
                row.y = y;
                y += row.height + 8.;
                rows.push(row);
            }
            for missed in missed.into_iter().filter(|missed| here(&missed.session_key)) {
                rows.push(NotchRequest {
                    id: missed.id.to_string().into(),
                    provider: missed.provider.as_str().into(),
                    session_key: missed.session_key.as_str().into(),
                    name: title(&missed.name, &missed.folder).into(),
                    title: if missed.kind == "question" {
                        "Question waiting in terminal"
                    } else {
                        "Permission waiting in terminal"
                    }
                    .into(),
                    missed: true,
                    side: ui.get_edge() >= 2,
                    y,
                    height: if ui.get_edge() >= 2 { 76. } else { 44. },
                    ..Default::default()
                });
                y += if ui.get_edge() >= 2 { 84. } else { 52. };
            }
            data.set_requests_height((y - 8.).max(42.));
            if !rows.iter().any(|row| {
                row.summary == data.get_detail_tip() || row.title == data.get_detail_tip()
            }) {
                data.set_detail_tip("".into());
            }
            sync_requests(&self.requests, rows);
            if let Some((start, stamp)) = self.refresh {
                if Self::newest(state) > stamp || start.elapsed() >= Duration::from_secs(15) {
                    if Self::newest(state) <= stamp {
                        self.refresh_error = "Could not update usage".into();
                    } else {
                        self.refresh_error.clear();
                    }
                    self.refresh = None;
                }
            }
            data.set_refreshing(self.refresh.is_some());
            if !ui.get_menu_key().is_empty()
                && !state.sessions.contains_key(ui.get_menu_key().as_str())
            {
                ui.set_menu_key("".into());
            }
            state.sessions.get(&self.opened).filter(|session| session.key != self.repo.0).map(|session| (session.key.clone(), session.cwd.clone()))
        });
        // Looks at the disk, so not while the state is locked.
        if let Some((key, cwd)) = folder {
            self.repo = (key, cwd.as_deref().is_some_and(super::session::in_repo));
            let mut detail = data.get_detail();
            detail.can_diff = self.repo.1 && !detail.facts.is_empty();
            data.set_detail(detail);
        }
        data.set_refresh_error(
            if ui.get_tab() == 2 {
                self.refresh_error.as_str()
            } else {
                ""
            }
            .into(),
        );
    }
    pub fn view(&mut self, ui: &NotchWindow) -> (i32, [f64; 4]) {
        let now = Instant::now();
        let host = self.host.clone();
        self.delayed.retain(|(alert, since)| {
            if since.elapsed() < Duration::from_millis(400) {
                return true;
            }
            if !with(&host, |state| {
                state
                    .pending
                    .values()
                    .any(|pending| alert.session_key.as_ref() == Some(&pending.session_key))
            }) {
                self.alerts.push_back(alert.clone());
            }
            false
        });
        // Pointing at a toast keeps it: it must not leave from under a click.
        let pointed = self.hovering && !ui.get_opened();
        if !pointed
            && self
                .alert
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() >= Duration::from_millis(4200))
        {
            self.alert = None;
            self.alert_gap = Some(now);
        }
        let settings = with(&self.host, |state| state.settings.clone());
        // Before the next alert: its width limit depends on this.
        ui.set_inline_notifications(settings.notifications_inside_notch);
        if self.alert.is_none()
            && self
                .alert_gap
                .is_none_or(|since| since.elapsed() >= Duration::from_millis(750))
        {
            if let Some(alert) = self.alerts.pop_front() {
                let (title, body) = with(&host, |state| crate::alert_text::words(state, &alert));
                ui.global::<NotchData>().set_alert_title(title.into());
                ui.global::<NotchData>()
                    .set_alert_body(crate::alert_text::notch_body(&body).into());
                ui.global::<NotchData>()
                    .set_alert_kind(alert.kind.as_str().into());
                ui.global::<NotchData>()
                    .set_alert_session(alert.session_key.as_deref().unwrap_or("").into());
                fit_notice(ui);
                self.alert = Some((alert, now));
            }
        }
        ui.set_alert_active(self.alert.is_some());
        let data = ui.global::<NotchData>();
        let waiting = data.get_pending_count() + data.get_missed_count() > 0;
        if self.popup.is_some_and(|since| {
            settings.request_popup_secs > 0
                && since.elapsed() >= Duration::from_secs(settings.request_popup_secs.into())
        }) && !self.hovering
        {
            self.popup = None;
        }
        // An update hangs under the closed notch until it is answered; it never opens the notch.
        let offer = !data.get_update().id.is_empty();
        // A question hangs there too, after the offer.
        let asked = !offer && !data.get_notice().id.is_empty();
        let mode = if self.dragging {
            1
        } else if (self.hovering
            && (self.clicked
                // A toast stays a toast under the pointer, so its click goes to the session.
                || (!settings.notch_on_hover && ((self.alert.is_none() && !offer && !asked) || ui.get_opened()))))
            || self.popup.is_some()
            || busy(ui)
            || (!data.get_focused_request().is_empty() && ui.get_opened())
        {
            3
        } else if offer || asked || self.alert.is_some() && (settings.notifications_inside_notch || ui.get_edge() == 0) {
            2
        } else if settings.notch_on_hover
            && !waiting
            && !ui.global::<crate::ToolsData>().get_clock_active()
            && !self.hovering
            && self.fold_since.elapsed() >= Duration::from_millis(450)
        {
            0
        } else {
            1
        };
        let side = ui.get_edge() >= 2;
        if !ui.get_menu_key().is_empty() && ui.get_confirmation() != 0 {
            let fit = narrowest(ui.get_confirmation_limit(), ui.get_confirmation_wrap_height(), |width| {
                ui.set_confirmation_probe(width);
                ui.get_confirmation_probe_height()
            });
            ui.set_confirmation_fit(fit);
        }
        let pane = match ui.get_tab() {
            1 => f64::from(ui.get_sessions_content_height()),
            2 => f64::from(ui.get_usage_content_height()),
            4 => f64::from(ui.get_controls_content_height()),
            5 => f64::from(ui.get_music_content_height()),
            _ => f64::from(ui.get_tools_content_height()),
        };
        let max = if ui.get_tab() != 2 {
            if side { 780. } else { 600. }
        } else if side {
            620.
        } else {
            520.
        };
        let available =
            f64::from(ui.window().size().height) / f64::from(ui.window().scale_factor());
        let open_limit = (available - 48.)
            .max(100.)
            .min(if side { 812. } else { 676. });
        let open_height = (68. + pane.min(max)).min(open_limit);
        let open_height = if ui.get_menu_key().is_empty() {
            open_height
        } else {
            open_height
                // At the bottom edge it stands between the name of the agent and the tabs.
                .max(f64::from(ui.get_session_menu_height()) + if ui.get_edge() == 1 { 52. + 48. } else { 44. + 16. })
                .min(open_limit)
        };
        // Controls edit mode follows the grid too: adding or removing tiles grows or shrinks the notch.

        ui.set_open_height(open_height as f32);
        // Match DOM offsetWidth: measure the laid-out content, then round logical pixels.
        let compact_width = f64::from(ui.get_compact_width());
        let target = match mode {
            0 => [56., 6., 3., 4.],
            1 => {
                if side {
                    [
                        f64::from(ui.get_compact_side_height()),
                        34.,
                        12.,
                        6.,
                    ]
                } else {
                    [compact_width, 30., 12., 6.]
                }
            }
            2 if offer && self.alert.is_none() => {
                let fit = narrowest(ui.get_update_room(), ui.get_update_wrap_height(), |width| {
                    ui.set_update_probe(width);
                    ui.get_update_probe_height()
                });
                ui.set_update_fit(fit);
                let (width, height) = (f64::from(ui.get_update_width()), f64::from(ui.get_update_height()));
                let (along, depth) = if side { (height, width) } else { (width, height) };
                [along, depth, 18., 12.]
            }
            2 if asked && self.alert.is_none() => {
                let (width, height) = (f64::from(ui.get_question_width()), f64::from(ui.get_question_height()));
                let (along, depth) = if side { (height, width) } else { (width, height) };
                [along, depth, 18., 12.]
            }
            2 if settings.notifications_inside_notch => {
                let width = f64::from(ui.get_notice_width());
                let height = f64::from(ui.get_notice_height());
                let (along, depth) = if side { (height, width) } else { (width, height) };
                [along, depth, 18., 12.]
            }
            2 => [
                f64::from(ui.get_alert_width()),
                f64::from(ui.get_alert_height()),
                18.,
                12.,
            ],
            _ => {
                if side {
                    [open_height, f64::from(ui.get_open_width()), 32., 20.]
                } else {
                    [
                        f64::from(ui.get_open_width()),
                        open_height,
                        32.,
                        20.,
                    ]
                }
            }
        };
        (mode, target)
    }
}
/// In the middle of something that needs the notch open, on the tab it is on.
pub(super) fn busy(ui: &NotchWindow) -> bool {
    let tools = ui.global::<crate::ToolsData>();
    !ui.get_menu_key().is_empty()
        || (ui.get_tab() == 1 && ui.global::<NotchData>().get_input_focused())
        || (ui.get_tab() == 4 && ui.global::<crate::ControlsData>().get_editing())
        || (ui.get_tab() == 6 && (tools.get_editing() || tools.get_picking() || tools.get_shelf_dragging()))
}
// Narrowest toast body (1px steps) that keeps its line count, so no space remains after the longest line.
fn fit_notice(ui: &NotchWindow) {
    let room = ui.get_toast_room().floor().max(1.) as u32;
    let target = ui.get_toast_wrap_height();
    // A longer body is cut after two lines and fills them.
    if target > ui.get_toast_line_height() * 2. + 1. {
        ui.set_toast_fit(room as f32);
        return;
    }
    let fit = narrowest(room as f32, target, |width| {
        ui.set_toast_probe(width);
        ui.get_toast_probe_height()
    });
    ui.set_toast_fit(fit);
}
/// The narrowest width (1px steps) at which wrapped text is still no higher than `target`.
fn narrowest(room: f32, target: f32, height: impl Fn(f32) -> f32) -> f32 {
    let (mut lo, mut hi) = (1u32, room.floor().max(1.) as u32);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if height(mid as f32) <= target {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo as f32
}
/// `key`: a provider, or one of its accounts.
pub(crate) fn provider_row(state: &Inner, key: &str, now: u64) -> NotchProvider {
    let (provider, account) = nubi_core::accounts::parts(key);
    let mine = |session: &nubi_core::state::Session| session.provider == provider && session.account == account;
    let usage = state.usage.get(key);
    let session = usage.and_then(|usage| {
        usage
            .windows
            .iter()
            .find(|window| window.label == "5h")
            .or(usage.windows.first())
    });
    let week = usage.and_then(|usage| usage.windows.iter().find(|window| window.label == "7d"));
    let activity = if state
        .pending
        .values()
        .any(|pending| state.sessions.get(&pending.session_key).map_or(pending.provider == provider && account.is_empty(), &mine))
        || state
            .sessions
            .values()
            .any(|session| mine(session) && session.state == "waiting")
    {
        "attention"
    } else if state
        .sessions
        .values()
        .any(|session| mine(session) && session.state == "working")
    {
        "working"
    } else {
        ""
    };
    let status = usage
        .map(|usage| usage.status.as_str())
        .unwrap_or("loading");
    let stale = usage.is_none_or(|usage| {
        usage.windows.is_empty()
            || usage
                .fetched_ms
                .is_none_or(|stamp| now.saturating_sub(stamp) > 15 * 60000)
    });
    let note = if stale && session.is_some() {
        usage
            .and_then(|usage| usage.fetched_ms)
            .map(|stamp| {
                let minutes = now.saturating_sub(stamp) / 60000;
                if minutes < 1 {
                    "Updated just now".into()
                } else {
                    format!("Updated {minutes} min ago")
                }
            })
            .unwrap_or_else(|| "Not updated yet".into())
    } else {
        String::new()
    };
    let windows = usage
        .map(|usage| {
            // The five-hour limit leads: it is the one people plan around. A limit that is used up
            // goes first, because it alone stops the work.
            let mut windows: Vec<_> = usage.windows.iter().collect();
            windows.sort_by_key(|window| window.used_percent < 100.);
            windows
                .into_iter()
                .take(2)
                .map(|window| UsageWindow {
                    percent: window.used_percent.clamp(0., 100.) as f32,
                    label: match window.label.as_str() {
                        "5h" => "This session",
                        "7d" => "This week",
                        "7d Opus" => "This week, Opus",
                        "7d Sonnet" => "This week, Sonnet",
                        label => label,
                    }
                    .into(),
                    reset: reset(window.resets_at, now).into(),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let (forecast, low) = forecast(state, key, now);
    NotchProvider {
        provider: provider.into(),
        name: nubi_core::accounts::title(key).into(),
        text: session
            .map(|window| format!("{:.0}%", window.used_percent.round()))
            .unwrap_or_else(|| if status == "loading" { "…" } else { "—" }.into())
            .into(),
        session: session
            .map(|window| window.used_percent as f32)
            .unwrap_or(0.),
        week: week.map(|window| window.used_percent as f32).unwrap_or(0.),
        has_week: week.is_some()
            && week
                .zip(session)
                .is_some_and(|(week, session)| !std::ptr::eq(week, session)),
        stale: status != "ok" && session.is_some(),
        activity: activity.into(),
        status: note.into(),
        message: usage
            .map(|usage| {
                // Old numbers may still show; an expired sign-in must be said beside them.
                if usage.windows.is_empty() || usage.status == "needs_auth" {
                    usage_problem(provider, usage)
                } else {
                    String::new()
                }
            })
            .unwrap_or_else(|| "Reading usage…".into())
            .into(),
        windows: model(windows),
        story: usage_story(state, key, now),
        forecast: forecast.into(),
        forecast_low: low,
    }
}
/// Will the limits last? The one that runs out first is named. The flag: it will not last.
fn forecast(state: &Inner, provider: &str, now: u64) -> (String, bool) {
    use nubi_core::forecast::Forecast::{Lasts, RunsOut};
    let Some(usage) = state.usage.get(provider).filter(|usage| usage.status == "ok" && usage.windows.iter().all(|window| window.used_percent < 100.)) else {
        return (String::new(), false);
    };
    let all: Vec<_> = usage.windows.iter().map(|window| (window, state.pace.forecast(provider, window, now))).collect();
    let first = all.iter().filter_map(|(window, forecast)| if let RunsOut(out) = forecast { Some((*out, *window)) } else { None }).min_by_key(|(out, _)| *out);
    if let Some((out, window)) = first {
        let at = around(out, now);
        let likely = window.used_percent >= nubi_core::forecast::LIKELY;
        return (
            match window.label.as_str() {
                // One line: the reset stands just above it.
                "5h" => format!("At this pace it {} {at}", if likely { "runs out" } else { "could run out" }),
                "7d" => format!("This week would run out {}", day(Some(out), now)),
                label => format!("{} would run out {at}", label.trim_start_matches("7d ")),
            },
            likely || window.label != "5h",
        );
    }
    if all.iter().any(|(window, forecast)| window.label == "5h" && *forecast == Lasts) {
        return ("Enough until the reset at this pace".into(), false);
    }
    (String::new(), false)
}
/// The day of a moment that people plan around: "today", "Saturday", "Jan 4".
fn day(at: Option<i64>, now: u64) -> String {
    use chrono::{DateTime, Local};
    let local = |ms: i64| DateTime::from_timestamp_millis(ms).map(|time| time.with_timezone(&Local));
    let (Some(at), Some(now)) = (at.and_then(|at| local(at * 1000)), local(now as i64)) else { return String::new() };
    match (at.date_naive() - now.date_naive()).num_days() {
        ..=0 => "today".into(),
        1 => "tomorrow".into(),
        2..=6 => at.format("%A").to_string(),
        _ => at.format("%b %-d").to_string(),
    }
}
/// Can the work go on? The answer in words, the five-hour window as lines, and the week.
fn usage_story(state: &Inner, provider: &str, now: u64) -> crate::UsageStory {
    use nubi_core::forecast::{Forecast::{Lasts, RunsOut, Unknown}, LIKELY};
    const WIDTH: f64 = 302.;
    const HEIGHT: f64 = 92.;
    const TOP: f64 = 14.; // The limit. Its word stands above it.
    const FIVE_HOURS: i64 = 5 * 3600;
    const WEEK: i64 = 7 * 86_400;
    let mut story = crate::UsageStory { out_x: -1., week_mark: -1., ..Default::default() };
    let Some(usage) = state.usage.get(provider).filter(|usage| !usage.windows.is_empty()) else { return story };
    let seconds = (now / 1000) as i64;
    // Old numbers say nothing about the time ahead.
    let forecast = |window: &nubi_core::state::Window| if usage.status == "ok" { state.pace.forecast(provider, window, now) } else { Unknown };
    let short = usage.windows.iter().find(|window| window.label == "5h");
    let lead = short.unwrap_or(&usage.windows[0]);
    // Either of the two stops all work. A limit of one model does not.
    let stops = usage.windows.iter().filter(|window| window.used_percent >= 100. && matches!(window.label.as_str(), "5h" | "7d") && window.resets_at.is_none_or(|at| at > seconds)).max_by_key(|window| window.resets_at);
    let week_out = usage.windows.iter().filter(|window| window.label == "7d" && !std::ptr::eq(*window, lead)).find_map(|window| if let RunsOut(out) = forecast(window) { Some((window, out)) } else { None });
    // The week ends all work too. Within a day it is the answer, unless the session ends first.
    let week_leads = week_out.filter(|(_, out)| stops.is_none() && out - seconds < 86_400 && !matches!(forecast(lead), RunsOut(first) if first <= *out && lead.used_percent >= LIKELY));
    if let Some(window) = stops {
        story.say = "Used up".into();
        story.low = true;
        story.sub = if window.resets_at.is_some() { format!("Back {}", reset(window.resets_at, now)) } else { String::new() }.into();
    } else if let Some((window, out)) = week_leads {
        // The day only: over a week the pace is too rough for a time.
        story.say = format!("Week runs out {}", day(Some(out), now)).into();
        story.low = true;
        story.sub = format!("{} before it resets", span((window.resets_at.unwrap_or(out) - out).max(0) as u64 * 1000)).into();
    } else {
        match forecast(lead) {
            // Early in a window the pace often changes, so this is a remark and not the answer.
            RunsOut(out) if lead.used_percent < LIKELY => {
                story.say = format!("{:.0}% used", lead.used_percent).into();
                story.sub = format!("At this pace it could run out {}", around(out, now)).into();
            }
            RunsOut(out) => {
                story.say = format!("Runs out {}", around(out, now)).into();
                story.low = true;
                story.sub = format!("{} before it resets", span((lead.resets_at.unwrap_or(out) - out).max(0) as u64 * 1000)).into();
            }
            // Only the session lasts: a plain "enough" would deny what the week says below.
            Lasts if week_out.is_some() => {
                story.say = "Enough for this session".into();
                story.sub = format!("Resets {}", reset(lead.resets_at, now)).into();
            }
            Lasts => {
                story.say = "Enough until it resets".into();
                story.sub = reset(lead.resets_at, now).into();
            }
            Unknown => {
                story.say = format!("{:.0}% used", lead.used_percent).into();
                story.sub = if lead.resets_at.is_some() { format!("Resets {}", reset(lead.resets_at, now)) } else { String::new() }.into();
            }
        }
    }
    if let Some((window, end)) = short.and_then(|window| window.resets_at.map(|at| (window, at))).filter(|(_, end)| (1..=FIVE_HOURS + 600).contains(&(end - seconds))) {
        let begin = (end - FIVE_HOURS) as f64;
        let x = |at: f64| ((at - begin) / FIVE_HOURS as f64).clamp(0., 1.) * WIDTH;
        let y = |used: f64| HEIGHT - used.clamp(0., 100.) / 100. * (HEIGHT - TOP);
        let (now_x, now_y) = (x(now as f64 / 1000.), y(window.used_percent));
        let mut points: Vec<(f64, f64)> = Vec::new();
        for (at, used) in state.pace.readings(provider, window) {
            let at = x(at as f64 / 1000.);
            // Closer than this no eye can tell them apart.
            if at <= now_x - 1.5 && points.last().is_none_or(|(before, _)| at - before >= 1.5) {
                points.push((at, y(used)));
            }
        }
        points.push((now_x, now_y));
        // Nubi was not running yet, so the way up from zero is not known. It is drawn thin.
        let first = points[0];
        if first.0 > WIDTH / 20. {
            story.before = format!("M0 {HEIGHT}L{:.1} {:.1}", first.0, first.1).into();
        } else if first.0 > 0. {
            points.insert(0, (0., HEIGHT));
        }
        let line = points.iter().map(|(x, y)| format!("{x:.1} {y:.1}")).collect::<Vec<_>>().join("L");
        // Both corners of the box, so that a flat line is not stretched to fill it.
        story.area = format!("M{:.1} {HEIGHT}L{line}L{now_x:.1} {HEIGHT}Z", points[0].0).into();
        story.line = format!("M{line}").into();
        let ahead = match forecast(window) {
            RunsOut(out) => {
                if window.used_percent >= LIKELY {
                    story.out_x = x(out as f64) as f32;
                }
                Some((x(out as f64), TOP))
            }
            Lasts => state.pace.at_reset(provider, window, now).map(|used| (WIDTH, y(used))),
            Unknown => None,
        };
        if let Some((to_x, to_y)) = ahead {
            // Short dashes: this part has not happened yet.
            let length = (to_x - now_x).hypot(to_y - now_y);
            let mut dashes = String::new();
            let mut from = 8.;
            while from < length {
                let at = |far: f64| (now_x + (to_x - now_x) * far / length, now_y + (to_y - now_y) * far / length);
                let ((ax, ay), (bx, by)) = (at(from), at((from + 3.).min(length)));
                dashes += &format!("M{ax:.1} {ay:.1}L{bx:.1} {by:.1}");
                from += 8.;
            }
            story.ahead = dashes.into();
        }
        (story.now_x, story.now_y) = (now_x as f32, now_y as f32);
        story.used = format!("{:.0}% used", window.used_percent).into();
        story.start = chrono::DateTime::from_timestamp(end - FIVE_HOURS, 0).map(|at| crate::tools::time_of_day(at.with_timezone(&chrono::Local))).unwrap_or_default().into();
        story.end = format!("Resets {}", reset(Some(end), now).trim_start_matches("at ")).into();
    }
    // The other limit that matters most: used up, then the first to run out, then the week itself.
    // A headline about the week keeps its numbers in view.
    let other = week_leads.map(|(window, _)| window).or_else(|| usage.windows.iter().filter(|window| !std::ptr::eq(*window, lead)).min_by_key(|window| match forecast(window) {
        _ if window.used_percent >= 100. => (0, 0),
        RunsOut(out) => (1, out),
        _ => (if window.label == "7d" { 2 } else { 3 }, 0),
    }));
    if let Some(window) = other {
        story.week = match window.label.as_str() { "7d" => "This week".to_string(), "5h" => "This session".into(), label => label.strip_prefix("7d ").map_or(label.to_string(), |model| format!("This week, {model}")) }.into();
        story.week_percent = window.used_percent.clamp(0., 100.) as f32;
        let ends = day(window.resets_at, now);
        let words = match forecast(window) {
            _ if ends.is_empty() => String::new(),
            _ if window.used_percent >= 100. => format!("Back {ends}"),
            // The headline has said when it runs out.
            RunsOut(out) if week_leads.is_none() => format!("Runs out {}", day(Some(out), now)),
            RunsOut(_) => format!("Resets {ends}"),
            Lasts => format!("Enough until {ends}"),
            Unknown => format!("Resets {ends}"),
        };
        story.week_low = window.used_percent >= 100. || matches!(forecast(window), RunsOut(_));
        story.week_leads = week_leads.is_some();
        story.week_text = words.into();
        if let Some(end) = window.resets_at.filter(|end| window.label.starts_with("7d") && (0..=WEEK).contains(&(end - seconds))) {
            story.week_mark = ((WEEK - (end - seconds)) as f64 / WEEK as f64) as f32;
        }
    }
    story
}
pub fn request_row(pending: &Pending, draft: &Draft, system: bool, now: u64) -> NotchRequest {
    let question = draft.question(pending);
    let selected = draft.selected(pending);
    let options: Vec<_> = question["options"]
        .as_array()
        .map(|options| {
            options
                .iter()
                .map(|option| RequestOption {
                    label: option["label"].as_str().unwrap_or("").into(),
                    description: option["description"].as_str().unwrap_or("").into(),
                    selected: selected
                        .iter()
                        .any(|label| Some(label.as_str()) == option["label"].as_str()),
                })
                .collect()
        })
        .unwrap_or_default();
    let count = pending
        .tool_input
        .as_ref()
        .and_then(|input| input["questions"].as_array())
        .map(Vec::len)
        .unwrap_or(0);
    let left = if pending.held {
        draft.held_left_ms
    } else {
        None
    }
    .unwrap_or_else(|| pending.expires_ms.saturating_sub(now));
    let (always, always_place) = nubi_core::protocol::always_label(&pending.always).unwrap_or_default();
    NotchRequest {
        always: always.into(),
        always_place: always_place.into(),
        id: pending.id.to_string().into(),
        provider: pending.provider.as_str().into(),
        session_key: pending.session_key.as_str().into(),
        name: Some(title(&pending.name, &pending.folder))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| crate::host::alert_source(&pending.provider).into())
            .into(),
        title: if pending.kind == "question" {
            "has a question".into()
        } else {
            wants_words(pending.tool_name.as_deref())
        }
        .into(),
        summary: {
            let summary = summary(pending.tool_name.as_deref(), pending.tool_input.as_ref());
            if summary.is_empty() {
                pending.tool_name.clone().unwrap_or_else(|| "tool".into())
            } else {
                summary
            }
        }
        .into(),
        question: pending.kind == "question",
        missed: false,
        slim: system && pending.kind != "question",
        held: pending.held,
        full: !system,
        countdown: clock(left).into(),
        remaining: (left as f64
            / if draft.total_ms > 0 {
                draft.total_ms
            } else {
                pending.expires_ms.saturating_sub(pending.created_ms).max(1)
            } as f64)
            .min(1.) as f32,
        step: [
            (count > 1).then(|| format!("{} of {count}", draft.step + 1)),
            question["header"].as_str().filter(|text| !text.is_empty()).map(Into::into),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<String>>()
        .join(" · ")
        .into(),
        prompt: question["question"].as_str().unwrap_or("").into(),
        custom: draft.custom.as_str().into(),
        question_index: draft.step as i32,
        multi: question["multiSelect"].as_bool().unwrap_or(false),
        can_submit: !selected.is_empty(),
        height: if pending.kind == "question" {
            204. + options.len() as f32 * 48.
        } else if system {
            44.
        } else {
            146.
        },
        options: model(options),
        ..Default::default()
    }
}
// Preserve model identity: countdown updates must not recreate active inputs.
pub(crate) fn sync_requests(target: &VecModel<NotchRequest>, rows: Vec<NotchRequest>) {
    // Remove disappeared cards instead of assigning their successor into an active input.
    for index in (0..target.row_count()).rev() {
        if target
            .row_data(index)
            .is_some_and(|old| !rows.iter().any(|row| row.id == old.id))
        {
            target.remove(index);
        }
    }
    for (index, mut row) in rows.iter().cloned().enumerate() {
        if let Some(previous) = target
            .row_data(index)
            .filter(|previous| previous.id == row.id)
        {
            if previous.question_index == row.question_index && previous.prompt == row.prompt {
                if let Some(options) = previous
                    .options
                    .as_any()
                    .downcast_ref::<VecModel<RequestOption>>()
                {
                    sync(options, row.options.iter().collect());
                    row.options = previous.options.clone();
                }
            }
            if previous == row {
                continue;
            }
            target.set_row_data(index, row);
        } else if index < target.row_count() {
            target.insert(index, row);
        } else {
            target.push(row);
        }
    }
    while target.row_count() > rows.len() {
        target.remove(target.row_count() - 1);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nubi_core::protocol::HookMsg;
    #[test]
    fn source_countdown_and_reset_boundaries() {
        assert_eq!(clock(59_001), "1:00");
        assert_eq!(clock(59_000), "59s");
        assert_eq!(clock(600_000), "10:00");
        assert_eq!(reset(Some(0), 0), "");
        assert_eq!(reset(Some(1), 1000), "now");
        use chrono::TimeZone;
        let noon = chrono::Local.with_ymd_and_hms(2026, 6, 10, 12, 0, 0).unwrap().timestamp();
        let after = |hours: i64| reset(Some(noon + hours * 3600), noon as u64 * 1000);
        let hour = |hours: i64| crate::tools::time_of_day(chrono::DateTime::from_timestamp(noon + hours * 3600, 0).unwrap().into());
        assert_eq!(after(2), format!("at {}", hour(2)));
        assert_eq!(after(24), format!("tomorrow {}", hour(24)));
        assert_eq!(after(72), format!("Sat {}", hour(72)));
        assert_eq!(after(240), "Jun 20");
    }
    #[test]
    fn the_usage_headline_names_the_limit_that_ends_the_work_first() {
        let (host, _) = crate::host::NativeHost::from_settings(Default::default());
        use chrono::TimeZone;
        // Noon, so that "today" and "tomorrow" do not depend on when the test runs.
        let noon = chrono::Local.with_ymd_and_hms(2026, 6, 10, 12, 0, 0).unwrap().timestamp();
        const HOUR: i64 = 3600;
        // Percent used and hours to the reset, of the session and of the week.
        let story = |five: (f64, i64), week: (f64, i64), status: &str| {
            let window = |label: &str, (used, hours): (f64, i64)| nubi_core::state::Window { id: label.into(), label: label.into(), used_percent: used, resets_at: Some(noon + hours * HOUR) };
            with(&host, |state| {
                state.usage.insert("claude".into(), nubi_core::state::Usage { provider: "claude".into(), account: String::new(), status: status.into(), fetched_ms: None, message: None, windows: vec![window("5h", five), window("7d", week)] });
                usage_story(state, "claude", noon as u64 * 1000)
            })
        };
        let said = |story: &crate::UsageStory| [story.say.to_string(), story.sub.to_string(), story.week_text.to_string()];
        let at = |hours: i64| reset(Some(noon + hours * HOUR), noon as u64 * 1000);

        let week = story((7., 2), (91., 73), "ok"); // 95 hours for 91%: 9 more.
        assert_eq!(said(&week), ["Week runs out today", "2 days before it resets", "Resets Saturday"]);
        assert!(week.low && week.week_low && week.week_leads);
        let fresh = story((1., 5), (91., 73), "ok"); // Too early to say anything about the session.
        assert_eq!(fresh.say, "Week runs out today");
        let later = story((30., 2), (68., 73), "ok"); // 44 more hours.
        assert_eq!(said(&later), ["Enough for this session".to_string(), format!("Resets {}", at(2)), "Runs out Friday".into()]);
        assert!(!later.low && later.week_low && !later.week_leads);
        let both = story((30., 2), (20., 73), "ok");
        assert_eq!(said(&both), ["Enough until it resets".to_string(), at(2), "Enough until Saturday".into()]);
        let session = story((75., 2), (91., 73), "ok"); // The session goes first, in one hour.
        assert_eq!(said(&session), [format!("Runs out {}", at(1).replace("at ", "around ")), "1 h before it resets".into(), "Runs out today".into()]);
        let maybe = story((50., 3), (20., 73), "ok"); // 25% an hour, but early: a remark, not a warning.
        assert_eq!(said(&maybe)[..2], ["50% used".to_string(), format!("At this pace it could run out {}", at(2).replace("at ", "around "))]);
        assert!(!maybe.low && maybe.out_x < 0.);
        let used = story((100., 2), (91., 73), "ok");
        assert_eq!(said(&used), ["Used up".to_string(), format!("Back {}", at(2)), "Runs out today".into()]);
        let old = story((7., 2), (91., 73), "error"); // Old numbers say nothing about the time ahead.
        assert_eq!(said(&old), ["7% used".to_string(), format!("Resets {}", at(2)), "Resets Saturday".into()]);
    }
    #[test]
    fn two_claude_accounts_do_not_mix() {
        use nubi_core::host::Host;
        let (host, _) = crate::host::NativeHost::from_settings(Default::default());
        let now = nubi_core::state::now_ms();
        let tell = |account: &str, used: f64| {
            host.on_hook(&HookMsg { provider: "claude".into(), event: "StatusLine".into(), account: account.into(), tool_input: Some(serde_json::json!({"five_hour": {"used_percentage": used, "resets_at": now / 1000 + 3600}})), ..Default::default() });
        };
        for _ in 0..2 {
            tell(&nubi_core::accounts::here(), 65.);
            tell(".claude-account2", 12.);
        }
        with(&host, |state| {
            state.on_event(&HookMsg { provider: "claude".into(), session_id: "b".into(), event: "UserPromptSubmit".into(), account: ".claude-account2".into(), ..Default::default() });
            let rows: Vec<_> = state.usage_keys().iter().map(|key| provider_row(state, key, now)).collect();
            let said: Vec<_> = rows.iter().map(|row| (row.name.as_str(), row.provider.as_str(), row.session, row.activity.as_str())).collect();
            assert_eq!(said, [("Claude", "claude", 65., ""), ("Claude account2", "claude", 12., "working"), ("Codex", "codex", 0., "")]);
        });
    }
    #[test]
    fn the_usage_line_keeps_its_marks_while_usage_grows() {
        use nubi_core::host::Host;
        let (host, _) = crate::host::NativeHost::from_settings(Default::default());
        let now = nubi_core::state::now_ms();
        let resets = (now / 1000) as i64 + 2 * 3600;
        // What the status line of a terminal sends.
        let report = |used: f64, resets: i64| {
            host.on_hook(&HookMsg { provider: "claude".into(), event: "StatusLine".into(), tool_input: Some(serde_json::json!({"five_hour": {"used_percentage": used, "resets_at": resets}})), ..Default::default() });
        };
        with(&host, |state| for (used, minutes) in [(10., 150), (30., 90), (32., 20)] {
            state.pace.note("claude", &[nubi_core::state::Window { id: "five_hour".into(), label: "5h".into(), used_percent: used, resets_at: Some(resets) }], now - minutes * 60_000);
        });
        // The points before the last one, which is now.
        let line = || with(&host, |state| { let story = usage_story(state, "claude", now); (story.line.rsplit_once('L').unwrap().0.to_string(), story.used.to_string()) });
        report(40., resets);
        let (marks, used) = line();
        assert_eq!((marks.matches('L').count(), used.as_str()), (2, "40% used"));
        report(76., resets);
        assert_eq!(line(), (marks.clone(), "76% used".into()), "more use moves only the last point");
        report(32., resets);
        report(88., resets - 5 * 3600);
        assert_eq!(line(), (marks, "76% used".into()), "idle terminals repeat old numbers");
    }
    #[test]
    fn requests_say_what_they_want_and_hide_no_value() {
        let input = |value: serde_json::Value| Some(value);
        for (tool, words) in [
            ("Bash", "wants to run a command"),
            ("Edit", "wants to edit a file"),
            ("WebFetch", "wants to open a web page"),
            ("mcp__github__create_issue", "wants to use github: create issue"),
            ("ReportFindings", "wants to use ReportFindings"),
        ] {
            assert_eq!(wants_words(Some(tool)), words);
        }
        assert_eq!(wants_words(None), "wants to use a tool");
        let shown = |tool, value| summary(Some(tool), input(value).as_ref());
        assert_eq!(shown("Bash", serde_json::json!({"description": "Tidy up", "command": "rm -rf dist"})), "rm -rf dist");
        assert_eq!(shown("shell", serde_json::json!({"workdir": "C:/x", "command": ["bash", "-lc", "make"]})), "bash -lc make");
        assert_eq!(shown("Glob", serde_json::json!({"path": "src", "pattern": "*.rs"})), "path: src\npattern: *.rs");
        assert_eq!(shown("mcp__mail__send", serde_json::json!({"to": "a@b.c", "url": "x", "count": 2})), "to: a@b.c\nurl: x\ncount: 2");
    }
    #[test]
    fn only_a_blocked_session_needs_the_person() {
        let mut state = Inner::default();
        let event = |name: &str| HookMsg { provider: "claude".into(), session_id: "a".into(), event: name.into(), tool_name: Some("Bash".into()), message: Some("All done".into()), ..Default::default() };
        let mut said = |name: &str, ms: u64| {
            state.on_event(&event(name));
            let session = &state.sessions["claude:a"];
            let (mood, ago, needs) = mood(session, session.last_event_ms, session.last_event_ms + ms);
            (format!("{mood} {ago}"), needs)
        };
        assert_eq!(said("SessionStart", 0), ("Ready ".into(), false));
        assert_eq!(said("PreToolUse", 260_000), ("Working for 4 min".into(), false));
        assert_eq!(said("PermissionRequest", 7_300_000), ("Needs you for 2 h".into(), true));
        assert_eq!(said("Stop", 59_000), ("Finished just now".into(), false));
    }
    #[test]
    fn typed_requests_preserve_unicode_multiselect_and_real_deadlines() {
        let (host, _events) = NativeHost::from_settings(Default::default());
        let message = HookMsg {
            provider: "claude".into(),
            session_id: "test".into(),
            event: "PreToolUse".into(),
            tool_name: Some("AskUserQuestion".into()),
            tool_input: Some(
                serde_json::json!({"questions":[{"question":"Which?", "multiSelect":true,"options":[{"label":"日本語"},{"label":"Rust"}]}]}),
            ),
            ..Default::default()
        };
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let id = host.add_pending(&message, tx, 60_000);
        with(&host, |state| {
            let pending = &state.pending[&id];
            let draft = Draft {
                answers: BTreeMap::from([("Which?".into(), vec!["日本語".into(), "Rust".into()])]),
                ..Default::default()
            };
            let row = request_row(pending, &draft, true, pending.created_ms);
            assert!(row.question && row.multi && row.can_submit);
            assert!(!row.slim);
            assert_eq!(row.options.row_count(), 2);
            assert!(row.options.row_data(0).unwrap().selected);
            assert_eq!(row.countdown, "1:00");
            state
                .answer(
                    id,
                    Reply {
                        decision: "answer".into(),
                        answers: Some(serde_json::Map::from_iter([(
                            "Which?".into(),
                            serde_json::json!("日本語, Rust"),
                        )])),
                        message: None,
                    },
                )
                .unwrap();
        });
        assert_eq!(
            rx.try_recv().unwrap().answers.unwrap()["Which?"],
            "日本語, Rust"
        );
        assert!(
            with(&host, |state| state.answer(
                id,
                Reply {
                    decision: "deny".into(),
                    answers: None,
                    message: None
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn extended_hold_keeps_the_original_countdown_scale() {
        let (host, _events) = NativeHost::from_settings(Default::default());
        let message = HookMsg {
            provider: "claude".into(),
            session_id: "held".into(),
            event: "PermissionRequest".into(),
            ..Default::default()
        };
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let id = host.add_pending(&message, tx, 60_000);
        with(&host, |state| {
            let pending = state.pending.get_mut(&id).unwrap();
            let draft = Draft {
                total_ms: 60_000,
                ..Default::default()
            };
            let before = request_row(pending, &draft, true, pending.created_ms + 30_000);
            pending.expires_ms += 20_000;
            pending.held = true;
            let after = request_row(pending, &draft, true, pending.created_ms + 50_000);
            assert_eq!(before.countdown, "30s");
            assert_eq!(before.countdown, after.countdown);
            assert_eq!(before.remaining, after.remaining);
            assert_eq!(after.remaining, 0.5);
        });
    }
}
