//! Shelf copies of dropped files and native Shell transfer. Removal deletes only Nubi's copy.
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::HWND,
        System::{
            Com::IDataObject,
            Ole::{OleInitialize, OleUninitialize, DROPEFFECT_COPY, DROPEFFECT_LINK},
        },
        UI::{
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

/// Dropped files are copied into `dir`, one folder per item (`dir/<id>/<name>`), so a
/// held copy survives the original being moved or deleted, and survives a restart.
#[derive(Default)]
pub struct Shelf {
    pub dir: PathBuf,
    pub paths: Vec<PathBuf>,
}
impl Shelf {
    /// Loads the copies a previous run kept, oldest first.
    pub fn load(dir: PathBuf) -> Self {
        let mut items: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|slot| {
                let item = std::fs::read_dir(slot.path()).ok()?.flatten().next()?.path();
                Some((slot.file_name().to_string_lossy().into_owned(), item))
            })
            .collect();
        items.sort();
        Self { dir, paths: items.into_iter().map(|(_, item)| item).collect() }
    }
    /// True for a path that is already one of the shelf's own copies.
    pub fn holds(&self, path: &Path) -> bool {
        path.starts_with(&self.dir)
    }
    pub fn add(&mut self, path: PathBuf) -> Result<(), String> {
        if !self.holds(&path) {
            return Err("Only shelf copies can be listed".into());
        }
        if !self.paths.contains(&path) {
            self.paths.push(path);
        }
        Ok(())
    }
    /// The name of an item's own folder. It stays the same, also after a restart.
    pub fn id(path: &Path) -> String {
        path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned()
    }
    /// Removes the item and deletes Nubi's copy. The original file is never touched.
    pub fn remove(&mut self, index: usize) {
        if index < self.paths.len() {
            let item = self.paths.remove(index);
            if let Some(slot) = item.parent().filter(|slot| slot.starts_with(&self.dir) && *slot != self.dir) {
                let _ = std::fs::remove_dir_all(slot);
            }
        }
    }
}

/// Copies a dropped file or folder into a new slot of `dir`; returns the copy's path.
/// Runs off the UI thread: a large file can take seconds.
pub fn copy_in(dir: &Path, source: &Path) -> Result<PathBuf, String> {
    if !source.is_absolute() || !source.exists() {
        return Err(format!("{} cannot be copied", source.display()));
    }
    let name = source.file_name().ok_or_else(|| format!("{} cannot be copied", source.display()))?;
    let slot = new_slot(dir)?;
    let target = slot.join(name);
    let copied = if source.is_dir() { copy_dir(source, &target) } else { std::fs::copy(source, &target).map(|_| ()) };
    copied.map_err(|e| {
        let _ = std::fs::remove_dir_all(&slot);
        format!("Copy of {} failed: {e}", source.display())
    })?;
    Ok(target)
}
fn new_slot(dir: &Path) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    // Zero padding keeps slot names in drop order when sorted as text.
    let slot = dir.join(format!("{stamp:039}"));
    std::fs::create_dir_all(&slot).map_err(|e| e.to_string())?;
    Ok(slot)
}
/// Stores a file that came from a phone in a new slot. Nothing ever opens it but the person.
pub fn receive(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let name = safe_name(name)?;
    let slot = new_slot(dir)?;
    let target = slot.join(&name);
    std::fs::write(&target, bytes).map_err(|e| {
        let _ = std::fs::remove_dir_all(&slot);
        format!("{name} could not be stored: {e}")
    })?;
    // Windows then warns before it runs, as with a download. Not every disk can keep this mark.
    let _ = std::fs::write(slot.join(format!("{name}:Zone.Identifier")), "[ZoneTransfer]\r\nZoneId=3\r\n");
    Ok(target)
}
/// A name from a phone as a file name of Windows. A path or a name of a device is refused.
pub fn safe_name(name: &str) -> Result<String, String> {
    const LONGEST: usize = 120; // The whole path must stay under the 260 that File Explorer takes.
    let name = name.trim();
    if name.is_empty() || name.contains(['/', '\\']) || name.chars().all(|c| c == '.') {
        return Err("This file name cannot be used on the PC".into());
    }
    let name: String = name.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    // Windows drops dots and spaces at the end.
    let mut name = name.trim_end_matches(['.', ' ']).to_string();
    if name.chars().count() > LONGEST {
        let (stem, kind) = name.rsplit_once('.').filter(|(_, kind)| kind.chars().count() <= 10).unwrap_or((&name, ""));
        let end = if kind.is_empty() { String::new() } else { format!(".{kind}") };
        name = stem.chars().take(LONGEST - end.chars().count()).collect::<String>() + &end;
    }
    // "NUL.txt" is the device too.
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = |device: &str| stem.strip_prefix(device).is_some_and(|rest| rest.chars().count() == 1 && rest.contains(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return Err("This file name cannot be used on the PC".into());
    }
    Ok(name)
}
fn copy_dir(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let to = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, String> {
        unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            OleUninitialize();
        }
    }
}
struct Pidl(*mut ITEMIDLIST);
impl Pidl {
    fn parse(path: &Path) -> Result<Self, String> {
        let name = wide(path);
        let mut pidl = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None) }
            .map_err(|e| e.to_string())?;
        Ok(Self(pidl))
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            ILFree(Some(self.0));
        }
    }
}
pub fn open(path: &Path) -> Result<(), String> {
    let name = wide(path);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(name.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        Err("Windows could not open this path".into())
    } else {
        Ok(())
    }
}
pub fn reveal(path: &Path) -> Result<(), String> {
    // A missing item cannot be selected; show the folder it was in instead.
    if !path.exists() {
        return path.parent().filter(|parent| parent.exists()).map_or_else(
            || Err(format!("{} no longer exists", path.display())),
            open,
        );
    }
    let _apartment = Apartment::enter()?;
    let item = Pidl::parse(path)?;
    // With no selection array, the absolute item is selected in its parent folder.
    unsafe { SHOpenFolderAndSelectItems(item.0, None, 0) }.map_err(|e| e.to_string())
}
pub fn drag(hwnd: Option<HWND>, path: &Path) -> Result<(), String> {
    let _apartment = Apartment::enter()?;
    let parent = path.parent().ok_or("This path has no parent folder")?;
    let folder = Pidl::parse(parent)?;
    let item = Pidl::parse(path)?;
    let children = [unsafe { ILFindLastID(item.0) }.cast_const()];
    let data: IDataObject = unsafe { SHCreateDataObject(Some(folder.0), Some(&children), None) }
        .map_err(|e| e.to_string())?;
    // The Shell supplies IDropSource. COPY/LINK preserves the held original file.
    // https://learn.microsoft.com/windows/win32/api/shlobj_core/nf-shlobj_core-shdodragdrop
    unsafe { SHDoDragDrop(hwnd, &data, None, DROPEFFECT_COPY | DROPEFFECT_LINK) }
        .map_err(|e| e.to_string())?;
    Ok(())
}
/// Windows' own picture of a file: a photo, a video frame, a PDF page. `None` where it has none.
/// Slow for large files, so it runs off the UI thread. `edge`: its longest side in pixels.
pub fn picture(path: &Path, edge: i32) -> Option<image::RgbaImage> {
    use windows::Win32::{Foundation::SIZE, Graphics::Gdi::*};
    let _apartment = Apartment::enter().ok()?;
    let name = wide(path);
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: edge, cy: edge }, SIIGBF_THUMBNAILONLY).ok()?;
        let mut info = BITMAP::default();
        let read = GetObjectW(bitmap.into(), std::mem::size_of::<BITMAP>() as i32, Some((&raw mut info).cast()));
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Top row first.
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (width.max(0) as usize) * (height as usize) * 4];
        let lines = if read == 0 || pixels.is_empty() {
            0
        } else {
            let screen = GetDC(None);
            let lines = GetDIBits(screen, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS);
            ReleaseDC(None, screen);
            lines
        };
        let _ = DeleteObject(bitmap.into());
        if lines == 0 {
            return None;
        }
        // Formats without transparency leave the alpha at zero.
        let opaque = pixels.chunks_exact(4).all(|pixel| pixel[3] == 0);
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            if opaque {
                pixel[3] = 255;
            }
        }
        image::RgbaImage::from_raw(width as u32, height as u32, pixels)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_from_a_phone_stay_inside_the_shelf() {
        for name in ["", "  ", ".", "..", "a/b.txt", "..\\b.txt", "C:\\b.txt", "NUL", "nul.txt", "com1", "LPT9.log", "Aux .txt", "COM².txt"] {
            assert!(safe_name(name).is_err(), "{name}");
        }
        for (name, kept) in [("hours.docx", "hours.docx"), ("a:b?.txt", "a_b_.txt"), ("end. .", "end"), ("..rc", "..rc"), ("computer.txt", "computer.txt"), ("Ünï 日本.pdf", "Ünï 日本.pdf")] {
            assert_eq!(safe_name(name).unwrap(), kept);
        }
        let long = safe_name(&format!("{}.jpeg", "x".repeat(300))).unwrap();
        assert!(long.len() == 120 && long.ends_with("x.jpeg"));
    }
    #[test]
    fn a_received_file_is_stored_and_marked_as_a_download() {
        let store = std::env::temp_dir().join(format!("nubi-shelf-phone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store);
        let file = receive(&store, "hours.txt", b"9 to 5").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"9 to 5");
        assert_eq!(Shelf::load(store.clone()).paths, std::slice::from_ref(&file), "the mark is not a second item");
        assert_eq!(Shelf::id(&file).len(), 39);
        assert!(receive(&store, "../x", b"").is_err());
        std::fs::remove_dir_all(&store).unwrap();
    }
    #[test]
    fn shelf_copies_files_and_folders_and_removes_only_copies() {
        let root = std::env::temp_dir().join(format!("nubi-shelf-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("folder");
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        std::fs::write(folder.join("inner").join("a.txt"), "a").unwrap();
        let store = root.join("store");
        let mut shelf = Shelf::load(store.clone());
        assert!(shelf.add(folder.clone()).is_err(), "originals are never listed");
        assert!(copy_in(&store, Path::new("relative.txt")).is_err());
        let copy = copy_in(&store, &folder).unwrap();
        shelf.add(copy.clone()).unwrap();
        assert_eq!(std::fs::read_to_string(copy.join("inner").join("a.txt")).unwrap(), "a");
        shelf.remove(99);
        assert_eq!(shelf.paths.len(), 1);
        shelf.remove(0);
        assert!(!copy.exists());
        assert!(folder.join("inner").join("a.txt").exists(), "the original stays");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
