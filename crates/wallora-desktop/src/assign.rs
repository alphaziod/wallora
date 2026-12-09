//! Which wallpaper each screen shows, and how it is framed (" + B + "~/.config/wallora/screens.json" + B + ").
//!
//! A screen is known by its connector (" + B + "DP-1" + B + ", " + B + "HDMI-A-1" + B + "…). An entry may name a wallpaper of
//! its own, a framing, or both. A screen without an entry shows the wallpaper Wallora was
//! started with (" + B + "~/.config/wallora/wallpaper" + B + "), framed in the middle: what every screen did
//! before this file existed. An entry is kept for a screen that is not there any more, so
//! plugging the screen back in gives it its wallpaper again.
//!
//! The file is read by the players and written by the application: nothing here writes to
//! the disk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wallora_scene::framing::Frame;

/// What a screen shows, and the part of it that is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// The screen's own wallpaper; " + B + "None" + B + ": the one Wallora was started with.
    pub wallpaper: Option<PathBuf>,
    /// The part of the picture the screen shows.
    pub frame: Frame,
}

impl Setup {
    /// Whether the setup says anything: a wallpaper of its own, or a framing that is not the
    /// centred one.
    pub fn is_meaningful(&self) -> bool {
        self.wallpaper.is_some() || !self.frame.is_centred()
    }
}

/// The setups of the screens, by connector.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setups {
    pub screens: BTreeMap<String, Setup>,
}

impl Setups {
    /// The file the setups are read from.
    pub fn path() -> Option<PathBuf> {
        // A relative XDG_CONFIG_HOME is not valid (XDG): it would name another file for the
        // app and for the player, which do not run in the same folder.
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("wallora/screens.json"))
    }

    /// When the file was last written, for a player that watches it.
    pub fn stamp() -> Option<std::time::SystemTime> {
        std::fs::metadata(Self::path()?).ok()?.modified().ok()
    }

    /// The setups of the file, or none when there is no file.
    pub fn load() -> Self {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        match text.map(|t| serde_json::from_str::<serde_json::Value>(&t)) {
            Some(Ok(v)) => Self::from_json(&v),
            Some(Err(e)) => {
                eprintln!("screens file not read ({e}): every screen shows the wallpaper Wallora was started with");
                Self::default()
            }
            None => Self::default(),
        }
    }

    /// The setups written in " + B + "v" + B + ". Whatever is not understood is left out rather than
    /// refused: one bad entry must not take the other screens' setups away.
    pub fn from_json(v: &serde_json::Value) -> Self {
        let mut out = Self::default();
        for (connector, setup) in v.get("screens").and_then(serde_json::Value::as_object).into_iter().flatten() {
            if connector.is_empty() {
                continue;
            }
            // A wallpaper is named by an absolute path: a relative one would be read from
            // wherever the program that reads this file happens to be started.
            let wallpaper = setup
                .get("wallpaper")
                .and_then(serde_json::Value::as_str)
                .filter(|p| !p.is_empty() && Path::new(p).is_absolute())
                .map(PathBuf::from);
            let frame = setup.get("frame").and_then(|f| serde_json::from_value::<Frame>(f.clone()).ok()).unwrap_or_default().usable();
            let entry = Setup { wallpaper, frame };
            if entry.is_meaningful() {
                out.screens.insert(connector.clone(), entry);
            }
        }
        out
    }

    /// The setups as they are written to the file.
    pub fn to_json(&self) -> serde_json::Value {
        let screens: serde_json::Map<String, serde_json::Value> = self
            .screens
            .iter()
            .map(|(connector, setup)| {
                let mut entry = serde_json::Map::new();
                if let Some(wallpaper) = &setup.wallpaper {
                    entry.insert("wallpaper".into(), serde_json::Value::String(wallpaper.display().to_string()));
                }
                if !setup.frame.is_centred() {
                    entry.insert("frame".into(), serde_json::to_value(setup.frame).unwrap_or(serde_json::Value::Null));
                }
                (connector.clone(), serde_json::Value::Object(entry))
            })
            .collect();
        serde_json::json!({ "screens": serde_json::Value::Object(screens) })
    }

    /// What a screen shows; " + B + "None" + B + " when it has no setup of its own.
    pub fn get(&self, connector: &str) -> Option<&Setup> {
        self.screens.get(connector)
    }

    /// The part of the picture a screen shows.
    pub fn frame(&self, connector: &str) -> Frame {
        self.get(connector).map_or(Frame::CENTRED, |s| s.frame)
    }

    /// The wallpaper a screen shows: its own, or the one Wallora was started with.
    pub fn wallpaper<'a>(&'a self, connector: &str, started_with: &'a Path) -> &'a Path {
        self.get(connector).and_then(|s| s.wallpaper.as_deref()).unwrap_or(started_with)
    }

    /// Gives a screen a wallpaper of its own (" + B + "None" + B + ": the one Wallora was started with).
    pub fn set_wallpaper(&mut self, connector: &str, wallpaper: Option<PathBuf>) {
        let entry = self.screens.entry(connector.to_string()).or_default();
        entry.wallpaper = wallpaper;
        self.tidy(connector);
    }

    /// Chooses the part of the picture a screen shows.
    pub fn set_frame(&mut self, connector: &str, frame: Frame) {
        let entry = self.screens.entry(connector.to_string()).or_default();
        entry.frame = frame.usable();
        self.tidy(connector);
    }

    /// Takes a screen's setup away: it shows what it did before it had one.
    pub fn forget(&mut self, connector: &str) {
        self.screens.remove(connector);
    }

    pub fn is_empty(&self) -> bool {
        self.screens.is_empty()
    }

    /// An entry that says nothing any more is not kept.
    fn tidy(&mut self, connector: &str) {
        if self.screens.get(connector).is_some_and(|s| !s.is_meaningful()) {
            self.screens.remove(connector);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_screen_without_an_entry_shows_what_wallora_was_started_with() {
        let setups = Setups::default();
        let started = Path::new("/wallpapers/one");
        assert_eq!(setups.wallpaper("DP-1", started), started);
        assert_eq!(setups.frame("DP-1"), Frame::CENTRED);
        assert!(setups.get("DP-1").is_none() && setups.is_empty());
    }

    #[test]
    fn an_entry_may_name_a_wallpaper_a_framing_or_both() {
        let setups = Setups::from_json(&json!({"screens": {
            "DP-1": {"wallpaper": "/wallpapers/two"},
            "DP-2": {"frame": {"x": 0.2, "y": 0.5, "zoom": 1.5}},
            "HDMI-A-1": {"wallpaper": "/wallpapers/three", "frame": {"zoom": 2}}
        }}));
        assert_eq!(setups.screens.len(), 3);
        assert_eq!(setups.wallpaper("DP-1", Path::new("/wallpapers/one")), Path::new("/wallpapers/two"));
        assert_eq!(setups.frame("DP-1"), Frame::CENTRED);
        assert_eq!(setups.wallpaper("DP-2", Path::new("/wallpapers/one")), Path::new("/wallpapers/one"));
        assert_eq!(setups.frame("DP-2"), Frame { x: 0.2, y: 0.5, zoom: 1.5 });
        assert_eq!(setups.wallpaper("HDMI-A-1", Path::new("/wallpapers/one")), Path::new("/wallpapers/three"));
        assert_eq!(setups.frame("HDMI-A-1"), Frame { x: 0.5, y: 0.5, zoom: 2.0 });
        // An entry is kept for a screen that is not there any more.
        assert_eq!(setups.get("DP-9"), None);
        assert_eq!(setups.screens.keys().collect::<Vec<_>>(), ["DP-1", "DP-2", "HDMI-A-1"]);
    }

    #[test]
    fn whatever_is_not_understood_is_left_out() {
        // No file, an empty file, a file that is not an object of screens.
        for v in [json!({}), json!({"screens": []}), json!({"screens": null}), json!([1, 2])] {
            assert!(Setups::from_json(&v).is_empty(), "{v}");
        }
        let setups = Setups::from_json(&json!({"screens": {
            "": {"wallpaper": "/wallpapers/one"},
            "DP-1": {"wallpaper": "relative/path"},
            "DP-2": {"wallpaper": ""},
            "DP-3": {"wallpaper": 12},
            "DP-4": {"frame": "middle"},
            "DP-5": {"frame": {"zoom": -3}},
            "DP-6": {"frame": {"x": 4, "y": -1, "zoom": 1e9}},
            "DP-7": {"wallpaper": "/wallpapers/ok", "unknown": true}
        }}));
        assert_eq!(setups.screens.keys().collect::<Vec<_>>(), ["DP-6", "DP-7"]);
        assert_eq!(setups.get("DP-6").unwrap().frame, Frame { x: 1.0, y: 0.0, zoom: Frame::MAX_ZOOM });
        assert_eq!(setups.wallpaper("DP-7", Path::new("/wallpapers/one")), Path::new("/wallpapers/ok"));
    }

    #[test]
    fn writing_and_reading_back_gives_the_same_setups() {
        let mut setups = Setups::default();
        setups.set_wallpaper("DP-1", Some("/wallpapers/two".into()));
        setups.set_frame("DP-1", Frame { x: 0.25, y: 0.75, zoom: 3.0 });
        setups.set_frame("DP-2", Frame { x: 0.0, y: 0.5, zoom: 1.0 });
        assert_eq!(Setups::from_json(&setups.to_json()), setups);
        // What is written: a wallpaper and a framing, or one of them.
        let v = setups.to_json();
        assert_eq!(v["screens"]["DP-1"]["wallpaper"], "/wallpapers/two");
        assert_eq!(v["screens"]["DP-1"]["frame"]["zoom"], 3.0);
        assert_eq!(v["screens"]["DP-2"]["wallpaper"], serde_json::Value::Null);
    }

    #[test]
    fn an_entry_that_says_nothing_is_not_kept() {
        let mut setups = Setups::default();
        setups.set_frame("DP-1", Frame { x: 0.1, y: 0.5, zoom: 2.0 });
        assert_eq!(setups.screens.len(), 1);
        // Back to the middle, no wallpaper of its own: the screen is as it was before.
        setups.set_frame("DP-1", Frame::CENTRED);
        assert!(setups.is_empty());
        // A framing that is not usable is made usable before it is kept.
        setups.set_frame("DP-2", Frame { x: f32::NAN, y: 2.0, zoom: 0.0 });
        assert_eq!(setups.frame("DP-2"), Frame { x: 0.5, y: 1.0, zoom: 1.0 });
        setups.forget("DP-2");
        assert!(setups.is_empty());
    }
}
