//! The sound the wallpapers shown carry (tests first).

//! The sound the wallpapers shown carry.
//!
//! A scene's sound objects name files of the wallpaper's folder; each one is played by its own
//! `Output`. The volume of a sound is the volume its own object asks for, times the global
//! volume of the settings; the settings' mute silences every one of them, and while every
//! screen is paused they hold their place. A sound that cannot be opened, or that stops, is
//! said once and left out: the screens keep what they show.
//!
//! Several wallpapers are shown at once, one per screen: the sounds are kept by the folder of
//! the wallpaper they come from, and a wallpaper that leaves every screen takes its sounds
//! with it.
//!
//! Nothing here can stop the player: a folder without sounds, a path that leaves the wallpaper,
//! a file that is not a sound and a machine without a sound server all leave it drawing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use wallora_audio::output::{Backend, Options, Output, State};
use wallora_scene::{sound, Scene, UserValues};

/// One sound being played, and the object it comes from.
struct Open {
    /// The id of the scene object that carries it.
    object: i64,
    /// The volume that object asks for, before the settings' own volume.
    own: f32,
    output: Output,
}

/// The sounds of the wallpapers shown, by the folder of the wallpaper.
pub struct Sounds {
    open: BTreeMap<PathBuf, Vec<Open>>,
    /// What was already said: each problem is said once, whatever the number of frames.
    said: BTreeSet<String>,
    /// None: what this machine has (PipeWire, else PulseAudio).
    backend: Option<Backend>,
    /// False with `--no-sound`: then no sound is ever opened.
    enabled: bool,
    /// Where the sounds packed in a `scene.pkg` are copied to be played.
    cache: PathBuf,
    volume: f32,
    muted: bool,
    paused: bool,
}

/// `$XDG_CACHE_HOME/wallora/sounds`, else `~/.cache/wallora/sounds`.
fn sound_cache() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("wallora/sounds")
}

impl Sounds {
    /// `enabled`: false with `--no-sound`.
    pub fn new(enabled: bool) -> Self {
        Self::with_backend(enabled, None)
    }

    /// The helper that plays the samples: None is what this machine has. The tests give one
    /// that is not a sound server, so that nothing reaches a sound card.
    pub fn with_backend(enabled: bool, backend: Option<Backend>) -> Self {
        Self { open: BTreeMap::new(), said: BTreeSet::new(), backend, enabled, cache: sound_cache(), volume: 1.0, muted: false, paused: false }
    }

    /// Opens the sounds of a wallpaper a screen shows now. A wallpaper is opened once: its
    /// sounds are not opened again at every frame.
    pub fn follow(&mut self, dir: &Path, scene: &Scene, user: &UserValues) {
        if !self.enabled || self.open.contains_key(dir) {
            return;
        }
        let mut opened = Vec::new();
        for s in sound::sounds(scene, user) {
            // The path is written in the wallpaper, which is a third party: it is resolved inside
            // the wallpaper's folder, and a path that leaves it is not played.
            let path = match sound::file(dir, &s.path, &self.cache) {
                Ok(path) => path,
                Err(why) => {
                    self.say(format!("sound not played ({}): {why}", s.path));
                    continue;
                }
            };
            let options = Options { looping: s.looping, volume: s.volume * self.volume, muted: self.muted, backend: self.backend.clone() };
            match Output::open(&path, options) {
                Ok(output) => {
                    if self.paused {
                        output.suspend();
                    }
                    opened.push(Open { object: s.object, own: s.volume, output });
                }
                Err(error) => self.say(format!("sound not played ({}): {error}", s.path)),
            }
        }
        self.open.insert(dir.to_path_buf(), opened);
    }

    /// Stops the sounds of a wallpaper no screen shows any more: dropping an output kills its
    /// helpers.
    pub fn forget(&mut self, dir: &Path) {
        self.open.remove(dir);
    }

    /// The volumes of a wallpaper's sounds, after the user's values changed in the app.
    pub fn volumes(&mut self, dir: &Path, scene: &Scene, user: &UserValues) {
        let Some(opened) = self.open.get_mut(dir) else { return };
        let wanted: BTreeMap<i64, f32> = sound::sounds(scene, user).into_iter().map(|s| (s.object, s.volume)).collect();
        for o in opened.iter_mut() {
            if let Some(own) = wanted.get(&o.object) {
                o.own = *own;
                o.output.set_volume(o.own * self.volume);
            }
        }
    }

    /// The settings and the pause, applied to every sound that is open. Called at every frame:
    /// nothing here starts or stops a process.
    pub fn set(&mut self, volume: f32, muted: bool, paused: bool) {
        self.volume = if volume.is_nan() { 1.0 } else { volume.clamp(0.0, 1.0) };
        self.muted = muted;
        self.paused = paused;
        let mut stopped = Vec::new();
        for opened in self.open.values_mut() {
            for o in opened.iter_mut() {
                o.output.set_volume(o.own * self.volume);
                o.output.set_muted(muted);
                if paused {
                    o.output.suspend();
                } else {
                    o.output.resume();
                }
                // A sound that cannot be decoded ends at once; one whose helper died failed.
                if o.output.state().is_terminal() && o.output.state() != State::Stopped {
                    let why = o.output.failure().unwrap_or_else(|| "the sound ended".to_string());
                    stopped.push(format!("sound stopped ({}): {why}", o.output.source().display()));
                }
            }
        }
        for message in stopped {
            self.say(message);
        }
    }

    /// The sounds open for a wallpaper.
    #[cfg(test)]
    pub fn outputs(&self, dir: &Path) -> Vec<&Output> {
        self.open.get(dir).map(|opened| opened.iter().map(|o| &o.output).collect()).unwrap_or_default()
    }

    /// Whether any sound is open at all.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.open.values().all(|opened| opened.is_empty())
    }

    /// Says something once, however many frames pass.
    fn say(&mut self, message: String) {
        if self.said.insert(message.clone()) {
            eprintln!("{message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use wallora_scene::{from_slice, Scene, UserValues};

    /// A helper that is not a sound server: it reads what it is given and plays nothing.
    fn fake() -> Backend {
        Backend::command("test", "cat", Vec::<String>::new())
    }

    fn scene(json: &str) -> Scene {
        from_slice(json.as_bytes()).expect("a scene")
    }

    /// A wallpaper folder, and the folder it sits in (which is outside of it).
    fn wallpaper(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("wallora-view-sounds-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let dir = root.join("wallpaper");
        std::fs::create_dir_all(&dir).unwrap();
        (dir, root)
    }

    /// A silent sound file: it is only ever played into `fake()`, so nothing is audible.
    fn silent(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-t", "0.2"])
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg");
        assert!(made.success(), "ffmpeg could not write {}", path.display());
        path
    }

    #[test]
    fn a_wallpaper_without_sound_opens_nothing() {
        let (dir, root) = wallpaper("none");
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &scene(r#"{"objects":[{"id":1,"image":"models/a.json"}]}"#), &UserValues::new());
        assert!(sounds.outputs(&dir).is_empty() && sounds.is_empty());
        // --no-sound: a wallpaper that has sounds opens none.
        silent(&dir, "sounds/a.wav");
        let mut off = Sounds::with_backend(false, Some(fake()));
        off.follow(&dir, &scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"]}]}"#), &UserValues::new());
        assert!(off.outputs(&dir).is_empty(), "--no-sound opens nothing");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn every_sound_object_is_opened_once_inside_its_wallpaper() {
        let (dir, root) = wallpaper("two");
        silent(&dir, "sounds/a.wav");
        silent(&dir, "sounds/b.wav");
        let s = scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"],"volume":0.5},{"id":2,"sound":["sounds/b.wav"]}]}"#);
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &s, &UserValues::new());
        let opened = sounds.outputs(&dir);
        assert_eq!(opened.len(), 2);
        assert_eq!(opened[0].source().to_path_buf(), dir.join("sounds/a.wav"));
        assert_eq!(opened[0].volume(), 0.5, "the volume of its own object");
        assert_eq!(opened[1].volume(), 1.0);
        // The next frames do not open them again.
        sounds.follow(&dir, &s, &UserValues::new());
        assert_eq!(sounds.outputs(&dir).len(), 2);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_sound_that_leaves_the_wallpaper_is_not_played() {
        let (dir, root) = wallpaper("outside");
        silent(&root, "outside.wav");
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::os::unix::fs::symlink(root.join("outside.wav"), dir.join("sounds/link.wav")).unwrap();
        let s = scene(r#"{"objects":[
            {"id":1,"sound":["../outside.wav"]},
            {"id":2,"sound":["sounds/link.wav"]},
            {"id":3,"sound":["sounds/absent.wav"]},
            {"id":4,"sound":["/etc/passwd"]}
        ]}"#);
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &s, &UserValues::new());
        assert!(sounds.outputs(&dir).is_empty(), "no sound outside the wallpaper, and none that is not there");
        assert_eq!(sounds.said.len(), 4, "each is said once: {:?}", sounds.said);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_sound_that_cannot_be_loaded_is_said_once_and_never_stops_the_player() {
        let (dir, root) = wallpaper("bad");
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(dir.join("sounds/bad.wav"), "this is not a sound").unwrap();
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &scene(r#"{"objects":[{"id":1,"sound":["sounds/bad.wav"]}]}"#), &UserValues::new());
        assert_eq!(sounds.outputs(&dir).len(), 1, "the file is there: it is opened");
        for _ in 0..200 {
            if sounds.outputs(&dir)[0].state().is_terminal() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(sounds.outputs(&dir)[0].state().is_terminal(), "the decoder gave up");
        // Every frame after that: one message, and the player goes on.
        for _ in 0..5 {
            sounds.set(1.0, false, false);
        }
        assert_eq!(sounds.said.len(), 1, "{:?}", sounds.said);
        assert!(sounds.said.iter().next().unwrap().contains("bad.wav"), "{:?}", sounds.said);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_settings_volume_mute_and_pause_apply_to_every_sound() {
        let (dir, root) = wallpaper("global");
        silent(&dir, "sounds/a.wav");
        let s = scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"],"volume":0.5}]}"#);
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        // The settings before the wallpaper comes on a screen.
        sounds.set(0.5, false, false);
        sounds.follow(&dir, &s, &UserValues::new());
        assert_eq!(sounds.outputs(&dir)[0].volume(), 0.25, "the object's volume times the settings'");
        // A mute and a pause: silence, and the sound holds its place.
        sounds.set(1.0, true, true);
        assert!(sounds.outputs(&dir)[0].is_muted());
        assert_eq!(sounds.outputs(&dir)[0].state(), State::Suspended);
        assert_eq!(sounds.outputs(&dir)[0].volume(), 0.5);
        sounds.set(1.0, false, false);
        assert!(!sounds.outputs(&dir)[0].is_muted());
        assert_eq!(sounds.outputs(&dir)[0].state(), State::Playing);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_volume_follows_the_property_the_user_sets() {
        let (dir, root) = wallpaper("property");
        silent(&dir, "sounds/a.wav");
        let s = scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"],"volume":{"user":"vol","value":0.5}}]}"#);
        let user = |v: &str| from_slice::<UserValues>(v.as_bytes()).expect("values");
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &s, &user(r#"{"vol":0.25}"#));
        assert_eq!(sounds.outputs(&dir)[0].volume(), 0.25);
        // The app wrote another value: it is read again, and the sound follows it.
        sounds.volumes(&dir, &s, &user(r#"{"vol":1.0}"#));
        assert_eq!(sounds.outputs(&dir)[0].volume(), 1.0);
        sounds.set(0.5, false, false);
        assert_eq!(sounds.outputs(&dir)[0].volume(), 0.5, "and the settings' volume still applies");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_wallpaper_that_is_no_longer_shown_stops_its_sounds() {
        let (dir, root) = wallpaper("forget");
        silent(&dir, "sounds/a.wav");
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&dir, &scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"]}]}"#), &UserValues::new());
        let pid = sounds.outputs(&dir)[0].pid().expect("the helper runs");
        sounds.forget(&dir);
        assert!(sounds.outputs(&dir).is_empty() && sounds.is_empty());
        assert!(std::fs::metadata(format!("/proc/{pid}")).is_err(), "helper {pid} is still running");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Two wallpapers shown at once, one per screen: each keeps its own sounds, and the one
    /// that leaves a screen takes its sounds with it while the other goes on.
    #[test]
    fn every_wallpaper_shown_keeps_its_own_sounds() {
        let (one, root) = wallpaper("multi-one");
        let two = root.join("other");
        std::fs::create_dir_all(&two).unwrap();
        silent(&one, "sounds/a.wav");
        silent(&two, "sounds/b.wav");
        let mut sounds = Sounds::with_backend(true, Some(fake()));
        sounds.follow(&one, &scene(r#"{"objects":[{"id":1,"sound":["sounds/a.wav"]}]}"#), &UserValues::new());
        sounds.follow(&two, &scene(r#"{"objects":[{"id":1,"sound":["sounds/b.wav"]}]}"#), &UserValues::new());
        assert_eq!(sounds.outputs(&one).len(), 1);
        assert_eq!(sounds.outputs(&two).len(), 1);
        assert_eq!(sounds.outputs(&one)[0].source().to_path_buf(), one.join("sounds/a.wav"));
        // One screen goes away: its wallpaper's sound stops, the other's is untouched.
        sounds.forget(&one);
        assert!(sounds.outputs(&one).is_empty());
        assert_eq!(sounds.outputs(&two).len(), 1);
        // The settings still reach the sound that stayed.
        sounds.set(0.5, true, false);
        assert!(sounds.outputs(&two)[0].is_muted());
        std::fs::remove_dir_all(&root).ok();
    }
}
