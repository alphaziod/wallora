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
    // Wallora's own switch, in the wallpaper's settings: off, every sound is silent (still
    // playing, so that it comes back at once and where it is).
    let on = user.get(SOUND_KEY).and_then(Json::as_bool) != Some(false);
    scene
        .objects
        .iter()
        .filter_map(|o| Some(Sound { object: o.id, path: first_file(o.sound.as_ref()?)?, volume: if on { volume(o, user) } else { 0.0 }, looping: looping(o) }))
        .collect()
}

/// The key of Wallora's own « Son du fond » switch among a wallpaper's saved values (a name no
/// wallpaper property can have: they are written without dots).
pub const SOUND_KEY: &str = "wallora.sound";

/// Whether the wallpaper in `dir` plays a sound: its scene (in the folder, else in
/// `scene.pkg`) has an object with a `sound`.
pub fn has_sounds(dir: &Path) -> bool {
    if let Some(file) = video_file(dir) {
        return video_has_sound(&file);
    }
    scene_in(dir).is_some_and(|scene| !sounds(&scene, &UserValues::new()).is_empty())
}

/// The video of a video wallpaper (`project.json` of type video): its file, inside the folder.
pub fn video_file(dir: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(wallora_formats::paths::safe_join(dir, "project.json")?).ok()?;
    let project: crate::Project = crate::from_slice(&bytes).ok()?;
    if !project.kind.eq_ignore_ascii_case("video") || project.file.is_empty() {
        return None;
    }
    wallora_formats::paths::safe_join(dir, &project.file)
}

/// Whether a video file carries a sound track (`ffprobe`; false without it). A video
/// wallpaper's own sound is played like a scene's sound object: the video was shown silent.
pub fn video_has_sound(file: &Path) -> bool {
    std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.iter().any(u8::is_ascii_digit))
}

/// The scene of the wallpaper in `dir`: its `scene.json`, in the folder, else in `scene.pkg`.
pub(crate) fn scene_in(dir: &Path) -> Option<Scene> {
    let bytes = match wallora_formats::paths::safe_join(dir, "scene.json") {
        Some(path) => std::fs::read(path).ok(),
        None => wallora_formats::paths::safe_join(dir, "scene.pkg")
            .and_then(|p| wallora_formats::Package::open(p).ok())
            .and_then(|pkg| pkg.get("scene.json").map(<[u8]>::to_vec)),
    };
    bytes.and_then(|b| crate::from_slice::<Scene>(&b).ok())
}

/// The file of a sound inside the wallpaper's folder.
///
/// `None` when the path leaves the folder, when the file is not there, or when a link in it
/// points outside: the rule of `wallora_formats::paths::safe_join`, which every path written in
/// a wallpaper goes through. A sound path comes from the wallpaper, which is a third party.
pub fn resolve(dir: &Path, rel: &str) -> Option<PathBuf> {
    wallora_formats::paths::safe_join(dir, rel)
}

/// The file to play for a sound: the wallpaper's own file, else the one packed in its
/// `scene.pkg` — where nearly every scene keeps its sounds — copied once into `cache` (the
/// decoder reads files, and loops them by seeking). The copy is named after its content, so a
/// sound is copied once whatever the number of plays, and never mixed up with another one.
///
/// `Err` says why there is nothing to play.
pub fn file(dir: &Path, rel: &str, cache: &Path) -> Result<PathBuf, String> {
    if let Some(found) = resolve(dir, rel) {
        return Ok(found);
    }
    if !wallora_formats::paths::is_contained(rel) {
        return Err("not a file of the wallpaper".into());
    }
    let package = wallora_formats::paths::safe_join(dir, "scene.pkg")
        .and_then(|p| wallora_formats::Package::open(p).ok())
        .ok_or("not a file of the wallpaper")?;
    let bytes = package.get(rel).ok_or("not a file of the wallpaper, nor of its package")?;
    let ext = Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("bin")
        .to_ascii_lowercase();
    let out = cache.join(format!("{:016x}-{}.{ext}", fnv1a(bytes), bytes.len()));
    if std::fs::metadata(&out).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
        return Ok(out);
    }
    std::fs::create_dir_all(cache).map_err(|e| format!("cache {}: {e}", cache.display()))?;
    // Written next to its place, then renamed: a player reading it never sees half of it.
    let part = cache.join(format!(".{}.{}", std::process::id(), out.file_name().and_then(|n| n.to_str()).unwrap_or("sound")));
    std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &out)).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cache {}: {e}", cache.display())
    })?;
    prune(cache, &out);
    Ok(out)
}

/// How many sounds the cache keeps: the ones used last.
const CACHE_KEEP: usize = 32;

/// Leaves the `CACHE_KEEP` sounds written last in the cache (and `keep`).
fn prune(cache: &Path, keep: &Path) {
    let Ok(read) = std::fs::read_dir(cache) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(std::time::UNIX_EPOCH), e.path()))
        })
        .filter(|(_, p)| p != keep && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old) in files.into_iter().skip(CACHE_KEEP.saturating_sub(1)) {
        let _ = std::fs::remove_file(old);
    }
}

/// FNV-1a, 64 bits: names a copied sound after its content.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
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

    /// A `scene.pkg` holding one file.
    fn package(name: &str, file: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let text = |out: &mut Vec<u8>, s: &str| {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        };
        text(&mut out, "PKGV0024");
        out.extend_from_slice(&1u32.to_le_bytes());
        text(&mut out, name);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(file.len() as u32).to_le_bytes());
        out.extend_from_slice(file);
        out
    }

    #[test]
    fn a_sound_packed_in_the_scene_is_copied_out_to_be_played() {
        let root = std::env::temp_dir().join(format!("wallora-scene-sound-pkg-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let (dir, cache) = (root.join("wallpaper"), root.join("cache"));
        std::fs::create_dir_all(&dir).unwrap();
        // CITRUS (2719898311) keeps its music in scene.pkg, under a name with spaces and CJK.
        let name = "sounds/yihuik苡慧 - 银河与星斗 (伴奏).mp3";
        std::fs::write(dir.join("scene.pkg"), package(name, b"ID3 not really a song")).unwrap();
        let out = file(&dir, name, &cache).expect("the packed sound");
        assert!(out.starts_with(&cache), "{out:?}");
        assert_eq!(out.extension().unwrap(), "mp3");
        assert_eq!(std::fs::read(&out).unwrap(), b"ID3 not really a song");
        // Asked again, the same copy.
        assert_eq!(file(&dir, name, &cache).unwrap(), out);
        // A file of the folder comes first.
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(dir.join("sounds/loose.ogg"), b"x").unwrap();
        assert_eq!(file(&dir, "sounds/loose.ogg", &cache).unwrap(), dir.join("sounds/loose.ogg"));
        // Neither here nor packed, or leaving the folder: nothing.
        assert!(file(&dir, "sounds/missing.mp3", &cache).is_err());
        assert!(file(&dir, "../outside.mp3", &cache).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_sound_switch_silences_every_sound_and_a_packed_scene_says_it_has_some() {
        let s = scene(r#"{"objects":[{"id":3,"sound":["sounds/a.mp3"],"volume":0.6}]}"#);
        let mut user = UserValues::new();
        assert_eq!(sounds(&s, &user)[0].volume, 0.6);
        user.insert(SOUND_KEY.into(), Json::Bool(false));
        assert_eq!(sounds(&s, &user)[0].volume, 0.0);
        user.insert(SOUND_KEY.into(), Json::Bool(true));
        assert_eq!(sounds(&s, &user)[0].volume, 0.6);

        let root = std::env::temp_dir().join(format!("wallora-scene-has-sounds-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        assert!(!has_sounds(&root));
        std::fs::write(root.join("scene.pkg"), package("scene.json", br#"{"objects":[{"id":1,"sound":["sounds/x.mp3"]}]}"#)).unwrap();
        assert!(has_sounds(&root));
        std::fs::write(root.join("scene.pkg"), package("scene.json", br#"{"objects":[{"id":1}]}"#)).unwrap();
        assert!(!has_sounds(&root));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_sound_cache_keeps_the_last_ones() {
        let root = std::env::temp_dir().join(format!("wallora-scene-sound-prune-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..CACHE_KEEP + 5 {
            std::fs::write(root.join(format!("{i}.mp3")), b"x").unwrap();
        }
        let keep = root.join("keep.mp3");
        std::fs::write(&keep, b"x").unwrap();
        prune(&root, &keep);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), CACHE_KEEP);
        assert!(keep.exists());
        std::fs::remove_dir_all(&root).ok();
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
