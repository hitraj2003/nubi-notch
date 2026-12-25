//! The live blur behind the notch (the Acrylic surface).
//!
//! Windows can blur what is behind a window, but only for the whole rectangle of that window, and the notch is
//! round. So the blur is a window of its own, directly below the notch, and its picture is cut with smooth
//! corners by the Windows composition layer. It never takes the pointer or the keyboard.
use std::{cell::RefCell, mem::ManuallyDrop};
use windows::{
    core::{w, Interface, Result},
    System::DispatcherQueueController,
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH},
        System::WinRT::{
            Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DispatcherQueueOptions,
            DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
        },
        UI::WindowsAndMessaging::*,
    },
    UI::Composition::{CompositionRoundedRectangleGeometry, Compositor, Desktop::DesktopWindowTarget},
};
use windows_numerics::Vector2;

pub struct Backdrop {
    window: HWND,
    target: DesktopWindowTarget,
    compositor: Compositor,
    outline: CompositionRoundedRectangleGeometry,
    placed: RECT,
    shown: bool,
}

thread_local! {
    // Never dropped with the thread: Windows takes its composition parts down before that, and touching them then crashes.
    // The queue must outlive every compositor on its thread.
    static QUEUE: RefCell<Option<ManuallyDrop<DispatcherQueueController>>> = const { RefCell::new(None) };
    static OWN: RefCell<[Option<ManuallyDrop<Backdrop>>; 2]> = const { RefCell::new([None, None]) };
    static FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Backdrop {
    pub fn new() -> Result<Self> {
        QUEUE.with(|queue| -> Result<()> {
            let mut queue = queue.borrow_mut();
            if queue.is_none() {
                *queue = Some(ManuallyDrop::new(unsafe {
                    CreateDispatcherQueueController(DispatcherQueueOptions {
                        dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                        threadType: DQTYPE_THREAD_CURRENT,
                        apartmentType: DQTAT_COM_NONE,
                    })?
                }));
            }
            Ok(())
        })?;
        let compositor = Compositor::new()?;
        // Layered and transparent: a click goes to whatever is below, also in another program.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!("Nubi blur"),
                WS_POPUP,
                0, 0, 1, 1,
                None, None, None, None,
            )?
        };
        let build = || -> Result<_> {
            let on = 1_i32;
            unsafe {
                SetLayeredWindowAttributes(window, Default::default(), 255, LWA_ALPHA)?;
                DwmSetWindowAttribute(window, DWMWA_USE_HOSTBACKDROPBRUSH, (&raw const on).cast(), 4)?;
            }
            let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(window, false)? };
            let visual = compositor.CreateSpriteVisual()?;
            visual.SetRelativeSizeAdjustment(Vector2 { X: 1., Y: 1. })?;
            visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            let outline = compositor.CreateRoundedRectangleGeometry()?;
            visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&outline)?)?;
            target.SetRoot(&visual)?;
            Ok((target, outline))
        };
        match build() {
            Ok((target, outline)) => Ok(Self { window, target, compositor, outline, placed: RECT::default(), shown: false }),
            Err(error) => {
                unsafe { let _ = DestroyWindow(window); }
                Err(error)
            }
        }
    }

    /// Lies over `area` of the screen, directly below the window `above`.
    pub fn place(&mut self, area: RECT, above: HWND) {
        // Another program can bring its own topmost window between the two, so the order is checked too.
        let below = unsafe { GetWindow(above, GW_HWNDNEXT) }.is_ok_and(|next| next == self.window);
        if self.placed == area && self.shown && below {
            return;
        }
        self.placed = area;
        self.shown = true;
        unsafe {
            let _ = SetWindowPos(self.window, Some(above), area.left, area.top, area.right - area.left, area.bottom - area.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
    pub fn cut(&self, [x, y, width, height]: [f32; 4], radius: f32) {
        let _ = self.outline.SetOffset(Vector2 { X: x, Y: y });
        let _ = self.outline.SetSize(Vector2 { X: width.max(0.), Y: height.max(0.) });
        let _ = self.outline.SetCornerRadius(Vector2 { X: radius, Y: radius });
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        let _ = self.target.Close();
        let _ = self.compositor.Close();
        unsafe { let _ = DestroyWindow(self.window); }
    }
}

/// Which window the blur belongs to.
pub const NOTCH: usize = 0;
pub const MESSAGE: usize = 1;

/// The blur below one of Nubi's round windows: on when there is a shape to blur, in physical pixels of that window.
/// Without it (an older Windows) the surface is only see-through.
pub fn under(slot: usize, above: isize, cut: Option<([f32; 4], f32)>) {
    let Some((bounds, radius)) = cut else {
        drop(OWN.with(|own| own.borrow_mut()[slot].take()).map(ManuallyDrop::into_inner));
        return;
    };
    if FAILED.get() {
        return;
    }
    OWN.with(|own| {
        let own = &mut own.borrow_mut()[slot];
        if own.is_none() {
            match Backdrop::new() {
                Ok(made) => *own = Some(ManuallyDrop::new(made)),
                Err(error) => {
                    eprintln!("[nubi] blur: {error}");
                    FAILED.set(true);
                    return;
                }
            }
        }
        let blur = own.as_mut().unwrap();
        let above = HWND(above as *mut _);
        let mut area = RECT::default();
        if unsafe { GetWindowRect(above, &mut area) }.is_ok() {
            blur.cut(bounds, radius);
            blur.place(area, above);
        }
    });
}

/// The blur behind a whole window with a frame, such as the Agents window: Windows cuts that one itself.
pub fn window(handle: Option<isize>, on: bool) {
    #[repr(C)]
    struct Accent { state: u32, flags: u32, color: u32, animation: u32 }
    #[repr(C)]
    struct Data { attribute: u32, data: *mut Accent, size: usize }
    thread_local! { static NOW: std::cell::Cell<(isize, bool)> = const { std::cell::Cell::new((0, false)) }; }
    let Some(handle) = handle else { return };
    let before = NOW.replace((handle, on));
    if before == (handle, on) || (before.0 != handle && !on) {
        return;
    }
    // Not in the Windows headers, but the same since Windows 10.
    type Set = unsafe extern "system" fn(HWND, *mut Data) -> i32;
    unsafe {
        let Ok(library) = windows::Win32::System::LibraryLoader::GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(call) = windows::Win32::System::LibraryLoader::GetProcAddress(library, windows::core::s!("SetWindowCompositionAttribute")) else { return };
        let mut accent = Accent { state: if on { 4 } else { 0 }, flags: 0, color: 0x0100_0000, animation: 0 };
        let mut data = Data { attribute: 19, data: &mut accent, size: std::mem::size_of::<Accent>() };
        std::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(call)(HWND(handle as *mut _), &mut data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows the blur for three seconds, for a look or a picture. `cargo test live_blur -- --ignored`
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn live_blur() {
        crate::native::enable_dpi_awareness();
        let above = unsafe {
            CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), w!("above"), WS_POPUP | WS_VISIBLE, 0, 0, 1, 1, None, None, None, None).unwrap()
        };
        let mut blur = Backdrop::new().unwrap();
        blur.cut([20., -40., 400., 240.], 32.);
        blur.place(RECT { left: 330, top: 200, right: 1130, bottom: 560 }, above);
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < 3500 {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message); }
            }
            // It grows, as the notch does.
            let grown = (start.elapsed().as_millis() as f32 / 5.).min(300.);
            blur.cut([20., -40., 400. + grown, 240.], 32.);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        // The blur goes first: Windows crashes when it is the last window of its thread.
        drop(blur);
        unsafe { DestroyWindow(above).unwrap(); }
    }
}
