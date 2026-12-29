//! The keys that open the notch: press to open it with the keyboard in it, press again to put it away.
use super::Notch;
use crate::NotchWindow;
use slint::ComponentHandle;
use std::{cell::RefCell, rc::Rc};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

#[derive(Default)]
pub(crate) struct NotchKeys {
    // The window that had the keyboard before the notch took it.
    before: isize,
    // The keys opened it, not the pointer: it goes when another window gets the keyboard.
    holds: bool,
}

impl NotchKeys {
    pub(crate) fn hotkey(&mut self, ui: &NotchWindow, notch: &Rc<RefCell<Notch>>) {
        let front = unsafe { GetForegroundWindow() } as isize;
        let mine = crate::ui::hwnd(ui.window()).unwrap_or(0);
        if let Some(back) = self.press(ui, notch, front, mine) {
            unsafe { SetForegroundWindow(back as _) };
        }
    }

    /// `front` has the keyboard, `mine` is the notch's window. Returns the window that gets the keyboard back.
    pub(super) fn press(&mut self, ui: &NotchWindow, notch: &Rc<RefCell<Notch>>, front: isize, mine: isize) -> Option<isize> {
        if ui.get_opened() && front == mine {
            self.holds = false;
            ui.invoke_put_away();
            return Some(std::mem::take(&mut self.before)).filter(|window| *window != 0);
        }
        if front != mine {
            self.before = front;
        }
        // As a click: the pointer comes first, so an agent that asks is on show.
        if !ui.get_opened() {
            notch.borrow_mut().pointer(true, ui);
        }
        ui.invoke_pill_clicked();
        self.holds = true;
        None
    }

    /// Another window got the keyboard. With the pointer over it, the notch opened that window itself: then it stays.
    pub(crate) fn left(&mut self, ui: &NotchWindow, inside: bool) {
        if std::mem::take(&mut self.holds) && !inside && ui.get_opened() {
            self.before = 0;
            ui.invoke_put_away();
        }
    }
}
