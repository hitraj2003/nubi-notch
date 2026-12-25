//! Drives a rendered window the way a person does: real pointer and key events, and finding
//! controls by the label a screen reader would say.
use slint::platform::{
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
};
use i_slint_core::item_tree::ParentItemTraversalMode;
use slint::private_unstable_api::re_exports::{AccessibleStringProperty, ItemRc, WindowInner};
use slint::{ComponentHandle, LogicalPosition, PlatformError, SharedString};
use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};

/// The clock is the test's own when it has one, so that what depends on time is exact.
struct Offscreen(Rc<MinimalSoftwareWindow>, Instant, Option<Rc<Cell<Duration>>>);
impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        self.2.as_ref().map_or_else(|| self.1.elapsed(), |clock| clock.get())
    }
}

/// One offscreen window for this test thread. Create the component after calling this.
pub fn window(width: u32, height: u32) -> Rc<MinimalSoftwareWindow> {
    window_at(width, height, None)
}
/// The same, with time that only the test moves.
pub fn window_at(width: u32, height: u32, clock: Option<Rc<Cell<Duration>>>) -> Rc<MinimalSoftwareWindow> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone(), Instant::now(), clock))).unwrap();
    window.set_size(slint::PhysicalSize::new(width, height));
    window
}

pub fn settle(ui: &impl ComponentHandle) {
    slint::platform::update_timers_and_animations();
    let _ = ui.window().take_snapshot();
}

pub fn key(ui: &impl ComponentHandle, text: impl Into<SharedString>) {
    let text = text.into();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text });
    settle(ui);
}

pub fn press(ui: &impl ComponentHandle, position: LogicalPosition) {
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
}
pub fn drag(ui: &impl ComponentHandle, position: LogicalPosition) {
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    settle(ui);
}
pub fn release(ui: &impl ComponentHandle, position: LogicalPosition) {
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    settle(ui);
}
pub fn click(ui: &impl ComponentHandle, position: LogicalPosition) {
    press(ui, position);
    release(ui, position);
}

/// The nearest labelled control around the focused item, with its label.
fn focused(ui: &impl ComponentHandle) -> Option<(String, ItemRc)> {
    let mut item = WindowInner::from_pub(ui.window()).focus_item.borrow().upgrade();
    while let Some(current) = item {
        if let Some(label) = current.accessible_string_property(AccessibleStringProperty::Label).filter(|label| !label.is_empty()) {
            return Some((label.into(), current));
        }
        item = current.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    None
}
pub fn focused_label(ui: &impl ComponentHandle) -> String {
    focused(ui).map(|(label, _)| label).unwrap_or_default()
}

/// Presses Tab until a control has focus and returns its rectangle: position, width, height.
pub fn tab_to(ui: &impl ComponentHandle, label: &str) -> (LogicalPosition, f32, f32) {
    let mut seen = Vec::new();
    for _ in 0..80 {
        key(ui, Key::Tab);
        if let Some((found, item)) = focused(ui) {
            if found == label {
                let area = item.geometry();
                let origin = item.map_to_window(area.origin);
                return (LogicalPosition::new(origin.x, origin.y), area.width(), area.height());
            }
            seen.push(found);
        }
    }
    panic!("Tab never reaches {label:?}; it reaches {seen:?}");
}
/// A labelled control reached with Tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub label: String,
    pub checkable: bool,
    pub at: LogicalPosition,
    pub width: f32,
    pub height: f32,
}
impl Control {
    pub fn middle(&self) -> LogicalPosition {
        LogicalPosition::new(self.at.x + self.width / 2., self.at.y + self.height / 2.)
    }
    pub fn holds(&self, point: LogicalPosition) -> bool {
        (self.at.x..=self.at.x + self.width).contains(&point.x) && (self.at.y..=self.at.y + self.height).contains(&point.y)
    }
}
pub fn focused_control(ui: &impl ComponentHandle) -> Option<Control> {
    let (label, item) = focused(ui)?;
    let area = item.geometry();
    let at = item.map_to_window(area.origin);
    let checkable = item.accessible_string_property(AccessibleStringProperty::Checkable).is_some_and(|on| on == "true");
    Some(Control { label, checkable, at: LogicalPosition::new(at.x, at.y), width: area.width(), height: area.height() })
}
/// The middle of the control that has the focus now, wherever it scrolls to later.
pub fn track(ui: &impl ComponentHandle) -> impl Fn() -> LogicalPosition {
    let (_, item) = focused(ui).expect("a control has the focus");
    move || {
        let area = item.geometry();
        let at = item.map_to_window(area.origin);
        LogicalPosition::new(at.x + area.width() / 2., at.y + area.height() / 2.)
    }
}
/// Every control one round of Tab reaches.
pub fn controls(ui: &impl ComponentHandle) -> Vec<Control> {
    let mut all: Vec<Control> = Vec::new();
    for _ in 0..80 {
        key(ui, Key::Tab);
        if let Some(control) = focused_control(ui) {
            if all.first().is_some_and(|first| first.label == control.label && first.at == control.at) {
                break;
            }
            all.push(control);
        }
    }
    all
}
pub fn popups(ui: &impl ComponentHandle) -> usize {
    WindowInner::from_pub(ui.window()).active_popups().len()
}
