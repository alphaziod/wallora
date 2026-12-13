//! Wallora's own « X-ray radius » setting: the size of the circle an X-ray effect (Wallpaper
//! Engine's `effects/xray`) shows its second picture in, under the cursor, scaled from what the
//! wallpaper's author chose.

use crate::{Scene, UserValues};
use serde_json::Value as Json;
use std::path::Path;

/// The key of the setting among a wallpaper's saved values (a name no wallpaper property can
/// have: they are written without dots). A factor: 1 = the author's own radius.
pub const XRAY_SIZE_KEY: &str = "wallora.xraysize";

/// The factor's range in the app.
pub const XRAY_SIZE_MIN: f64 = 0.25;
pub const XRAY_SIZE_MAX: f64 = 3.0;

/// The radius the X-ray shader takes when the wallpaper gives none (`size` of `xray.vert`).
const ENGINE_DEFAULT_SIZE: f64 = 0.2;

/// Whether `file` (an effect's `effects/<name>/effect.json`) is the X-ray effect.
pub fn is_xray(file: &str) -> bool {
    file.replace('\\', "/").trim_start_matches('/').eq_ignore_ascii_case("effects/xray/effect.json")
}

/// The user's factor (1 when unset or not a number in range).
pub fn factor(user: &UserValues) -> f64 {
    user.get(XRAY_SIZE_KEY).and_then(Json::as_f64).filter(|f| f.is_finite() && *f > 0.0).map_or(1.0, |f| f.clamp(XRAY_SIZE_MIN, XRAY_SIZE_MAX))
}

/// The X-ray pass's `size` once the user's factor is applied (`size`: the wallpaper's value,
/// None when it gives none).
pub fn scaled_size(size: Option<&Json>, user: &UserValues) -> Option<Json> {
    let f = factor(user);
    if f == 1.0 {
        return None;
    }
    let base = size.and_then(Json::as_f64).unwrap_or(ENGINE_DEFAULT_SIZE);
    serde_json::Number::from_f64(base * f).map(Json::Number)
}

/// Whether the scene has an X-ray effect.
pub fn scene_has_xray(scene: &Scene) -> bool {
    scene.objects.iter().any(|o| o.effects.iter().any(|e| is_xray(&e.file)))
}

/// Whether the wallpaper in `dir` has an X-ray effect (its scene, in the folder or in
/// `scene.pkg`).
pub fn has_xray(dir: &Path) -> bool {
    crate::sound::scene_in(dir).is_some_and(|s| scene_has_xray(&s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factor_scales_the_authors_radius() {
        let mut user = UserValues::new();
        assert_eq!(scaled_size(Some(&Json::from(0.5)), &user), None, "unset: the author's own");
        user.insert(XRAY_SIZE_KEY.into(), Json::from(0.5));
        assert_eq!(scaled_size(Some(&Json::from(0.5)), &user), Some(Json::from(0.25)));
        // No size in the wallpaper: the shader's default.
        assert_eq!(scaled_size(None, &user), Some(Json::from(0.1)));
        // Out of range: clamped.
        user.insert(XRAY_SIZE_KEY.into(), Json::from(100.0));
        assert_eq!(scaled_size(Some(&Json::from(0.1)), &user).and_then(|v| v.as_f64()).map(|v| (v * 1e6).round()), Some(300000.0));
    }

    #[test]
    fn the_xray_effect_is_known_by_its_file() {
        assert!(is_xray("effects/xray/effect.json"));
        assert!(is_xray("effects\\xray\\effect.json"));
        assert!(!is_xray("effects/xraymask/effect.json"));
        assert!(!is_xray("effects/blur/effect.json"));
    }
}
