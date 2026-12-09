//! The folders in the wallpaper's colour: GNOME's folder icons (Adwaita's places) are blue
//! whatever the accent. A small icon theme is made with them in the wallpaper's colour, on top
//! of the icon theme in use (it inherits everything else), and GNOME is given it while the
//! wallpaper colours the desktop. GNOME's own icon theme is given back when it stops.
//!
//! The theme lives in `~/.icons`, which GNOME Shell and every GTK program search whatever
//! their `XDG_DATA_HOME`. Two names in turn (`-a`, `-b`): a theme whose name does not change
//! is not read again by the programs already open.

use std::path::{Path, PathBuf};
use wallora_desktop::gnome;

const NAME: &str = "Wallora-Accent";

/// The blue of Adwaita's folders that every other one is measured against: the folder's body.
const REFERENCE: [u8; 3] = [0x62, 0xa0, 0xea];

/// The folder of the user's own icon themes.
fn icons_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".icons"))
}

/// Where GNOME's own icon theme is kept while a wallpaper colours the folders.
fn saved_path() -> Option<PathBuf> {
    wallora_desktop::Settings::path().map(|p| p.with_file_name("gnome-icons-before"))
}

fn hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f32::EPSILON {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    [h, s.clamp(0.0, 1.0), l]
}

fn rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

fn unit(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

/// One of Adwaita's folder colours, in the wallpaper's colour: the hue of the wallpaper, the
/// saturation and the lightness moved as far from the wallpaper's as the folder colour is from
/// the folder's body. The body itself becomes the wallpaper's exact colour.
fn recolour(blue: [u8; 3], target: [f32; 3]) -> [u8; 3] {
    let ([_, rs, rl], [_, bs, bl], [th, ts, tl]) = (hsl(unit(REFERENCE)), hsl(unit(blue)), hsl(target));
    let s = if rs > 0.0 { ts * bs / rs } else { ts };
    let l = tl + (bl - rl);
    rgb([th, s.clamp(0.0, 1.0), l.clamp(0.02, 0.98)]).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// An Adwaita folder icon with its blues in the wallpaper's colour. None when it has none of
/// Adwaita's folder blue (not a folder).
fn recoloured_svg(svg: &str, target: [f32; 3]) -> Option<String> {
    let body = format!("#{:02x}{:02x}{:02x}", REFERENCE[0], REFERENCE[1], REFERENCE[2]);
    if !svg.to_ascii_lowercase().contains(&body) {
        return None;
    }
    let mut out = String::with_capacity(svg.len());
    let bytes = svg.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 7).filter(|h| bytes[i] == b'#' && h.iter().all(u8::is_ascii_hexdigit));
        let ends = bytes.get(i + 7).is_none_or(|b| !b.is_ascii_hexdigit());
        if let (Some(h), true) = (hex, ends) {
            let h = std::str::from_utf8(h).unwrap_or("000000");
            let c = [0, 2, 4].map(|k| u8::from_str_radix(&h[k..k + 2], 16).unwrap_or(0));
            // Only the blues are Adwaita's folder colours; greys and whites stay.
            let [hue, sat, _] = hsl(unit(c));
            let new = if (190.0..=235.0).contains(&hue) && sat > 0.25 { recolour(c, target) } else { c };
            out.push_str(&format!("#{:02x}{:02x}{:02x}", new[0], new[1], new[2]));
            i += 7;
        } else {
            let ch = svg[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Some(out)
}

/// Adwaita's folder icons, where the shell sees them (it may run in a container) or here.
fn adwaita_places() -> Option<PathBuf> {
    let inside = gnome::shell_root().join("usr/share/icons/Adwaita/scalable/places");
    let here = PathBuf::from("/usr/share/icons/Adwaita/scalable/places");
    [inside, here].into_iter().find(|p| p.is_dir())
}

/// Makes the theme `name` with the folders in `target`, inheriting `base`.
fn build(dir: &Path, base: &str, target: [f32; 3]) -> std::io::Result<usize> {
    let places = adwaita_places().ok_or_else(|| std::io::Error::other("Adwaita's icons are not there"))?;
    let out = dir.join("scalable/places");
    std::fs::create_dir_all(&out)?;
    let mut made = 0;
    for entry in std::fs::read_dir(&places)?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("svg") {
            continue;
        }
        let Ok(svg) = std::fs::read_to_string(&path) else { continue };
        if let Some(new) = recoloured_svg(&svg, target) {
            std::fs::write(out.join(entry.file_name()), new)?;
            made += 1;
        }
    }
    let inherits: Vec<&str> = [base, "Adwaita", "hicolor"].into_iter().filter(|n| !n.is_empty() && !n.starts_with(NAME)).collect();
    let mut seen = Vec::new();
    let inherits: Vec<&str> = inherits.into_iter().filter(|n| if seen.contains(n) { false } else { seen.push(*n); true }).collect();
    std::fs::write(
        dir.join("index.theme"),
        format!(
            "[Icon Theme]\nName={NAME}\nComment=Folders in the wallpaper's colour (made by Wallora, removed when it stops)\nInherits={}\nHidden=true\nDirectories=scalable/places\n\n[scalable/places]\nContext=Places\nSize=128\nMinSize=8\nMaxSize=512\nType=Scalable\n",
            inherits.join(",")
        ),
    )?;
    Ok(made)
}

/// Gives GNOME folders in `target`. Blocking (it runs `gsettings`): off the main thread.
pub fn follow(target: [f32; 3]) -> bool {
    let (Some(icons), Some(bus)) = (icons_dir(), gnome::bus()) else { return false };
    let root = gnome::shell_root();
    let Some(now) = gnome::interface_string(&root, "icon-theme") else { return false };
    // GNOME's own theme is kept once: the next wallpapers do not overwrite it.
    let base = match saved_path() {
        Some(p) if now.starts_with(NAME) => std::fs::read_to_string(&p).unwrap_or_else(|_| "Adwaita".into()),
        Some(p) => {
            let _ = crate::atomic::write_atomic(&p, now.as_bytes());
            now.clone()
        }
        None => return false,
    };
    // The other name than the one in use: the programs read a theme again only by its name.
    let name = if now == format!("{NAME}-a") { format!("{NAME}-b") } else { format!("{NAME}-a") };
    let dir = icons.join(&name);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = build(&dir, base.trim(), target) {
        eprintln!("folder icons not made: {e}");
        return false;
    }
    let done = gnome::set_interface_string(&root, &bus, "icon-theme", &name);
    // The theme in use before (an older colour) is not needed any more.
    if done && now.starts_with(NAME) && now != name {
        let _ = std::fs::remove_dir_all(icons.join(&now));
    }
    done
}

/// Gives GNOME its own icon theme back, and removes the ones Wallora made.
pub fn restore() {
    let Some(p) = saved_path() else { return };
    let Ok(base) = std::fs::read_to_string(&p) else { return };
    let (Some(bus), Some(icons)) = (gnome::bus(), icons_dir()) else { return };
    if gnome::set_interface_string(&gnome::shell_root(), &bus, "icon-theme", base.trim()) {
        let _ = std::fs::remove_file(&p);
        for suffix in ["a", "b"] {
            let _ = std::fs::remove_dir_all(icons.join(format!("{NAME}-{suffix}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_body_becomes_the_exact_colour_and_the_rest_follows() {
        let pink = unit([0xe0, 0x1b, 0x8a]);
        assert_eq!(recolour(REFERENCE, pink), [0xe0, 0x1b, 0x8a]);
        // A darker blue of the folder stays darker, a lighter one lighter.
        let [_, _, dark] = hsl(unit(recolour([0x43, 0x8d, 0xe6], pink)));
        let [_, _, light] = hsl(unit(recolour([0xa4, 0xca, 0xee], pink)));
        let [_, _, body] = hsl(pink);
        assert!(dark < body && light > body, "{dark} {body} {light}");
    }

    #[test]
    fn the_theme_is_made_from_adwaitas_own_folders() {
        // Only where Adwaita is installed.
        if adwaita_places().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("wallora-folders-{}", std::process::id()));
        let made = build(&dir, "Adwaita", unit([0xe0, 0x1b, 0x8a])).unwrap();
        assert!(made >= 10, "{made} folder icons");
        let folder = std::fs::read_to_string(dir.join("scalable/places/folder.svg")).unwrap();
        assert!(folder.contains("#e01b8a") && !folder.contains("#62a0ea"), "the folder's body is in the colour");
        let index = std::fs::read_to_string(dir.join("index.theme")).unwrap();
        assert!(index.contains("Inherits=Adwaita,hicolor\n"), "{index}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_blues_of_a_folder_icon_change() {
        let svg = r##"<svg><stop stop-color="#62a0ea"/><path fill="#438de6"/><path fill="#ffffff"/><path fill="#c0d5ea"/><g id="#62a0eaff"/></svg>"##;
        let out = recoloured_svg(svg, unit([0xe0, 0x1b, 0x8a])).unwrap();
        assert!(out.contains("#e01b8a"), "{out}");
        assert!(!out.contains("#438de6") && out.contains("#ffffff"), "{out}");
        // A colour longer than six digits is not one of them.
        assert!(out.contains("#62a0eaff"), "{out}");
        assert_eq!(recoloured_svg("<svg fill=\"#ff0000\"/>", unit([1, 2, 3])), None, "not a folder");
    }
}
