//! Named local playback profiles. Only playback keys are restored, never account or library settings.
use crate::{atomic, hotkeys::{self, Action}, i18n::{tr, trf}, launch, rotation, switching};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const KEYS: &[&str] = &[
    "preset", "fps", "renderscale", "msaa", "resolution", "renderer", "postprocessing", "reflection",
    "soundvolume", "soundmuted", "gamescreen", "playbackfocus", "playbackmaximized", "playbackfullscreen",
    "playbacksleep", "playbackonbattery", "playbackaudio",
];

#[derive(Serialize, Deserialize)]
struct Profile {
    wallpaper: PathBuf,
    screens: Map<String, Value>,
    playback: Map<String, Value>,
    rotations: BTreeMap<String, rotation::Rotation>,
    rules: switching::Rules,
}

fn path(action: Action) -> PathBuf {
    wallora_library::config_dir().join("profiles").join(format!("{}.json", action.key()))
}

fn current(name: &str, fallback: Value) -> Result<Value, String> {
    match fs::read(wallora_library::config_dir().join(name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(fallback),
        Err(e) => Err(e.to_string()),
        Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
    }
}

fn invalid() -> String {
    tr("Profil ou configuration illisible. Aucun changement appliqué.")
}

fn check_mode() -> Result<(), String> {
    if hotkeys::any_presentable() {
        return Err(tr("Désactive d’abord le mode présentable sur les écrans concernés."));
    }
    Ok(())
}

pub fn save(action: Action) -> Result<String, String> {
    let result = save_logged(action);
    match &result {
        Ok(said) => crate::journal::info(format!("profile {} saved: {said}", action.key())),
        Err(e) => crate::journal::error(format!("profile {} not saved: {e}", action.key())),
    }
    result
}

fn save_logged(action: Action) -> Result<String, String> {
    let _guard = rotation::settings_lock()?;
    check_mode()?;
    let wallpaper = launch::last().ok_or_else(|| tr("Applique un fond avant d’enregistrer le profil."))?;
    let mut playback = current("config.json", serde_json::json!({}))?;
    let playback = playback.as_object_mut().ok_or_else(invalid)?;
    playback.retain(|key, _| KEYS.contains(&key.as_str()));
    let screens = current("screens.json", serde_json::json!({"screens":{}}))?;
    let screens = screens["screens"].as_object().ok_or_else(invalid)?.clone();
    let collections = current("collections.json", serde_json::json!([]))?;
    let mut rotations = BTreeMap::new();
    for entry in collections.as_array().ok_or_else(invalid)? {
        if let Some(value) = entry.get("rotation") {
            let rotation: rotation::Rotation = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
            if !rotation.screens.is_empty() {
                rotations.insert(entry["name"].as_str().ok_or_else(invalid)?.to_owned(), rotation);
            }
        }
    }
    let favorites = crate::collections::favorites_collection().rotation;
    if !favorites.screens.is_empty() {
        rotations.insert(crate::collections::FAVORITES.to_owned(), favorites);
    }
    let profile = Profile { wallpaper, screens, playback: playback.clone(), rotations, rules: switching::load()? };
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?;
    atomic::write_atomic(&path(action), &bytes).map_err(|e| e.to_string())?;
    Ok(trf("Profil enregistré : {0}", &[&action.label()]))
}

/// Called under the same lock as rotation and screen shortcuts. Prepare all files before
/// the first write and keep exact originals until the new player reports its first frame.
pub fn restore(action: Action, apply: impl FnOnce(&Path) -> Result<String, String>) -> Result<String, String> {
    check_mode()?;
    let bytes = fs::read(path(action)).map_err(|_| tr("Enregistre ce profil avant de l’utiliser."))?;
    let mut profile: Profile = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let content = crate::settings::Content::load();
    let valid = |p: &Path| p.is_absolute() && p.join("project.json").is_file() && content.allows_path(p);
    if !valid(&profile.wallpaper)
        || profile.screens.values().filter_map(|s| s.get("wallpaper")).any(|w| !w.as_str().is_some_and(|p| valid(Path::new(p))))
        || profile.rules.values().any(|r| !valid(&r.first) || !valid(&r.second))
    {
        return Err(tr("Un fond du profil est introuvable."));
    }
    let mut config = current("config.json", serde_json::json!({}))?;
    let settings = config.as_object_mut().ok_or_else(invalid)?;
    for &key in KEYS {
        if let Some(value) = profile.playback.remove(key) {
            settings.insert(key.into(), value);
        } else {
            settings.remove(key);
        }
    }
    let mut screens = current("screens.json", serde_json::json!({}))?;
    screens.as_object_mut().ok_or_else(invalid)?.insert("screens".into(), Value::Object(profile.screens));
    let favorites = match profile.rotations.remove(crate::collections::FAVORITES) {
        Some(rotation) => rotation,
        None => rotation::Rotation { screens: Vec::new(), ..crate::collections::favorites_collection().rotation },
    };
    let mut collections = current("collections.json", serde_json::json!([]))?;
    for entry in collections.as_array_mut().ok_or_else(invalid)? {
        let name = entry["name"].as_str().ok_or_else(invalid)?;
        if let Some(rotation) = profile.rotations.remove(name) {
            entry["rotation"] = serde_json::json!(rotation);
        } else if let Some(rotation) = entry.get_mut("rotation") {
            rotation.as_object_mut().ok_or_else(invalid)?.insert("screens".into(), serde_json::json!([]));
        }
    }
    if !profile.rotations.is_empty() {
        return Err(tr("Une collection du profil est introuvable."));
    }
    let base = wallora_library::config_dir();
    let mut files = Vec::new();
    for (name, value) in [("config.json", config), ("collections.json", collections), ("favorites-rotation.json", serde_json::json!(favorites)), ("switching.json", serde_json::json!(profile.rules)), ("screens.json", screens)] {
        let path = base.join(name);
        let before = match fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        files.push((path, before, serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?));
    }
    let mut written = 0;
    let result = files.iter().try_for_each(|(file, _, data)| {
        atomic::write_atomic(file, data).map_err(|e| e.to_string())?;
        written += 1;
        Ok(())
    }).and_then(|_| apply(&profile.wallpaper));
    if let Err(mut error) = result {
        for (file, before, _) in files[..written].iter().rev() {
            let undo = match before {
                Some(bytes) => atomic::write_atomic(file, bytes),
                None => fs::remove_file(file),
            };
            if let Err(e) = undo {
                error.push_str(&format!("\n{} — {e}", file.display()));
            }
        }
        return Err(error);
    }
    Ok(trf("Profil appliqué : {0}", &[&action.label()]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::Action;

    #[test]
    fn profile_changes_playback_and_screens_together_and_rolls_back() {
        let root = std::env::temp_dir().join(format!("wallora-profiles-{}", std::process::id()));
        if std::env::var_os("WALLORA_PROFILE_TEST").is_none() {
            fs::create_dir(&root).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "profiles::tests::profile_changes_playback_and_screens_together_and_rolls_back"])
                .env_clear().env("WALLORA_PROFILE_TEST", "1").env("PATH", &root).env("HOME", &root)
                .env("XDG_CONFIG_HOME", root.join("config")).env("XDG_DATA_HOME", root.join("data")).env("XDG_STATE_HOME", root.join("state")).status().unwrap();
            fs::remove_dir_all(root).unwrap();
            assert!(status.success());
            return;
        }
        let base = wallora_library::config_dir();
        assert!(base.starts_with(std::env::temp_dir()));
        let one = base.join("one");
        let two = base.join("two");
        for dir in [&one, &two] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("project.json"), r#"{"type":"video"}"#).unwrap();
        }
        let config = base.join("config.json");
        let screens = base.join("screens.json");
        fs::write(base.join("wallpaper"), one.to_str().unwrap()).unwrap();
        fs::write(&config, r#"{"fps":24,"language":"fr","soundmuted":true,"private":"old"}"#).unwrap();
        fs::write(&screens, serde_json::json!({"screens":{"DP-1":{"wallpaper":two}}}).to_string()).unwrap();
        let collections = base.join("collections.json");
        fs::write(&collections, r#"[{"name":"A","ids":["one"],"rotation":{"screens":["DP-1"],"minutes":25}}]"#).unwrap();
        save(Action::Work).unwrap();
        fs::write(&collections, r#"[{"name":"A","ids":["one","two"]}]"#).unwrap();
        let data = fs::read_to_string(path(Action::Work)).unwrap();
        assert!(!data.contains("private") && !data.contains("language"));
        fs::write(&config, r#"{"fps":60,"language":"en","private":"new","resolution":"half"}"#).unwrap();
        fs::write(&screens, r#"{"screens":{},"framings":{"/sample":{"portrait":{"x":0.2}}}}"#).unwrap();
        let original = [fs::read(&config).unwrap(), fs::read(&screens).unwrap()];
        let result = restore(Action::Work, |_| Err("failure".to_owned()));
        assert!(result.is_err());
        assert_eq!([fs::read(&config).unwrap(), fs::read(&screens).unwrap()], original);
        assert!(!base.join("switching.json").exists());
        assert_eq!(fs::read_to_string(&collections).unwrap(), r#"[{"name":"A","ids":["one","two"]}]"#);
        restore(Action::Work, |dir| {
            assert_eq!(dir, one);
            assert_eq!(wallora_desktop::assign::Setups::load().wallpaper("DP-1", dir), two);
            let current = crate::settings::load();
            assert_eq!(current["fps"], 24);
            assert_eq!(current["language"], "en");
            assert_eq!(current["private"], "new");
            assert_eq!(current["soundmuted"], true);
            assert!(!current.contains_key("resolution"));
            let c = crate::collections::load().remove(0);
            assert_eq!(c.ids, ["one", "two"]);
            assert_eq!(c.rotation.minutes, 25);
            assert_eq!(c.rotation.screens, ["DP-1"]);
            Ok(String::new())
        }).unwrap();
        assert!(fs::read_to_string(&screens).unwrap().contains("/sample"));
        fs::remove_file(two.join("project.json")).unwrap();
        assert!(restore(Action::Work, |_| panic!("missing wallpaper must be rejected before launch")).is_err());
        for action in [Action::Work, Action::Game, Action::Night] {
            assert_eq!(Action::from_key(action.key()), Some(action));
        }
    }
}
