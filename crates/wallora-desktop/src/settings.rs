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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostProcessing {
    Disabled,
    Enabled,
    Ultra,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub preset: String,
    pub fps: f32,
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
    /// Another application is fullscreen.
    pub fullscreen: Action,
    /// The screens are asleep.
    pub sleep: Action,
    /// The computer runs on battery.
    pub battery: Action,
    /// Another application plays sound.
    pub audio: Action,
    /// Wallora's own: the screen (from 1) games open on, for games whose screen cannot be
    /// seen (Wayland games through GameMode, xwayland-satellite). None: GNOME's main screen,
    /// else every screen. Key `gamescreen`.
    pub game_screen: Option<usize>,
}

impl Settings {
    /// Wallpaper Engine's quality presets (`applyPreset` in its interface), with the
    /// playback rules its engine falls back to.
    pub fn preset(name: &str) -> Self {
        let (fps, msaa, post, reflection) = match name {
            "low" => (10.0, 1, PostProcessing::Disabled, false),
            "high" => (25.0, 2, PostProcessing::Enabled, true),
            "ultra" => (30.0, 2, PostProcessing::Ultra, true),
            _ => (15.0, 1, PostProcessing::Enabled, true),
        };
        let preset = if ["low", "high", "ultra"].contains(&name) { name } else { "medium" };
        Self {
            preset: preset.into(),
            fps,
            msaa,
            half_textures: false,
            postprocessing: post,
            reflection,
            focus: Action::Run,
            maximized: Action::Pause,
            fullscreen: Action::Pause,
            sleep: Action::Stop,
            battery: Action::Run,
            audio: Action::Run,
            game_screen: None,
        }
    }

    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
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
        if let Some(n) = v["gamescreen"].as_u64().filter(|&n| n >= 1) {
            s.game_screen = Some(n as usize - 1);
        }
        for (key, field) in [
            ("playbackfocus", &mut s.focus),
            ("playbackmaximized", &mut s.maximized),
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
    fn presets_and_overrides() {
        let m = Settings::preset("medium");
        assert_eq!((m.fps, m.msaa, m.maximized, m.sleep), (15.0, 1, Action::Pause, Action::Stop));
        let v: Value = serde_json::from_str(r#"{"preset":"high","fps":60,"playbackmaximized":"run","msaa":"x4"}"#).unwrap();
        let s = Settings::from_json(&v);
        assert_eq!((s.fps, s.msaa, s.maximized, s.postprocessing), (60.0, 4, Action::Run, PostProcessing::Enabled));
        let g: Value = serde_json::from_str(r#"{"gamescreen":2}"#).unwrap();
        assert_eq!(Settings::from_json(&g).game_screen, Some(1));
    }
}
