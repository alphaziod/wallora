//! User settings, with the names, presets and defaults of Wallpaper Engine's own settings
//! (`~/.config/wallora/config.json`; keys as in Wallpaper Engine's config).

use serde_json::Value;
use std::path::PathBuf;

/// What a playback rule does to the wallpaper (Wallpaper Engine: run, mute, pause,
/// pauseall, stop).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    Run,
    Mute,
    /// Pause the screens the reason is on.
    Pause,
    /// Pause every screen.
    PauseAll,
    /// Wallpaper Engine frees the wallpaper; Wallora pauses every screen.
    Stop,
}

impl Action {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "run" => Self::Run,
            "mute" => Self::Mute,
            "pause" => Self::Pause,
            "pauseall" => Self::PauseAll,
            "stop" => Self::Stop,
            _ => return None,
        })
    }
}

/// When an application rule applies (Wallpaper Engine's conditions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Running,
    Focused,
    Maximized,
    Fullscreen,
    PlayingAudio,
}

/// Wallpaper Engine's per-application rule (`apprules`: executable, condition, action).
#[derive(Clone, Debug, PartialEq)]
pub struct AppRule {
    /// Program name, as Wallpaper Engine's `executable` (`osu!`, `game.exe`).
    pub executable: String,
    pub condition: Condition,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostProcessing {
    Disabled,
    Enabled,
    Ultra,
}

/// The quality presets, slowest first (Wallpaper Engine's four, then Wallora's `max` and `screen`).
pub const PRESETS: [&str; 6] = ["low", "medium", "high", "ultra", "max", "screen"];

/// Frame rate of the `screen` preset: above any screen, so the players lower it to the refresh
/// rate of the fastest screen (120, 170, 240, 360 Hz…), whatever it is.
pub const SCREEN_RATE: f32 = 10_000.0;

/// Frame rate used when the screens' refresh rate cannot be read.
pub const UNKNOWN_SCREEN_RATE: f32 = 240.0;

/// Highest frame rate worth drawing: `fps`, lowered to the fastest screen's refresh rate
/// (`hz`, when known; otherwise `UNKNOWN_SCREEN_RATE` caps the `screen` preset).
pub fn frame_rate(fps: f32, hz: Option<f32>) -> f32 {
    let cap = hz.filter(|h| *h >= 1.0).map(f32::round).unwrap_or(UNKNOWN_SCREEN_RATE);
    fps.min(cap).max(1.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub preset: String,
    /// Frames per second; never above the fastest screen's refresh rate.
    pub fps: f32,
    /// Wallora's own: the scene is drawn at this fraction of the screen's own resolution
    /// (0.5 to 1; key `renderscale`). Never above it: the screen could not show more pixels.
    pub render_scale: f32,
    /// MSAA samples: 1, 2, 4 or 8.
    pub msaa: u32,
    /// Textures at half their resolution ("High Performance").
    pub half_textures: bool,
    pub postprocessing: PostProcessing,
    pub reflection: bool,
    /// Another application is focused.
    pub focus: Action,
    /// Another application is maximized.
    pub maximized: Action,
    /// The compositor can check stacking and the work area. An explicit playback choice applies everywhere.
    pub covered_maximized: Action,
    /// Another application is fullscreen.
    pub fullscreen: Action,
    /// The screens are asleep.
    pub sleep: Action,
    /// The computer runs on battery.
    pub battery: Action,
    /// Another application plays sound.
    pub audio: Action,
    /// Wallora's own: how loud the sound the wallpapers themselves carry is, 0 to 1 (key
    /// `soundvolume`). 1: each sound object plays at the volume its own scene asks for.
    pub sound_volume: f32,
    /// Wallora's own: the sound the wallpapers themselves carry is silenced (key `soundmuted`).
    pub sound_muted: bool,
    /// Wallora's own: videos ffmpeg can only decode slowly are converted once (key
    /// `convertvideos`). Nothing is converted where ffmpeg has its H.264 decoder.
    pub convert_videos: bool,
    /// Wallora's own: the screen (from 1) games open on, for games whose screen cannot be
    /// seen (Wayland games through GameMode, xwayland-satellite). None: GNOME's main screen,
    /// else every screen. Key `gamescreen`.
    pub game_screen: Option<usize>,
    /// Per-application rules.
    pub apprules: Vec<AppRule>,
}

impl Settings {
    /// Wallpaper Engine's quality presets (`applyPreset` in its interface), with the
    /// playback rules its engine falls back to.
    pub fn preset(name: &str) -> Self {
        let (fps, msaa, post, reflection) = match name {
            "low" => (10.0, 1, PostProcessing::Disabled, false),
            "high" => (25.0, 2, PostProcessing::Enabled, true),
            "ultra" => (30.0, 2, PostProcessing::Ultra, true),
            // Wallora's own: MAX at 60 frames per second, and `screen` (shown as ULTRA) at the
            // fastest screen's own refresh rate.
            "max" => (60.0, 2, PostProcessing::Ultra, true),
            "screen" => (SCREEN_RATE, 2, PostProcessing::Ultra, true),
            _ => (15.0, 1, PostProcessing::Enabled, true),
        };
        let preset = if PRESETS.contains(&name) { name } else { "medium" };
        Self {
            preset: preset.into(),
            fps,
            render_scale: 1.0,
            msaa,
            half_textures: false,
            postprocessing: post,
            reflection,
            focus: Action::Run,
            // Run: a maximized window can be see-through (a terminal with opacity) or hidden.
            maximized: Action::Run,
            covered_maximized: Action::Pause,
            fullscreen: Action::Pause,
            sleep: Action::Stop,
            battery: Action::Run,
            audio: Action::Run,
            // Nothing changes for the wallpapers' sound until the user sets one of the two.
            sound_volume: 1.0,
            sound_muted: false,
            convert_videos: true,
            game_screen: None,
            apprules: Vec::new(),
        }
    }

    pub fn path() -> Option<PathBuf> {
        // A relative XDG_CONFIG_HOME is ignored, as the app and the launcher ignore it.
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("wallora/config.json"))
    }

    /// The settings file, or Wallpaper Engine's first-start preset (medium) without one.
    pub fn load() -> Self {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        match text.map(|t| serde_json::from_str::<Value>(&t)) {
            Some(Ok(v)) => Self::from_json(&v),
            Some(Err(e)) => {
                eprintln!("settings file not read ({e}): defaults used");
                Self::preset("medium")
            }
            None => Self::preset("medium"),
        }
    }

    /// A preset, then any key set beside it.
    pub fn from_json(v: &Value) -> Self {
        let mut s = Self::preset(v["preset"].as_str().unwrap_or("medium"));
        if let Some(f) = v["fps"].as_f64() {
            s.fps = (f as f32).clamp(1.0, 240.0);
        }
        if let Some(r) = v["renderscale"].as_f64() {
            s.render_scale = (r as f32).clamp(0.5, 1.0);
        }
        if let Some(m) = v["msaa"].as_str() {
            s.msaa = match m {
                "x2" => 2,
                "x4" => 4,
                "x8" => 8,
                _ => 1,
            };
        }
        if let Some(r) = v["resolution"].as_str() {
            s.half_textures = r == "half";
        }
        if let Some(p) = v["postprocessing"].as_str() {
            s.postprocessing = match p {
                "disabled" => PostProcessing::Disabled,
                "ultra" => PostProcessing::Ultra,
                _ => PostProcessing::Enabled,
            };
        }
        if let Some(r) = v["reflection"].as_bool() {
            s.reflection = r;
        }
        if let Some(volume) = v["soundvolume"].as_f64() {
            s.sound_volume = (volume as f32).clamp(0.0, 1.0);
        }
        if let Some(muted) = v["soundmuted"].as_bool() {
            s.sound_muted = muted;
        }
        if let Some(convert) = v["convertvideos"].as_bool() {
            s.convert_videos = convert;
        }
        if let Some(n) = v["gamescreen"].as_u64().filter(|&n| n >= 1) {
            s.game_screen = Some(n as usize - 1);
        }
        for rule in v["apprules"].as_array().into_iter().flatten() {
            let condition = match rule["condition"].as_str() {
                Some("running") => Condition::Running,
                Some("focused") => Condition::Focused,
                Some("maximized") => Condition::Maximized,
                Some("fullscreen") => Condition::Fullscreen,
                Some("playingaudio") => Condition::PlayingAudio,
                _ => continue,
            };
            let (Some(executable), Some(action)) = (rule["executable"].as_str(), rule["action"].as_str().and_then(Action::parse)) else { continue };
            s.apprules.push(AppRule { executable: executable.to_string(), condition, action });
        }
        for (key, field) in [
            ("playbackfocus", &mut s.focus),
            ("playbackmaximized", &mut s.maximized),
            ("playbackmaximized", &mut s.covered_maximized),
            ("playbackfullscreen", &mut s.fullscreen),
            ("playbacksleep", &mut s.sleep),
            ("playbackonbattery", &mut s.battery),
            ("playbackaudio", &mut s.audio),
        ] {
            if let Some(a) = v[key].as_str().and_then(Action::parse) {
                *field = a;
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verified_work_area_pauses_by_default() {
        let defaults = Settings::from_json(&serde_json::json!({}));
        assert_eq!(defaults.maximized, Action::Run);
        assert_eq!(defaults.covered_maximized, Action::Pause);
        for (value, expected) in [("run", Action::Run), ("mute", Action::Mute), ("pause", Action::Pause)] {
            let settings = Settings::from_json(&serde_json::json!({"playbackmaximized": value}));
            assert_eq!(settings.covered_maximized, expected);
            assert_eq!(settings.maximized, expected);
        }
    }

    #[test]
    fn presets_and_overrides() {
        let m = Settings::preset("medium");
        assert_eq!((m.fps, m.msaa, m.maximized, m.sleep), (15.0, 1, Action::Run, Action::Stop));
        let v: Value = serde_json::from_str(r#"{"preset":"high","fps":60,"playbackmaximized":"pause","msaa":"x4"}"#).unwrap();
        let s = Settings::from_json(&v);
        assert_eq!((s.fps, s.msaa, s.maximized, s.postprocessing), (60.0, 4, Action::Pause, PostProcessing::Enabled));
        let x = Settings::from_json(&serde_json::from_str(r#"{"preset":"max","renderscale":3}"#).unwrap());
        assert_eq!((x.preset.as_str(), x.fps, x.render_scale), ("max", 60.0, 1.0));
        let u = Settings::preset("screen");
        assert_eq!(frame_rate(u.fps, Some(239.96)), 240.0);
        assert_eq!(frame_rate(u.fps, Some(560.0)), 560.0);
        assert_eq!(frame_rate(u.fps, None), UNKNOWN_SCREEN_RATE);
        assert_eq!(frame_rate(60.0, Some(170.0)), 60.0);
        let g: Value = serde_json::from_str(r#"{"gamescreen":2}"#).unwrap();
        assert_eq!(Settings::from_json(&g).game_screen, Some(1));
        let a: Value = serde_json::from_str(r#"{"apprules":[{"executable":"osu!","condition":"running","action":"pause"},{"executable":"x","condition":"bad","action":"pause"}]}"#).unwrap();
        assert_eq!(Settings::from_json(&a).apprules, [AppRule { executable: "osu!".into(), condition: Condition::Running, action: Action::Pause }]);
    }

    #[test]
    fn slow_videos_are_converted_unless_switched_off() {
        assert!(Settings::from_json(&serde_json::json!({"preset": "high"})).convert_videos);
        assert!(!Settings::from_json(&serde_json::json!({"convertvideos": false})).convert_videos);
    }

    #[test]
    fn the_wallpapers_own_sound_has_a_volume_and_a_mute_of_its_own() {
        // Nothing changes for a settings file that does not set them.
        assert_eq!((Settings::preset("medium").sound_volume, Settings::preset("medium").sound_muted), (1.0, false));
        let s = Settings::from_json(&serde_json::from_str(r#"{"preset":"high","fps":60}"#).unwrap());
        assert_eq!((s.sound_volume, s.sound_muted), (1.0, false), "an existing file keeps the defaults");
        // The two keys of the wallpapers' own sound.
        let s = Settings::from_json(&serde_json::from_str(r#"{"soundvolume":0.25,"soundmuted":true}"#).unwrap());
        assert_eq!((s.sound_volume, s.sound_muted), (0.25, true));
        // Out of range, or not what they should be: the defaults.
        let s = Settings::from_json(&serde_json::from_str(r#"{"soundvolume":3,"soundmuted":"yes"}"#).unwrap());
        assert_eq!((s.sound_volume, s.sound_muted), (1.0, false));
        let s = Settings::from_json(&serde_json::from_str(r#"{"soundvolume":-1}"#).unwrap());
        assert_eq!(s.sound_volume, 0.0);
        // `audio` is the playback rule for another application's sound: not the wallpapers'.
        let s = Settings::from_json(&serde_json::from_str(r#"{"playbackaudio":"pause","soundmuted":true}"#).unwrap());
        assert_eq!((s.audio, s.sound_muted), (Action::Pause, true));
    }
}
