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
use wallora_scene::framing::{Frame, Layout};

/// What a screen shows, and the part of it that is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// The screen's own wallpaper; " + B + "None" + B + ": the one Wallora was started with.
    pub wallpaper: Option<PathBuf>,
    /// The part of the picture the screen shows.
    pub frame: Frame,
    pub layout: Layout,
}

impl Setup {
    /// Whether the setup says anything: a wallpaper of its own, or a framing that is not the
    /// centred one.
    pub fn is_meaningful(&self) -> bool {
        self.wallpaper.is_some() || !self.frame.is_centred() || self.layout != Layout::default()
    }
}

/// The part of a wallpaper shown on the screens of each shape, chosen once for that
/// wallpaper and kept: a horizontal wallpaper framed for a vertical screen shows the same
/// part every time it comes back, whichever screen shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Framing {
    pub portrait: Option<Frame>,
    pub landscape: Option<Frame>,
}

impl Framing {
    fn of(&self, portrait: bool) -> Option<Frame> {
        if portrait { self.portrait } else { self.landscape }
    }
}

/// The setups of the screens, by connector, and the framing kept for each wallpaper (by its
/// folder).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setups {
    pub screens: BTreeMap<String, Setup>,
    pub framings: BTreeMap<PathBuf, Framing>,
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
            let layout = serde_json::from_value(setup["layout"].clone()).unwrap_or_default();
            let entry = Setup { wallpaper, frame, layout };
            if entry.is_meaningful() {
                out.screens.insert(connector.clone(), entry);
            }
        }
        for (folder, kept) in v.get("framings").and_then(serde_json::Value::as_object).into_iter().flatten() {
            if !Path::new(folder).is_absolute() {
                continue;
            }
            let read = |k: &str| kept.get(k).and_then(|f| serde_json::from_value::<Frame>(f.clone()).ok()).map(Frame::usable).filter(|f| !f.is_centred());
            let framing = Framing { portrait: read("portrait"), landscape: read("landscape") };
            if framing != Framing::default() {
                out.framings.insert(PathBuf::from(folder), framing);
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
                if setup.layout != Layout::default() {
                    entry.insert("layout".into(), serde_json::json!(setup.layout));
                }
                if !setup.frame.is_centred() {
                    entry.insert("frame".into(), serde_json::to_value(setup.frame).unwrap_or(serde_json::Value::Null));
                }
                (connector.clone(), serde_json::Value::Object(entry))
            })
            .collect();
        let mut v = serde_json::json!({ "screens": serde_json::Value::Object(screens) });
        if !self.framings.is_empty() {
            let framings: serde_json::Map<String, serde_json::Value> = self
                .framings
                .iter()
                .map(|(folder, f)| {
                    let mut entry = serde_json::Map::new();
                    for (k, frame) in [("portrait", f.portrait), ("landscape", f.landscape)] {
                        if let Some(frame) = frame {
                            entry.insert(k.into(), serde_json::to_value(frame).unwrap_or(serde_json::Value::Null));
                        }
                    }
                    (folder.display().to_string(), serde_json::Value::Object(entry))
                })
                .collect();
            v["framings"] = serde_json::Value::Object(framings);
        }
        v
    }

    /// The framing kept for `wallpaper` on a screen of that shape. A folder named another way
    /// (a link) is the same wallpaper.
    pub fn remembered(&self, wallpaper: &Path, portrait: bool) -> Option<Frame> {
        if let Some(f) = self.framings.get(wallpaper) {
            return f.of(portrait);
        }
        let real = std::fs::canonicalize(wallpaper).ok()?;
        self.framings.iter().find(|(folder, _)| std::fs::canonicalize(folder).is_ok_and(|f| f == real)).and_then(|(_, f)| f.of(portrait))
    }

    /// The part of `wallpaper` a screen shows: the framing kept for that wallpaper on a
    /// screen of its shape, else the middle. A file written before framings were kept by
    /// wallpaper (none kept yet) still gives each screen its own framing.
    pub fn frame_for(&self, connector: &str, wallpaper: &Path, portrait: bool) -> Frame {
        match self.remembered(wallpaper, portrait) {
            Some(frame) => frame,
            None if self.framings.is_empty() => self.frame(connector),
            None => Frame::CENTRED,
        }
    }

    /// Keeps `frame` as the part of `wallpaper` shown on the screens of that shape (the
    /// middle: nothing is kept).
    pub fn remember(&mut self, wallpaper: &Path, portrait: bool, frame: Frame) {
        let frame = Some(frame.usable()).filter(|f| !f.is_centred());
        let entry = self.framings.entry(wallpaper.to_path_buf()).or_default();
        if portrait {
            entry.portrait = frame;
        } else {
            entry.landscape = frame;
        }
        if *entry == Framing::default() {
            self.framings.remove(wallpaper);
        }
    }

    /// Moves the framings kept by screen (files written before) to the wallpaper each screen
    /// shows: its own, else `started_with`. `portrait` says the shape of a screen; a screen
    /// whose shape is not known now keeps its framing. True when something moved.
    pub fn migrate(&mut self, started_with: Option<&Path>, portrait: impl Fn(&str) -> Option<bool>) -> bool {
        let mut moved = false;
        let connectors: Vec<String> = self.screens.iter().filter(|(_, s)| !s.frame.is_centred()).map(|(c, _)| c.clone()).collect();
        for connector in connectors {
            let Some(shape) = portrait(&connector) else { continue };
            let setup = self.screens[&connector].clone();
            let Some(wallpaper) = setup.wallpaper.clone().or_else(|| started_with.map(Path::to_path_buf)) else { continue };
            if self.remembered(&wallpaper, shape).is_none() {
                self.remember(&wallpaper, shape, setup.frame);
            }
            self.set_frame(&connector, Frame::CENTRED);
            moved = true;
        }
        moved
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

    pub fn layout(&self, connector: &str) -> Layout {
        self.get(connector).map(|s| s.layout).unwrap_or_default()
    }

    pub fn set_layout(&mut self, connector: &str, layout: Layout) {
        self.screens.entry(connector.to_owned()).or_default().layout = layout;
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

    #[test]
    fn layout_is_per_screen_and_independent_of_the_wallpaper() {
        use wallora_scene::framing::{Layout, Mode};
        let mut setups = Setups::default();
        let fit = Layout { mode: Mode::Fit, color: Some([10, 20, 30]) };
        setups.set_layout("DP-1", fit);
        setups.set_wallpaper("DP-1", Some("/test".into()));
        setups.set_wallpaper("DP-1", None);
        let mut again = Setups::from_json(&setups.to_json());
        assert_eq!(again.layout("DP-1"), fit);
        assert_eq!(again.layout("DP-2"), Layout::default());
        again.set_layout("DP-1", Layout::default());
        assert!(again.is_empty());
    }
    use serde_json::json;

    #[test]
    fn a_framing_is_kept_by_wallpaper_and_by_shape() {
        let (a, b) = (Path::new("/wallpapers/a"), Path::new("/wallpapers/b"));
        let left = Frame { x: 0.1, y: 0.5, zoom: 1.0 };
        let mut setups = Setups::default();
        setups.remember(a, true, left);
        // Its own wallpaper, on a screen of that shape: the framing kept.
        assert_eq!(setups.frame_for("DP-2", a, true), left);
        // Another wallpaper, or the same one on a screen of the other shape: the middle.
        assert_eq!(setups.frame_for("DP-2", b, true), Frame::CENTRED);
        assert_eq!(setups.frame_for("DP-1", a, false), Frame::CENTRED);
        // Written and read back.
        assert_eq!(Setups::from_json(&setups.to_json()), setups);
        // The middle kept: nothing left for that wallpaper.
        setups.remember(a, true, Frame::CENTRED);
        assert!(setups.framings.is_empty());
    }

    #[test]
    fn framings_kept_by_screen_move_to_the_wallpaper_shown() {
        let mut setups = Setups::from_json(&json!({"screens": {
            "DP-1": {"wallpaper": "/wallpapers/a"},
            "DP-2": {"frame": {"x": 0.448, "y": 0.5, "zoom": 1.0}},
            "HDMI-A-1": {"frame": {"x": 0.2, "y": 0.5, "zoom": 1.0}},
        }}));
        // Not moved yet: each screen keeps its own framing, whatever it shows.
        assert_eq!(setups.frame_for("DP-2", Path::new("/wallpapers/z"), true).x, 0.448);
        let shape = |c: &str| match c {
            "DP-2" => Some(true),
            _ => None,
        };
        assert!(setups.migrate(Some(Path::new("/wallpapers/started")), shape));
        // DP-2 showed the wallpaper Wallora was started with: its framing is that one's now.
        assert_eq!(setups.remembered(Path::new("/wallpapers/started"), true).map(|f| f.x), Some(0.448));
        assert_eq!(setups.frame_for("DP-2", Path::new("/wallpapers/z"), true), Frame::CENTRED);
        // A screen whose shape is not known keeps its own.
        assert_eq!(setups.frame("HDMI-A-1").x, 0.2);
        assert!(!setups.migrate(Some(Path::new("/wallpapers/started")), shape));
    }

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
