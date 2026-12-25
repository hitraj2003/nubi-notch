//! What the notch, its messages and the Agents window are made of: nine surfaces, each for a dark and a light look.
//! Values: docs/mockups/2026-12-24-sessions-usage-controls.html. The black surface keeps the colors of `theme.slint`.
use crate::{Skin, Theme};
use nubi_core::settings::Settings;
use slint::Color;
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};

/// The surfaces in the order of the picker: saved value and name.
pub const SURFACES: &[(&str, &str)] = &[
    ("ember", "Ember"), ("graphite", "Graphite"), ("black", "Black"), ("follow", "Follows the agent"), ("fade", "Fade"),
    ("clear", "Clear"), ("acrylic", "Acrylic"), ("mica", "Mica"), ("color", "Your color"),
];
/// The colors offered for "Your color".
pub const OWN: &[(&str, &str)] = &[("#2f6f62", "Green"), ("#35639c", "Blue"), ("#8a3f52", "Red"), ("#7a6a2c", "Olive"), ("#5d6673", "Grey")];
/// How solid a see-through surface can be, in percent. Below this, words on a white page are hard to read.
pub const SOLID: std::ops::RangeInclusive<u8> = 68..=94;

/// `0xRRGGBB`.
fn rgb(value: u32) -> Color {
    Color::from_rgb_u8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}
/// `0xRRGGBBAA`.
fn rgba(value: u32) -> Color {
    Color::from_argb_u8(value as u8, (value >> 24) as u8, (value >> 16) as u8, (value >> 8) as u8)
}
fn hex(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16).ok().map(rgb)
}
fn alpha(color: Color, by: f32) -> Color {
    color.with_alpha(f32::from(color.alpha()) / 255. * by)
}
/// `top` over `ground`, as a solid color.
fn over(top: Color, ground: Color) -> Color {
    let part = f32::from(top.alpha()) / 255.;
    let mix = |a: u8, b: u8| (f32::from(a) * part + f32::from(b) * (1. - part)).round() as u8;
    Color::from_rgb_u8(mix(top.red(), ground.red()), mix(top.green(), ground.green()), mix(top.blue(), ground.blue()))
}

/// `part` of `a` and the rest of `b`, mixed the way the eye sees it (OKLab, as `color-mix` in the mockup).
fn mix(a: Color, part: f32, b: Color) -> Color {
    fn lab(color: Color) -> [f32; 3] {
        let line = |value: u8| {
            let value = f32::from(value) / 255.;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        let (r, g, b) = (line(color.red()), line(color.green()), line(color.blue()));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        [0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s]
    }
    let (a, b) = (lab(a), lab(b));
    let [l, x, y]: [f32; 3] = std::array::from_fn(|i| a[i] * part + b[i] * (1. - part));
    let cube = |value: f32| value * value * value;
    let (r, g, b) = (cube(l + 0.396_337_78 * x + 0.215_803_76 * y), cube(l - 0.105_561_346 * x - 0.063_854_17 * y), cube(l - 0.089_484_18 * x - 1.291_485_5 * y));
    let curve = |value: f32| {
        let value = value.clamp(0., 1.);
        ((if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1. / 2.4) - 0.055 }) * 255.).round() as u8
    };
    Color::from_rgb_u8(
        curve(4.076_741_7 * r - 3.307_711_6 * g + 0.230_969_94 * b),
        curve(-1.268_438 * r + 2.609_757_4 * g - 0.341_319_4 * b),
        curve(-0.004_196_086_3 * r - 0.703_418_6 * g + 1.707_614_7 * b),
    )
}

/// The color of an agent, as its mark has it.
fn agent(provider: &str) -> Color {
    rgb(if provider == "codex" { 0x6e9bef } else { 0xd97757 })
}

/// Every color of the chosen surface. `provider` is the agent on show, for the surface that follows it.
pub fn skin(settings: &Settings, dark: bool, provider: &str) -> Skin {
    let white = rgb(0xffffff);
    let pick = |night: u32, day: u32| rgb(if dark { night } else { day });
    let soft = |night: u32, day: u32| rgba(if dark { night } else { day });
    let solid = f32::from(settings.notch_solid.clamp(*SOLID.start(), *SOLID.end())) / 100.;
    let mut skin = Skin { used: true, ok: pick(0x4cd964, 0x24865a), warn: pick(0xffb340, 0xa96900), bad: pick(0xff6961, 0xbc4945), ..Default::default() };
    match settings.notch_surface.as_str() {
        "graphite" => {
            (skin.from, skin.to) = (pick(0x050506, 0xffffff), pick(0x212327, 0xe9ebef));
            (skin.tile, skin.tile_over, skin.track) = (pick(0x303238, 0xffffff), pick(0x3c3f46, 0xf6f7f9), pick(0x43464e, 0xcfd3da));
            (skin.shine, skin.edge) = (soft(0xffffff17, 0xffffffff), soft(0xffffff24, 0x1b1e2526));
            (skin.ink, skin.ink2) = (pick(0xf5f6f8, 0x1a1c20), pick(0xa9adb5, 0x575c66));
            (skin.accent, skin.accent_ink) = (skin.ink, pick(0x17181b, 0xffffff));
            skin.page = pick(0x131417, 0xe9ebef);
        }
        "follow" => {
            let tint = agent(provider);
            let part = |night: (f32, u32), day: (f32, u32)| { let (part, rest) = if dark { night } else { day }; mix(tint, part, rgb(rest)) };
            (skin.from, skin.to) = (pick(0x060606, 0xffffff), part((0.30, 0x0d0d0e), (0.24, 0xffffff)));
            skin.tile = if dark { mix(tint, 0.34, rgb(0x202023)) } else { rgba(0xffffffc9) };
            skin.tile_over = if dark { mix(tint, 0.42, rgb(0x2a2a2e)) } else { white };
            skin.track = part((0.40, 0x3a3a3e), (0.34, 0xe4e4e8));
            (skin.shine, skin.edge) = (soft(0xffffff14, 0xffffffff), alpha(tint, if dark { 0.6 } else { 0.45 }));
            (skin.ink, skin.ink2) = (pick(0xffffff, 0x1b1b1d), if dark { mix(tint, 0.22, rgb(0xc6c6ca)) } else { rgb(0x54545a) });
            (skin.accent, skin.accent_ink) = (skin.ink, pick(0x161618, 0xffffff));
            // The window shows every agent, so it takes only a little of one color.
            skin.page = part((0.10, 0x101011), (0.10, 0xffffff));
        }
        "color" => {
            let own = hex(&settings.notch_own).unwrap_or(rgb(0x2f6f62));
            let part = |night: (f32, u32), day: (f32, u32)| { let (part, rest) = if dark { night } else { day }; mix(own, part, rgb(rest)) };
            (skin.from, skin.to) = (part((0.22, 0x080808), (0.14, 0xffffff)), part((0.46, 0x121212), (0.38, 0xffffff)));
            skin.tile = if dark { mix(own, 0.52, rgb(0x2c2c2c)) } else { rgba(0xffffffb8) };
            skin.tile_over = if dark { mix(own, 0.62, rgb(0x343434)) } else { white };
            skin.track = if dark { mix(own, 0.55, rgb(0x4a4a4a)) } else { rgba(0x00000030) };
            (skin.shine, skin.edge) = (soft(0xffffff1a, 0xffffffff), soft(0xffffff2e, 0x0000001f));
            (skin.ink, skin.ink2) = (pick(0xffffff, 0x17171a), if dark { mix(own, 0.24, rgb(0xdcdcdc)) } else { rgb(0x424248) });
            (skin.accent, skin.accent_ink) = (skin.ink, pick(0x161618, 0xffffff));
            if !dark {
                (skin.ok, skin.warn, skin.bad) = (rgb(0x176a43), rgb(0x7d4d00), rgb(0x9c302d));
            }
            skin.page = part((0.30, 0x0c0c0c), (0.22, 0xffffff));
        }
        see_through @ ("fade" | "clear" | "acrylic" | "mica") => {
            let ground = if see_through == "fade" && dark { rgb(0) } else { pick(0x0c0c0e, 0xfcfbf9) };
            let part = if see_through == "mica" { 0.74 } else { solid };
            skin.solid = ground;
            skin.see_through = true;
            skin.fade = see_through == "fade";
            skin.blur = see_through == "acrylic";
            skin.part = part;
            (skin.from, skin.to) = if skin.fade { (ground, ground) } else { (alpha(ground, part), alpha(ground, part)) };
            (skin.tile, skin.tile_over, skin.track) = (soft(0xffffff24, 0x00000014), soft(0xffffff38, 0x00000022), soft(0xffffff40, 0x00000038));
            (skin.shine, skin.edge) = (soft(0xffffff1f, 0xffffffb0), if skin.fade { rgba(0) } else { soft(0xffffff38, 0xffffffb0) });
            (skin.ink, skin.ink2) = (pick(0xffffff, 0x17171a), pick(0xdedee2, 0x3d3d43));
            (skin.accent, skin.accent_ink) = (skin.ink, pick(0x161618, 0xffffff));
            (skin.ok, skin.warn, skin.bad) = (pick(0x66e07c, 0x125c39), pick(0xffbd59, 0x6d4300), pick(0xffa39c, 0x8f2723));
            skin.page = alpha(ground, part);
            if see_through == "mica" {
                let [a, b, c, d, e] = wallpaper(settings).unwrap_or([ground; 5]).map(|color| over(alpha(ground, part), color));
                skin.mica = true;
                (skin.wall1, skin.wall2, skin.wall3, skin.wall4, skin.wall5) = (a, b, c, d, e);
                (skin.from, skin.to, skin.page) = (c, c, c);
            }
        }
        "black" => return Skin::default(),
        _ => {
            (skin.from, skin.to) = (pick(0x0d0c0b, 0xfdfcfa), pick(0x2a2621, 0xefe9dd));
            (skin.tile, skin.tile_over, skin.track) = (pick(0x39342d, 0xe6dfd1), pick(0x464038, 0xdcd4c4), pick(0x4d463d, 0xd8d0c1));
            (skin.shine, skin.edge) = (soft(0xfff0d21a, 0xffffffff), soft(0xfff0d22b, 0x281e0a26));
            (skin.ink, skin.ink2) = (pick(0xf7f2e8, 0x1d1b17), pick(0xb9b0a1, 0x635d52));
            (skin.accent, skin.accent_ink) = (rgb(0xf5c842), rgb(0x3a2e05));
            (skin.ok, skin.warn, skin.bad) = (pick(0x4cd964, 0x1b7049), pick(0xff9640, 0x8a5500), pick(0xff6961, 0xa83c38));
            skin.page = pick(0x171513, 0xefe9dd);
        }
    }
    if !skin.see_through {
        skin.solid = skin.to;
    }
    // A chosen color takes the place of the surface's own color for "on".
    let chosen = match settings.notch_accent.as_str() {
        "terracotta" => Some(0xd97757), "blue" => Some(0x5b8def), "green" => Some(0x3fb37a), "violet" => Some(0x9b7bf3), _ => None,
    };
    if let Some(chosen) = chosen {
        // White words need a darker ground than the pure color.
        (skin.accent, skin.accent_ink) = (mix(rgb(chosen), 0.78, rgb(0)), white);
    } else if settings.notch_accent == "black" {
        (skin.accent, skin.accent_ink) = (skin.ink, over(alpha(skin.solid, 1.), skin.solid));
    }
    skin.pop = over(alpha(skin.tile, 0.5), skin.solid);
    skin.row = alpha(skin.tile, 0.5);
    skin.row_over = alpha(skin.tile, 0.85);
    skin
}

/// The look of the notch, for any window that wears it.
pub fn apply(theme: Theme<'_>, settings: &Settings, provider: &str) {
    let dark = crate::ui::apply_theme(&theme, &settings.notch_theme);
    let next = skin(settings, dark, provider);
    if theme.get_skin() != next {
        theme.set_skin(next);
    }
    theme.set_notch_accent(settings.notch_accent.as_str().into());
}

/// The agent whose color the surface takes: the one that did something last, a working one first.
pub fn follows(state: &nubi_core::state::Inner) -> String {
    state.sessions.values().filter(|session| state.settings.wants(&session.provider))
        .max_by_key(|session| (session.state == "waiting", session.state == "working", session.last_event_ms))
        .map(|session| session.provider.clone()).unwrap_or_default()
}

/// Five soft colors of the wallpaper along the place of the notch. None until it is read, and when there is no picture.
fn wallpaper(settings: &Settings) -> Option<[Color; 5]> {
    let small = SMALL.lock().unwrap_or_else(|error| error.into_inner()).clone();
    read_wallpaper();
    let small = small?;
    let (width, height) = small.dimensions();
    let (side, far) = (matches!(settings.edge.as_str(), "left" | "right"), matches!(settings.edge.as_str(), "bottom" | "right"));
    let (long, deep) = if side { (height, width) } else { (width, height) };
    // The open notch takes about a third of its edge, and a quarter of the way in.
    let middle = settings.notch_along.clamp(0., 1.) as f32;
    Some(std::array::from_fn(|index| {
        let along = (middle + (index as f32 - 2.) * 0.085).clamp(0.02, 0.98) * long as f32;
        let mut sum = [0_u32; 3];
        let mut count = 0;
        for step in -2..=2 {
            for v in 0..(deep / 4).max(1) {
                let u = ((along as i32) + step).clamp(0, long as i32 - 1) as u32;
                let v = if far { deep - 1 - v } else { v };
                let pixel = small.get_pixel(if side { v } else { u }, if side { u } else { v });
                (0..3).for_each(|part| sum[part] += u32::from(pixel[part]));
                count += 1;
            }
        }
        let [r, g, b] = sum.map(|part| (part / count) as u8);
        Color::from_rgb_u8(r, g, b)
    }))
}

/// The wallpaper, 64 colors wide.
static SMALL: Mutex<Option<std::sync::Arc<image::RgbImage>>> = Mutex::new(None);
static READING: AtomicBool = AtomicBool::new(false);
static KNOWN: Mutex<Option<(std::path::PathBuf, Option<std::time::SystemTime>)>> = Mutex::new(None);

/// Reads the wallpaper again when it is another one. The picture can be large, so this has a thread of its own.
fn read_wallpaper() {
    if cfg!(test) {
        return;
    }
    let Some(path) = wallpaper_path() else { return };
    let now = Some((path.clone(), std::fs::metadata(&path).and_then(|file| file.modified()).ok()));
    if *KNOWN.lock().unwrap_or_else(|error| error.into_inner()) == now || READING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let read = image::ImageReader::open(&path).and_then(|file| file.with_guessed_format()).ok().and_then(|file| file.decode().ok());
        *SMALL.lock().unwrap_or_else(|error| error.into_inner()) = read.map(|picture| std::sync::Arc::new(picture.thumbnail_exact(64, 36).to_rgb8()));
        *KNOWN.lock().unwrap_or_else(|error| error.into_inner()) = now;
        READING.store(false, Ordering::Release);
    });
}
fn wallpaper_path() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SystemParametersInfoW};
    let mut name = [0_u16; 520];
    // SAFETY: a writable buffer of the given length.
    if unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, name.len() as u32, name.as_mut_ptr().cast(), 0) } == 0 {
        return None;
    }
    let end = name.iter().position(|unit| *unit == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&name[..end]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color, b: Color) -> f32 {
        let light = |color: Color| {
            let line = |value: u8| { let value = f32::from(value) / 255.; if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) } };
            0.2126 * line(color.red()) + 0.7152 * line(color.green()) + 0.0722 * line(color.blue())
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Words are readable on every surface: on its ground, on a tile, and on the button that is on.
    #[test]
    fn words_are_readable_on_every_surface() {
        for (surface, _) in SURFACES.iter().filter(|(surface, _)| *surface != "black") {
            for dark in [true, false] {
                for provider in ["claude", "codex"] {
                    for (own, _) in OWN {
                        for accent in ["yellow", "terracotta", "blue", "green", "violet", "black"] {
                            let settings = Settings { notch_surface: (*surface).into(), notch_own: (*own).into(), notch_accent: accent.into(), ..Default::default() };
                            let skin = skin(&settings, dark, provider);
                            // See-through at its default, over a page of the other brightness: the worst case.
                            let behind = if dark { rgb(0xffffff) } else { rgb(0) };
                            for ground in [skin.from, skin.to] {
                                let ground = over(ground, behind);
                                let what = format!("{surface} dark {dark} {provider} {own} {accent}");
                                assert!(contrast(skin.ink, ground) >= 4.5, "ink on {what}: {}", contrast(skin.ink, ground));
                                assert!(contrast(skin.ink2, ground) >= 4.5, "quiet ink on {what}: {}", contrast(skin.ink2, ground));
                                // Status words, on what is behind most of the time: a page of the same brightness.
                                let usual = over(if ground == over(skin.from, behind) { skin.from } else { skin.to }, if dark { rgb(0) } else { rgb(0xffffff) });
                                if *surface == "ember" || skin.see_through {
                                    for (name, color) in [("ok", skin.ok), ("warn", skin.warn), ("bad", skin.bad)] {
                                        assert!(contrast(color, usual) >= 4.5, "{name} on {what}: {}", contrast(color, usual));
                                    }
                                }
                                let tile = over(skin.tile, ground);
                                assert!(contrast(skin.ink, tile) >= 4.5, "ink on a tile of {what}: {}", contrast(skin.ink, tile));
                            }
                            assert!(contrast(skin.accent, skin.accent_ink) >= 3., "button of {surface} dark {dark} {accent}: {}", contrast(skin.accent, skin.accent_ink));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn colors_mix_as_in_the_mockup() {
        // color-mix(in oklab, #d97757 30%, #0d0d0e), as a browser draws it.
        let mixed = mix(rgb(0xd97757), 0.3, rgb(0x0d0d0e));
        assert!(mixed.red() > mixed.green() && mixed.green() > mixed.blue(), "{mixed:?}");
        assert_eq!(mix(rgb(0x336699), 1., rgb(0)), rgb(0x336699));
        assert_eq!(over(rgba(0xffffff80), rgb(0)).red(), 128);
    }
}
