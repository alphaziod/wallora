//! The wallpaper's colour as GNOME's accent colour, like Wallpaper Engine's option that colours
//! Windows after the wallpaper.
//!
//! The colour is the wallpaper's « Couleur du thème » (`general.properties.schemecolor` of its
//! `project.json`, with the user's value when it changed it). GNOME has nine accent colours:
//! the closest one is taken. GNOME's own accent is saved the first time and given back when
//! the wallpaper stops. Off in the settings (`accentfromwallpaper`), nothing is touched.

use serde_json::Value;
use std::path::{Path, PathBuf};
use crate::i18n::trf;
use wallora_desktop::gnome;

/// The settings key of the switch; on when it is not there.
pub const KEY: &str = "accentfromwallpaper";

/// Whether the switch is on.
pub fn enabled() -> bool {
    crate::settings::load().get(KEY).and_then(Value::as_bool).unwrap_or(true)
}

/// Where GNOME's own accent is kept while a wallpaper colours it.
fn saved_path() -> Option<PathBuf> {
    wallora_desktop::Settings::path().map(|p| p.with_file_name("gnome-accent-before"))
}

/// The wallpaper's theme colour (0 to 1), when it has one: the user's value, else the
/// wallpaper's own.
pub fn scheme_color(dir: &Path, id: &str) -> Option<[f32; 3]> {
    let user = wallora_library::load_user_values(id).get("schemecolor").cloned();
    let own = || {
        let project: Value = serde_json::from_slice(&std::fs::read(dir.join("project.json")).ok()?).ok()?;
        project["general"]["properties"]["schemecolor"]["value"].as_str().map(str::to_owned)
    };
    // The user's own choice is taken as it is, black included.
    if let Some(chosen) = user.and_then(|v| v.as_str().and_then(parse)) {
        return Some(chosen);
    }
    // Most authors leave the colour at its default, black: the desktop would turn black. The
    // wallpaper's own colour is then read from its preview.
    match own().as_deref().and_then(parse) {
        Some(c) if c != [0.0, 0.0, 0.0] => Some(c),
        // No colour in the preview either: GNOME keeps its own (never a black desktop).
        _ => preview_color(dir),
    }
}

/// The most present vivid colour of the wallpaper's preview: the hue that most vivid pixels
/// share, averaged over them. None when the picture has hardly any colour (grey, black).
fn preview_color(dir: &Path) -> Option<[f32; 3]> {
    // Read as the library reads it: the preview is a file of the wallpaper's own folder.
    let path = wallora_library::read_wallpaper(dir, wallora_library::Source::Local)?.preview?;
    let picture = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 64, 64, true).ok()?;
    let (channels, stride) = (picture.n_channels() as usize, picture.rowstride() as usize);
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let bytes = picture.read_pixel_bytes();
    let pixels = (0..h).flat_map(|y| (0..w).map(move |x| y * stride + x * channels));
    vivid_color(pixels.filter_map(|at| bytes.get(at..at + 3)).map(|p| [p[0], p[1], p[2]].map(|v| v as f32 / 255.0)))
}

const HUE_BINS: usize = 24;

fn vivid_color(pixels: impl Iterator<Item = [f32; 3]>) -> Option<[f32; 3]> {
    let mut bins = [(0.0f32, [0.0f32; 3]); HUE_BINS];
    let mut count = 0usize;
    for [r, g, b] in pixels {
        count += 1;
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let (s, v) = (if max > 0.0 { (max - min) / max } else { 0.0 }, max);
        if s < 0.15 || v < 0.2 {
            continue;
        }
        let d = max - min;
        let hue = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 } * 60.0;
        let bin = &mut bins[((hue / 360.0 * HUE_BINS as f32) as usize).min(HUE_BINS - 1)];
        // Squared: the vivid pixels make the colour, the dull ones hardly count.
        let weight = (s * v) * (s * v);
        bin.0 += weight;
        bin.1 = [bin.1[0] + r * weight, bin.1[1] + g * weight, bin.1[2] + b * weight];
    }
    let (weight, sum) = bins.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    // Measured on 23 previews of the corpus left in black by their authors: under this, the
    // picture is grey or black (Doki Doki's credits, Sadako) and has no colour of its own.
    (count > 0 && weight > 0.003 * count as f32).then(|| sum.map(|c| c / weight))
}

/// "r g b", each from 0 to 1 (a value above 1 is taken as 0 to 255).
fn parse(text: &str) -> Option<[f32; 3]> {
    let v: Vec<f32> = text.split_whitespace().filter_map(|x| x.parse().ok()).filter(|x: &f32| x.is_finite()).collect();
    let [r, g, b] = <[f32; 3]>::try_from(v.get(..3)?).ok()?;
    let scale = if r > 1.0 || g > 1.0 || b > 1.0 { 255.0 } else { 1.0 };
    Some([r / scale, g / scale, b / scale].map(|x| x.clamp(0.0, 1.0)))
}

/// The wallpaper's exact colour, `#rrggbb`.
pub fn hex([r, g, b]: [f32; 3]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

/// The text colour on the accent: black on a light one, white on a dark one.
pub fn fg_for([r, g, b]: [f32; 3]) -> &'static str {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let luminance = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    if luminance > 0.4 { "#000000" } else { "#ffffff" }
}

/// The file the exact colour is kept in while a wallpaper colours the desktop: Wallora's own
/// window reads it when it opens.
pub fn current_path() -> Option<PathBuf> {
    wallora_desktop::Settings::path().map(|p| p.with_file_name("accent-color"))
}

/// The exact colour the desktop has from the wallpaper now, if any.
pub fn current() -> Option<String> {
    let text = std::fs::read_to_string(current_path()?).ok()?;
    let text = text.trim();
    (text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_owned())
}

thread_local! {
    /// Wallora's own window: the wallpaper's exact colour as its accent, at once.
    static APP_STYLE: gtk::CssProvider = gtk::CssProvider::new();
}

/// The style that gives a libadwaita window `color` as its accent.
fn accent_style(color: &str, fg: &str) -> String {
    // The accent as text is libadwaita's own: the colour, made readable on the background.
    format!(
        "@define-color accent_bg_color {color};\n@define-color accent_fg_color {fg};\n@define-color accent_color {color};\n:root {{ --accent-bg-color: {color}; --accent-fg-color: {fg}; --accent-color: oklab(from var(--accent-bg-color) var(--standalone-color-oklab)); }}\n"
    )
}

/// Wallora's window takes the colour the desktop has from the wallpaper (none: its own).
/// Main thread.
pub fn paint_app() {
    let css = current()
        .map(|c| {
            let rgb = [1, 3, 5].map(|i| u8::from_str_radix(&c[i..i + 2], 16).unwrap_or(0) as f32 / 255.0);
            accent_style(&c, fg_for(rgb))
        })
        .unwrap_or_default();
    APP_STYLE.with(|p| p.load_from_string(&css));
}

/// Puts the accent style on Wallora's window, above the user's own GTK style. Main thread.
pub fn install_app(display: &gtk::gdk::Display) {
    APP_STYLE.with(|p| gtk::style_context_add_provider_for_display(display, p, gtk::STYLE_PROVIDER_PRIORITY_USER + 1));
    paint_app();
}

/// The GTK style files the desktop's GTK 4 programs read (libadwaita's accent among them):
/// the session's (GNOME's `XDG_CONFIG_HOME`) and the user's own (`$XDG_CONFIG_HOME`, else
/// `~/.config`), which differ when a session keeps its settings apart: the programs started
/// from it may read either. Each one is written once.
fn gtk_css() -> Vec<PathBuf> {
    let own = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let own = own.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let mut paths: Vec<PathBuf> = Vec::new();
    for dir in [crate::autostart::desktop_config_home(), own].into_iter().flatten() {
        let path = dir.join("gtk-4.0/gtk.css");
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

const GTK_BEGIN: &str = "/* wallora: couleur du fond (ajoutée par Wallora, retirée à l'arrêt) */";
const GTK_END: &str = "/* wallora: fin */";

/// The user's GTK style with Wallora's block in it (`color`: `#rrggbb`), or without it (None).
/// The rest of the file is kept as it is.
fn with_gtk_block(text: &str, color: Option<(&str, &str)>) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim() == GTK_BEGIN {
            inside = true;
            continue;
        }
        if inside {
            inside = line.trim() != GTK_END;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if let Some((bg, fg)) = color {
        out.push_str(&format!("{GTK_BEGIN}\n{}{GTK_END}\n", accent_style(bg, fg)));
    }
    out
}

/// Writes Wallora's block into the desktop's GTK style, or takes it out. A file that held
/// only the block is removed.
fn set_gtk(color: Option<(&str, &str)>) {
    for path in gtk_css() {
        set_gtk_in(&path, color);
    }
}

/// Writes Wallora's block into one GTK style file, or takes it out. The block goes last: it
/// comes after what the file imports (a generated theme's colours), and wins over it.
fn set_gtk_in(path: &Path, color: Option<(&str, &str)>) {
    let before = std::fs::read_to_string(path).unwrap_or_default();
    let after = with_gtk_block(&before, color);
    if after == before {
        return;
    }
    let result = if after.trim().is_empty() {
        std::fs::remove_file(path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
    } else {
        std::fs::create_dir_all(path.parent().unwrap_or(path)).and_then(|_| crate::atomic::write_atomic(path, after.as_bytes()))
    };
    if let Err(e) = result {
        eprintln!("GTK accent not written ({}): {e}", path.display());
    }
}

/// Gives the desktop the wallpaper's colour: the exact one to GNOME Shell's interface (through
/// the extension), to the GTK 4 programs (their style file: seen when they start again) and to
/// Wallora's own window; and GNOME's closest accent of its nine to everything else. Blocking
/// (it runs `gsettings` and `busctl`): call it off the main thread. Says what it did, for the
/// bottom bar.
pub fn follow(dir: &Path, id: &str) -> Option<String> {
    if !enabled() {
        return None;
    }
    // A wallpaper without a colour of its own: the desktop gets its own back, not the colour
    // of the wallpaper before.
    let Some(rgb) = scheme_color(dir, id) else {
        restore();
        return None;
    };
    let (color, fg) = (hex(rgb), fg_for(rgb));
    if let Some(p) = current_path() {
        let _ = crate::atomic::write_atomic(&p, color.as_bytes());
    }
    set_gtk(Some((&color, fg)));
    // GNOME's folder icons are blue whatever the accent: they get the colour too.
    crate::folders::follow(rgb);
    let bus = gnome::bus();
    let shell = bus.as_deref().is_some_and(|b| gnome::set_shell_accent(b, &color));
    // The programs that know GNOME's nine colours only get the closest one.
    if let Some(bus) = &bus {
        let root = gnome::shell_root();
        if let Some(now) = gnome::accent(&root) {
            // GNOME's own accent is kept once: the next wallpapers do not overwrite it.
            if let Some(p) = saved_path()
                && !p.exists()
            {
                let _ = crate::atomic::write_atomic(&p, now.as_bytes());
            }
            let wanted = gnome::nearest_accent(rgb);
            if now != wanted {
                gnome::set_accent(&root, bus, wanted);
            }
        }
    }
    Some(if shell {
        trf("Couleur du fond {0} sur GNOME et Wallora", &[&color])
    } else {
        trf("Couleur du fond {0} sur Wallora (GNOME l'aura après une reconnexion)", &[&color])
    })
}

/// Gives the desktop its own colours back (the wallpaper stopped, or the switch was turned off).
pub fn restore() {
    if let Some(p) = current_path() {
        let _ = std::fs::remove_file(p);
    }
    set_gtk(None);
    crate::folders::restore();
    let bus = gnome::bus();
    if let Some(b) = &bus {
        gnome::set_shell_accent(b, "");
    }
    let Some(p) = saved_path() else { return };
    let Ok(name) = std::fs::read_to_string(&p) else { return };
    if let Some(bus) = bus
        && gnome::set_accent(&gnome::shell_root(), &bus, name.trim())
    {
        let _ = std::fs::remove_file(&p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_gives_its_most_present_vivid_colour() {
        let pink = [0.88, 0.1, 0.54];
        let grey = [0.5, 0.5, 0.5];
        let blue = [0.2, 0.4, 0.9];
        // Grey everywhere (not counted), much pink, a little blue: pink.
        let picture = std::iter::repeat_n(grey, 500).chain(std::iter::repeat_n(pink, 300)).chain(std::iter::repeat_n(blue, 100));
        let c = vivid_color(picture).unwrap();
        assert!((c[0] - pink[0]).abs() < 1e-4 && (c[2] - pink[2]).abs() < 1e-4, "{c:?}");
        // A grey picture has no colour of its own.
        assert_eq!(vivid_color(std::iter::repeat_n(grey, 900)), None);
    }

    #[test]
    fn the_exact_colour_and_its_text_colour() {
        assert_eq!(hex([0.13333, 0.09412, 0.20784]), "#221835");
        assert_eq!(fg_for([0.13333, 0.09412, 0.20784]), "#ffffff");
        assert_eq!(fg_for([0.96, 0.83, 0.18]), "#000000");
    }

    #[test]
    fn the_gtk_block_comes_and_goes_and_leaves_the_rest_alone() {
        let mine = "window { margin: 2px; }\n";
        let with = with_gtk_block(mine, Some(("#221835", "#ffffff")));
        assert!(with.starts_with(mine));
        assert!(with.contains(":root { --accent-bg-color: #221835; --accent-fg-color: #ffffff;"));
        // Another colour replaces the block, it does not add one.
        let again = with_gtk_block(&with, Some(("#112233", "#ffffff")));
        assert_eq!(again.matches(GTK_BEGIN).count(), 1);
        assert!(again.contains("#112233") && !again.contains("#221835"));
        // Taken out: the file is as it was.
        assert_eq!(with_gtk_block(&again, None), mine);
        assert_eq!(with_gtk_block("", None), "");
    }

    #[test]
    fn a_theme_colour_is_read_as_wallpaper_engine_writes_it() {
        assert_eq!(parse("0.5 0.25 1"), Some([0.5, 0.25, 1.0]));
        assert_eq!(parse("255 128 0"), Some([1.0, 128.0 / 255.0, 0.0]));
        assert_eq!(parse("0 0"), None);
        assert_eq!(parse("rouge"), None);
        assert_eq!(parse("NaN 0 0"), None);
    }

    #[test]
    fn the_user_value_comes_before_the_wallpapers_own() {
        let dir = std::env::temp_dir().join(format!("wallora-accent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), r#"{"general":{"properties":{"schemecolor":{"type":"color","value":"1 0 0"}}}}"#).unwrap();
        // No saved values for this id: the wallpaper's own colour.
        assert_eq!(scheme_color(&dir, "wallora-accent-test-no-such-id"), Some([1.0, 0.0, 0.0]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
