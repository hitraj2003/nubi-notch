//! Quick launch: the person's own apps as tiles. Windows' own dialog, open on the list of all installed
//! apps, does the choosing, so there is nothing to type and any program or file works too.
use super::Com;
use std::sync::mpsc::Sender;
use windows::{
    core::{w, Interface, HSTRING, PWSTR},
    Win32::{
        Foundation::{HWND, SIZE},
        Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS},
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            FileOpenDialog, IFileOpenDialog, IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, FOS_ALLNONSTORAGEITEMS,
            FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS, SIGDN, SIGDN_FILESYSPATH, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIIGBF_ICONONLY,
        },
    },
};

/// The start of the id of such a tile. The rest is its name, a line break, and what Windows calls it.
/// Both in one, so that a saved layout is all that Nubi keeps.
pub const PREFIX: &str = "app:";
/// Enough for the 24px picture of a tile at 250%.
const SIDE: i32 = 64;

pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// What a worker thread found.
pub enum Event {
    Picked(String),
    Icon(String, Icon),
    /// Windows could not open it.
    Failed(String),
}

fn id(name: &str, target: &str) -> String {
    format!("{PREFIX}{}\n{target}", name.replace(['\r', '\n'], " "))
}

/// The name and the target of a tile, or None for a tile of Nubi's own.
pub fn parts(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(PREFIX)?.split_once('\n').filter(|(name, target)| !name.is_empty() && !target.is_empty())
}

/// Asks for an app, on a thread of its own because the dialog waits. It opens above the notch `owner`.
pub fn pick(owner: Option<isize>, events: Sender<Event>) {
    std::thread::spawn(move || {
        // The dialog needs a thread of this kind.
        let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        // Closing the dialog reads as an error too, and says nothing.
        if let Ok(id) = choose(owner) {
            let _ = events.send(Event::Picked(id));
        }
        if ready {
            unsafe { CoUninitialize() };
        }
    });
}

fn choose(owner: Option<isize>) -> windows::core::Result<String> {
    unsafe {
        let dialog = dialog()?;
        dialog.Show(owner.map(|handle| HWND(handle as _)))?;
        let item = dialog.GetResult()?;
        Ok(id(&said(&item, SIGDN_NORMALDISPLAY)?, &said(&item, SIGDN_DESKTOPABSOLUTEPARSING)?))
    }
}

/// Asks for a folder. None when the person closes the dialog. It waits: not on the UI thread.
pub fn pick_folder(owner: Option<isize>) -> Option<String> {
    let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let ask = || unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT)?;
        dialog.SetTitle(w!("Choose a folder for new agents"))?;
        dialog.Show(owner.map(|handle| HWND(handle as _)))?;
        said(&dialog.GetResult()?, SIGDN_FILESYSPATH)
    };
    let folder = ask().ok();
    if ready {
        unsafe { CoUninitialize() };
    }
    folder
}

fn dialog() -> windows::core::Result<IFileOpenDialog> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_ALLNONSTORAGEITEMS | FOS_NODEREFERENCELINKS | FOS_DONTADDTORECENT)?;
        dialog.SetTitle(w!("Choose an app for Controls"))?;
        dialog.SetOkButtonLabel(w!("Add"))?;
        let apps: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        dialog.SetFolder(&apps)?;
        Ok(dialog)
    }
}

fn said(item: &IShellItem, kind: SIGDN) -> windows::core::Result<String> {
    unsafe {
        let text: PWSTR = item.GetDisplayName(kind)?;
        let said = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as _));
        Ok(said)
    }
}

/// Opens the app of a tile. Not on the UI thread: Windows can handle messages of this app before it returns.
pub fn open(id: String, events: Sender<Event>) {
    std::thread::spawn(move || {
        let _com = Com::init();
        let opened = parts(&id).is_some_and(|(_, target)| {
            // An installed app has no path, only a place in the list of apps.
            let target = if target.starts_with("::") { format!("shell:{target}") } else { target.to_owned() };
            super::actions::open(&target)
        });
        if !opened {
            let _ = events.send(Event::Failed(id));
        }
    });
}

/// Reads the pictures one after the other, away from the UI thread: a slow drive must not hold up the notch.
pub fn icons(ids: Vec<String>, events: Sender<Event>) {
    if ids.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let _com = Com::init();
        for id in ids {
            let icon = parts(&id).and_then(|(_, target)| icon(target).ok());
            if let Some(icon) = icon {
                let _ = events.send(Event::Icon(id, icon));
            }
        }
    });
}

fn icon(target: &str) -> windows::core::Result<Icon> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(target), None)?;
        let bitmap = item.cast::<IShellItemImageFactory>()?.GetImage(SIZE { cx: SIDE, cy: SIDE }, SIIGBF_ICONONLY)?;
        let mut pixels = vec![0u8; (SIDE * SIDE * 4) as usize];
        let mut info = BITMAPINFO {
            // A negative height asks for the top line first.
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: SIDE, biHeight: -SIDE, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let screen = GetDC(None);
        let lines = GetDIBits(screen, bitmap, 0, SIDE as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        if lines != SIDE {
            return Err(windows::core::Error::from_thread());
        }
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Ok(Icon { width: SIDE as u32, height: SIDE as u32, pixels })
    }
}

/// The colors of a Windows icon are already multiplied by how solid they are.
pub fn image(icon: &Icon) -> slint::Image {
    slint::Image::from_rgba8_premultiplied(slint::SharedPixelBuffer::clone_from_slice(&icon.pixels, icon.width, icon.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_keeps_its_name_and_its_target_in_one_id() {
        let made = id("Paint\nx", r"C:\Tools\paint.exe");
        assert_eq!(parts(&made), Some(("Paint x", r"C:\Tools\paint.exe")));
        assert_eq!(parts("wifi"), None);
        assert_eq!(parts("app:Paint"), None);
        assert_eq!(parts("app:\nC:\\a.exe"), None);
    }

    /// Windows' side of it, without showing the dialog or starting anything.
    #[test]
    fn windows_gives_the_apps_list_and_a_picture() {
        let _com = Com::init();
        let explorer = format!(r"{}\explorer.exe", std::env::var("WINDIR").unwrap());
        let found = icon(&explorer).unwrap();
        assert!(found.pixels.chunks_exact(4).any(|pixel| pixel[3] == 255), "something is drawn");
        assert!(icon(r"C:\no such\app.exe").is_err());
        std::thread::spawn(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let folder = dialog().unwrap().GetFolder().unwrap();
            assert!(said(&folder, SIGDN_DESKTOPABSOLUTEPARSING).unwrap().to_lowercase().contains("4234d49b-0245-4df3-b780-3893943456e1"), "it opens on the apps");
        })
        .join()
        .unwrap();
    }
}
