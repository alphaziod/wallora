//! The sounds a scene plays: the `sound` of its objects.
//!
//! A sound object of `scene.json` carries `sound`, the files it plays, written relative to the
//! wallpaper's folder, and `volume`, either a number or a value bound to a user property
//! (`{"user": "<property>", "value": 0.5}`): the volume the user sets in the app.

use crate::{Live, Object, Scene, UserValues};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};

/// One sound of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// The id of the object that carries it.
    pub object: i64,
    /// The file, as the scene writes it: relative to the wallpaper's folder, not checked yet.
    pub path: String,
    /// The object's own volume, 0 to 1, with the user's value when it is bound to a property.
    pub volume: f32,
    /// Played again when it ends: the object's `playbackmode`, which loops unless it is `single`.
    pub looping: bool,
}

/// The sounds of a scene, in the order of its objects.
///
/// One sound per object that carries one. An object that lists several files plays the first of
/// them: the engine goes from one to the other, and which one it plays, and when, is not
/// reproduced here.
pub fn sounds(scene: &Scene, user: &UserValues) -> Vec<Sound> {
    scene
        .objects
        .iter()
        .filter_map(|o| Some(Sound { object: o.id, path: first_file(o.sound.as_ref()?)?, volume: volume(o, user), looping: looping(o) }))
        .collect()
}

/// The file of a sound inside the wallpaper's folder.
///
/// `None` when the path leaves the folder, when the file is not there, or when a link in it
/// points outside: the rule of `wallora_formats::paths::safe_join`, which every path written in
/// a wallpaper goes through. A sound path comes from the wallpaper, which is a third party.
pub fn resolve(dir: &Path, rel: &str) -> Option<PathBuf> {
    wallora_formats::paths::safe_join(dir, rel)
}

/// The first file of a `sound` value: a list of paths, or a single path written as a string.
fn first_file(sound: &Json) -> Option<String> {
    match sound {
        Json::String(s) => Some(s.clone()).filter(|s| !s.is_empty()),
        Json::Array(files) => files.iter().filter_map(Json::as_str).find(|s| !s.is_empty()).map(str::to_string),
        _ => None,
    }
}

/// Whether the sound is played again when it ends: `playbackmode` is `single` for one that is
/// not, and loops for every other value and when the object does not say.
fn looping(object: &Object) -> bool {
    object.other.get("playbackmode").and_then(Json::as_str) != Some("single")
}

/// The object's `volume`, 0 to 1; 1 when it has none, and 1 when it is not a number.
fn volume(object: &Object, user: &UserValues) -> f32 {
    let Some(written) = object.other.get("volume") else { return 1.0 };
    let live = serde_json::from_value::<Live>(written.clone()).unwrap_or_else(|_| Live::plain(written.clone()));
    live.f32(user).map_or(1.0, |v| v.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::from_slice;

    fn scene(json: &str) -> Scene {
        from_slice(json.as_bytes()).expect("a scene")
    }

    #[test]
    fn an_object_with_a_sound_gives_its_file_and_its_volume() {
        let s = scene(
            r#"{"objects":[
                {"id": 1, "name": "picture", "image": "models/a.json"},
                {"id": 438, "name": "song", "sound": ["sounds/a.mp3"], "volume": 0.5}
            ]}"#,
        );
        assert_eq!(sounds(&s, &UserValues::new()), [Sound { object: 438, path: "sounds/a.mp3".into(), volume: 0.5, looping: true }]);
        // The objects of a scene without sound are left out.
        assert!(sounds(&scene(r#"{"objects":[{"id":1,"image":"models/a.json"}]}"#), &UserValues::new()).is_empty());
    }

    #[test]
    fn the_volume_follows_the_user_property() {
        let s = scene(r#"{"objects":[{"id": 1, "sound": ["sounds/a.mp3"], "volume": {"user": "newproperty", "value": 0.7}}]}"#);
        let user: UserValues = [("newproperty".to_string(), serde_json::json!(0.25))].into_iter().collect();
        assert_eq!(sounds(&s, &user)[0].volume, 0.25, "the value the user set");
        assert_eq!(sounds(&s, &UserValues::new())[0].volume, 0.7, "without the property: the value written in the scene");
    }

    #[test]
    fn a_volume_is_a_fraction_and_defaults_to_full() {
        let one = |volume: &str| {
            let s = scene(&format!(r#"{{"objects":[{{"id": 1, "sound": ["sounds/a.mp3"], "volume": {volume}}}]}}"#));
            sounds(&s, &UserValues::new())[0].volume
        };
        assert_eq!(one("1.0"), 1.0);
        // A value as the corpus writes it: `0.60000002` is `0.6` once it is read as an f32.
        assert_eq!(one("0.60000002"), 0.6);
        assert_eq!(one(r#""0.5""#), 0.5, "a number written as text");
        assert_eq!(one("2.5"), 1.0, "never above the file's own level");
        assert_eq!(one("-1"), 0.0);
        assert_eq!(one("true"), 1.0);
        assert_eq!(one("{}"), 1.0, "not a number: the sound is not turned down");
        let s = scene(r#"{"objects":[{"id": 1, "sound": ["sounds/a.mp3"]}]}"#);
        assert_eq!(sounds(&s, &UserValues::new())[0].volume, 1.0, "no volume written");
    }

    #[test]
    fn an_object_that_lists_several_files_plays_the_first() {
        let s = scene(r#"{"objects":[{"id": 1, "sound": ["sounds/a.mp3", "sounds/b.mp3"]}]}"#);
        assert_eq!(sounds(&s, &UserValues::new()), [Sound { object: 1, path: "sounds/a.mp3".into(), volume: 1.0, looping: true }]);
        // A file written as a string, an empty list and something that is not a file at all.
        let s = scene(r#"{"objects":[{"id": 1, "sound": "sounds/a.mp3"}, {"id": 2, "sound": []}, {"id": 3, "sound": 7}]}"#);
        assert_eq!(sounds(&s, &UserValues::new()), [Sound { object: 1, path: "sounds/a.mp3".into(), volume: 1.0, looping: true }]);
    }

    #[test]
    fn a_sound_that_does_not_loop_says_so() {
        // The real objects write `playbackmode`: `loop` (or nothing) loops, `single` does not.
        let mode = |playbackmode: &str| {
            let s = scene(&format!(r#"{{"objects":[{{"id": 1, "sound": ["sounds/a.mp3"], "playbackmode": "{playbackmode}"}}]}}"#));
            sounds(&s, &UserValues::new())[0].looping
        };
        assert!(mode("loop"));
        assert!(!mode("single"));
        let s = scene(r#"{"objects":[{"id": 1, "sound": ["sounds/a.mp3"]}]}"#);
        assert!(sounds(&s, &UserValues::new())[0].looping, "nothing said: it loops");
    }

    /// A wallpaper folder with a sound in it, a file outside of it and a link pointing out.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("wallora-scene-sound-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let dir = root.join("wallpaper");
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(dir.join("sounds/a.mp3"), "sound").unwrap();
        std::fs::write(root.join("outside.mp3"), "secret").unwrap();
        std::os::unix::fs::symlink(root.join("outside.mp3"), dir.join("sounds/out.mp3")).unwrap();
        (dir, root)
    }

    #[test]
    fn a_sound_is_resolved_inside_the_wallpaper_and_nowhere_else() {
        let (dir, root) = scratch("resolve");
        assert_eq!(resolve(&dir, "sounds/a.mp3"), Some(dir.join("sounds/a.mp3")));
        assert_eq!(resolve(&dir, "./sounds/a.mp3"), Some(dir.join("sounds/a.mp3")));
        // The path comes from the wallpaper, which is a third party: it may not leave the folder.
        assert_eq!(resolve(&dir, "../outside.mp3"), None, "a path that climbs out");
        assert_eq!(resolve(&dir, "/etc/passwd"), None, "a path at the root");
        assert_eq!(resolve(&dir, r"C:\Windows\system32"), None, "a Windows path");
        assert_eq!(resolve(&dir, "sounds/out.mp3"), None, "a link that points outside");
        assert_eq!(resolve(&dir, "sounds/absent.mp3"), None, "a file that is not there");
        assert_eq!(resolve(&dir, ""), None);
        std::fs::remove_dir_all(&root).ok();
    }
}
