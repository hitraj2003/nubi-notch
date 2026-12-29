//! The quiet question under the closed notch ("Nubi closed by itself"). It stays until it is answered.
//! The words and answers are in `state.notices`; an alert and the update offer go before it.
use super::*;
use crate::{host::UiEvent, singleton::Action, NotchNotice};
use nubi_core::host::Host;
use nubi_core::state::Notice;

/// Puts a question up. One with the same id is replaced.
pub fn ask(host: &NativeHost, notice: Notice) {
    with(host, |state| match state.notices.iter_mut().find(|old| old.id == notice.id) {
        Some(old) => *old = notice,
        None => state.notices.push(notice),
    });
    host.emit_state();
}

/// Takes a question down. False when it was not there.
pub fn withdraw(host: &NativeHost, id: &str) -> bool {
    let gone = with(host, |state| {
        let before = state.notices.len();
        state.notices.retain(|notice| notice.id != id);
        state.notices.len() != before
    });
    host.emit_state();
    gone
}

pub(super) fn connect(ui: &NotchWindow, host: NativeHost) {
    ui.global::<NotchData>().on_notice_answer(move |id, yes| {
        // A second click on a card that is already answered does nothing.
        if !withdraw(&host, &id) || !yes {
            return;
        }
        if id == "meeting" {
            host.today.join();
            return;
        }
        let event = match id.as_str() {
            "crash" => UiEvent::Activate(Action::Crash),
            "daily" => UiEvent::ShowDay,
            _ => return,
        };
        if let Err(error) = host.post(event) {
            eprintln!("[nubi] notice: {error}");
        }
    });
}

impl Notch {
    /// Shows the oldest question, or none during Do not disturb.
    pub(crate) fn sync_notice(&self, ui: &NotchWindow) {
        let row = with(&self.host, |state| {
            let first = state.notices.first().cloned()?;
            (!crate::host::dnd_active(state)).then_some(first)
        })
        .map(|notice| NotchNotice { id: notice.id.into(), title: notice.title.into(), yes: notice.yes.into(), no: notice.no.into() })
        .unwrap_or_default();
        let data = ui.global::<NotchData>();
        if data.get_notice() != row {
            if data.get_focused_request().starts_with("notice:") {
                data.set_focused_request("".into());
            }
            data.set_notice(row);
        }
    }
}
