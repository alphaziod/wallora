//! Which wallpaper each screen shows, and the part of the picture it shows.
//!
//! The setups themselves are read by `wallora-desktop` (`~/.config/wallora/screens.json`):
//! a screen may name a wallpaper of its own, a framing, or both. This module turns them
//! into what the player does with them: the folder each screen shows, the screens that
//! share one wallpaper (one set of layers for them all), and when the file must be read
//! again.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use wallora_desktop::assign::Setups;
use wallora_scene::framing::Frame;

/// What a screen shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The connector of the screen: the key of its setup.
    pub connector: String,
    /// The key of the folder of the wallpaper the screen shows.
    pub folder: PathBuf,
    /// The part of the picture the screen shows.
    pub frame: Frame,
}

/// The identity of a wallpaper folder: its real path, so that one folder named two ways
/// (a relative path, a link) is one wallpaper and not two.
pub fn key(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// The folder each screen asks for: the wallpaper of its own setup, or the one the player
/// was started with for the screens that have none.
pub fn wanted(setups: &Setups, connectors: &[String], started_with: &Path) -> Vec<(String, PathBuf)> {
    connectors.iter().map(|connector| (connector.clone(), key(setups.wallpaper(connector, started_with)))).collect()
}

/// What the screens show: the folder each one really shows, and the frame it shows it with
/// (the framing kept for that wallpaper on a screen of its shape; `portrait` says the shape
/// of a screen). A screen whose wallpaper is not available (it could not be loaded) shows
/// the one the player was started with; the other screens are not touched.
pub fn plan(setups: &Setups, screens: &[(String, PathBuf)], default: &Path, available: &dyn Fn(&Path) -> bool, portrait: &dyn Fn(&str) -> bool) -> Vec<Shown> {
    screens
        .iter()
        .map(|(connector, wanted)| {
            let folder = if available(wanted) { wanted.clone() } else { default.to_path_buf() };
            let frame = setups.frame_for(connector, &folder, portrait(connector));
            Shown { connector: connector.clone(), folder, frame }
        })
        .collect()
}

/// The screens grouped by the wallpaper they show: one group per distinct folder, in the
/// order the screens were given. The screens of one group share one wallpaper, and its
/// layers are built once for them all.
pub fn groups(shown: &[Shown]) -> Vec<(PathBuf, Vec<String>)> {
    let mut out: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for s in shown {
        match out.iter_mut().find(|(folder, _)| folder == &s.folder) {
            Some((_, connectors)) => connectors.push(s.connector.clone()),
            None => out.push((s.folder.clone(), vec![s.connector.clone()])),
        }
    }
    out
}

/// Whether the setups file must be read again: its date changed since the last read (the
/// file appeared, was written again, or went away).
pub fn must_read(seen: Option<SystemTime>, now: Option<SystemTime>) -> bool {
    seen != now
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use wallora_desktop::assign::Setup;

    /// The setup of a screen: a wallpaper of its own, and a framing.
    fn setup(wallpaper: Option<&str>, frame: Frame) -> Setup {
        Setup { wallpaper: wallpaper.map(PathBuf::from), frame, ..Default::default() }
    }

    /// The setups of three screens: one with a wallpaper of its own, one with only a
    /// framing, one with both.
    fn setups() -> Setups {
        Setups {
            screens: BTreeMap::from([
                ("DP-1".to_string(), setup(Some("/wallpapers/two"), Frame::CENTRED)),
                ("DP-2".to_string(), setup(None, Frame { x: 0.2, y: 0.5, zoom: 1.5 })),
                ("HDMI-A-1".to_string(), setup(Some("/wallpapers/three"), Frame::CENTRED)),
            ]),
            framings: BTreeMap::new(),
        }
    }

    fn connectors() -> Vec<String> {
        vec!["DP-1".to_string(), "DP-2".to_string(), "HDMI-A-1".to_string()]
    }

    #[test]
    fn each_screen_shows_the_wallpaper_of_its_own_setup() {
        let setups = setups();
        let asked = wanted(&setups, &connectors(), Path::new("/wallpapers/one"));
        // The screen with a wallpaper of its own shows it.
        assert_eq!(asked[0].1, PathBuf::from("/wallpapers/two"));
        // The screen without one shows the wallpaper the player was started with.
        assert_eq!(asked[1].1, PathBuf::from("/wallpapers/one"));
        assert_eq!(asked[2].1, PathBuf::from("/wallpapers/three"));
    }

    #[test]
    fn a_screen_without_a_setup_shows_the_wallpaper_the_player_was_started_with() {
        let setups = Setups::default();
        let asked = wanted(&setups, &["DP-9".to_string()], Path::new("/wallpapers/one"));
        assert_eq!(asked[0].1, PathBuf::from("/wallpapers/one"));
    }

    #[test]
    fn the_framing_of_a_screen_is_its_own() {
        let setups = setups();
        let asked = wanted(&setups, &connectors(), Path::new("/wallpapers/one"));
        let shown = plan(&setups, &asked, Path::new("/wallpapers/one"), &|_| true, &|_| false);
        // The screen whose setup has a framing shows that part of the picture.
        assert_eq!(shown[1].frame, Frame { x: 0.2, y: 0.5, zoom: 1.5 });
        // The screens whose setup has none show the middle of the picture.
        assert_eq!(shown[0].frame, Frame::CENTRED);
        assert_eq!(shown[2].frame, Frame::CENTRED);
    }

    #[test]
    fn the_screens_of_one_wallpaper_are_grouped() {
        let setups = setups();
        let asked = wanted(&setups, &connectors(), Path::new("/wallpapers/one"));
        let shown = plan(&setups, &asked, Path::new("/wallpapers/one"), &|_| true, &|_| false);
        // Three screens, three folders: one group each.
        assert_eq!(groups(&shown).len(), 3);
        // Two screens of the same folder are one group: one wallpaper, one set of layers.
        let setups = Setups { screens: BTreeMap::from([("DP-1".to_string(), setup(Some("/wallpapers/two"), Frame::CENTRED)), ("DP-3".to_string(), setup(Some("/wallpapers/two"), Frame::CENTRED))]), framings: BTreeMap::new() };
        let asked = wanted(&setups, &["DP-1".to_string(), "DP-3".to_string()], Path::new("/wallpapers/one"));
        let shown = plan(&setups, &asked, Path::new("/wallpapers/one"), &|_| true, &|_| false);
        let grouped = groups(&shown);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].0, PathBuf::from("/wallpapers/two"));
        assert_eq!(grouped[0].1, vec!["DP-1".to_string(), "DP-3".to_string()]);
    }

    #[test]
    fn a_wallpaper_that_cannot_be_loaded_leaves_the_other_screens_alone() {
        let setups = setups();
        let asked = wanted(&setups, &connectors(), Path::new("/wallpapers/one"));
        // The wallpaper of the first screen cannot be loaded.
        let shown = plan(&setups, &asked, Path::new("/wallpapers/one"), &|folder| folder != Path::new("/wallpapers/two"), &|_| false);
        // That screen shows the wallpaper the player was started with.
        assert_eq!(shown[0].folder, PathBuf::from("/wallpapers/one"));
        // The other screens are not touched.
        assert_eq!(shown[1].folder, PathBuf::from("/wallpapers/one"));
        assert_eq!(shown[2].folder, PathBuf::from("/wallpapers/three"));
    }

    #[test]
    fn the_setups_file_is_read_again_only_when_its_date_changed() {
        let now = SystemTime::UNIX_EPOCH;
        let later = now + std::time::Duration::from_secs(1);
        // The same date: nothing is read again.
        assert!(!must_read(Some(now), Some(now)));
        // Another date: the file is read again.
        assert!(must_read(Some(now), Some(later)));
        // The file appeared, then went away.
        assert!(must_read(None, Some(now)));
        assert!(must_read(Some(now), None));
        // No file at all: nothing to read.
        assert!(!must_read(None, None));
    }
}
