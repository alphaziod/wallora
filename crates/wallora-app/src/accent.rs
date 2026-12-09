//! The wallpaper's colour as GNOME's accent colour, like Wallpaper Engine's option that colours
//! Windows after the wallpaper.
//!
//! The colour is the wallpaper's « Couleur du thème » (`general.properties.schemecolor` of its
//! `project.json`, with the user's value when it changed it). GNOME has nine accent colours:
//! the closest one is taken. GNOME's own accent is saved the first time and given back when
//! the wallpaper stops. Off in the settings (`accentfromwallpaper`), nothing is touched.

use serde_json::Value;
use std::path::{Path, PathBuf};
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
    let text = user.and_then(|v| v.as_str().map(str::to_owned)).or_else(own)?;
    parse(&text)
}

/// "r g b", each from 0 to 1 (a value above 1 is taken as 0 to 255).
fn parse(text: &str) -> Option<[f32; 3]> {
    let v: Vec<f32> = text.split_whitespace().filter_map(|x| x.parse().ok()).filter(|x: &f32| x.is_finite()).collect();
    let [r, g, b] = <[f32; 3]>::try_from(v.get(..3)?).ok()?;
    let scale = if r > 1.0 || g > 1.0 || b > 1.0 { 255.0 } else { 1.0 };
    Some([r / scale, g / scale, b / scale].map(|x| x.clamp(0.0, 1.0)))
}

/// Gives GNOME the accent closest to the wallpaper's colour. Blocking (it runs `gsettings`):
/// call it off the main thread. Says what it did, for the bottom bar.
pub fn follow(dir: &Path, id: &str) -> Option<String> {
    if !enabled() {
        return None;
    }
    let rgb = scheme_color(dir, id)?;
    let (bus, root) = (gnome::bus()?, gnome::shell_root());
    let now = gnome::accent(&root)?;
    let wanted = gnome::nearest_accent(rgb);
    // GNOME's own accent is kept once: the next wallpapers do not overwrite it.
    if let Some(p) = saved_path()
        && !p.exists()
    {
        let _ = crate::atomic::write_atomic(&p, now.as_bytes());
    }
    if now == wanted {
        return None;
    }
    gnome::set_accent(&root, &bus, wanted).then(|| format!("Couleur d'accent de GNOME : {}", label(wanted)))
}

/// Gives GNOME its own accent back (the wallpaper stopped, or the switch was turned off).
pub fn restore() {
    let Some(p) = saved_path() else { return };
    let Ok(name) = std::fs::read_to_string(&p) else { return };
    if let Some(bus) = gnome::bus()
        && gnome::set_accent(&gnome::shell_root(), &bus, name.trim())
    {
        let _ = std::fs::remove_file(&p);
    }
}

/// The name of an accent colour, as GNOME's settings show it.
fn label(name: &str) -> &'static str {
    match name {
        "blue" => "bleu",
        "teal" => "turquoise",
        "green" => "vert",
        "yellow" => "jaune",
        "orange" => "orange",
        "red" => "rouge",
        "pink" => "rose",
        "purple" => "violet",
        _ => "ardoise",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
