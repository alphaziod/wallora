//! The user's wallpaper library: every Wallpaper Engine wallpaper found on disk.
//!
//! Three kinds of folders are read, in this order (an id found twice is kept once, the first time):
//! 1. Steam's Workshop folders for Wallpaper Engine (app 431960), in every Steam library: what the
//!    user subscribed to through Steam. Wallora only reads them; Steam manages them.
//! 2. Wallora's own Workshop folder, filled by steamcmd when the user adds wallpapers in Wallora.
//! 3. Extra folders from `WALLORA_LIBRARY_DIRS` (colon-separated), e.g. test wallpapers.
//!
//! Each wallpaper is a folder holding a `project.json`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Wallpaper Engine's Steam app id.
pub const APP_ID: &str = "431960";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scene,
    Video,
    Web,
    Application,
    Unknown,
}

impl Kind {
    fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "scene" => Kind::Scene,
            "video" => Kind::Video,
            "web" => Kind::Web,
            "application" => Kind::Application,
            _ => Kind::Unknown,
        }
    }

    /// French label shown in the interface.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Scene => "Scène",
            Kind::Video => "Vidéo",
            Kind::Web => "Web",
            Kind::Application => "Application",
            Kind::Unknown => "Inconnu",
        }
    }

    /// Whether Wallora can play it today.
    pub fn supported(self) -> bool {
        matches!(self, Kind::Scene | Kind::Video)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Steam's Workshop folder (subscribed through Steam).
    Steam,
    /// Wallora's Workshop folder (downloaded by Wallora through steamcmd).
    Wallora,
    /// A folder named in `WALLORA_LIBRARY_DIRS`.
    Local,
}

#[derive(Debug, Clone)]
pub struct Wallpaper {
    /// Workshop id, or the folder name for local wallpapers.
    pub id: String,
    pub dir: PathBuf,
    pub title: String,
    pub kind: Kind,
    pub preview: Option<PathBuf>,
    pub tags: Vec<String>,
    /// "Everyone", "Questionable", "Mature" as written by Wallpaper Engine.
    pub rating: Option<String>,
    pub source: Source,
}

/// Reads one wallpaper folder; `None` when it has no readable `project.json`.
pub fn read_wallpaper(dir: &Path, source: Source) -> Option<Wallpaper> {
    let text = std::fs::read_to_string(dir.join("project.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let id = dir.file_name()?.to_string_lossy().into_owned();
    let str_of = |k: &str| json.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let preview = str_of("preview").map(|p| dir.join(p)).filter(|p| p.is_file());
    Some(Wallpaper {
        title: str_of("title").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| id.clone()),
        kind: str_of("type").map(|t| Kind::parse(&t)).unwrap_or(Kind::Unknown),
        preview,
        tags: json
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        rating: str_of("contentrating"),
        id,
        dir: dir.to_owned(),
        source,
    })
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Wallora's data folder (`$XDG_DATA_HOME/wallora`).
pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
        .join("wallora")
}

/// Where steamcmd puts the Workshop items Wallora downloads (`+force_install_dir` = `data_dir()/steam`).
pub fn wallora_workshop_dir() -> PathBuf {
    data_dir().join("steam/steamapps/workshop/content").join(APP_ID)
}

/// Every Steam library folder (from `libraryfolders.vdf`), the main one first.
pub fn steam_libraries() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for steam in [home().join(".local/share/Steam"), home().join(".steam/steam")] {
        let vdf = steam.join("steamapps/libraryfolders.vdf");
        let Ok(text) = std::fs::read_to_string(&vdf) else { continue };
        roots.push(steam.clone());
        for line in text.lines() {
            let mut parts = line.split('"').filter(|p| !p.trim().is_empty());
            if parts.next() == Some("path")
                && let Some(p) = parts.next()
            {
                roots.push(PathBuf::from(p));
            }
        }
    }
    let mut seen = HashSet::new();
    roots.retain(|r| seen.insert(r.canonicalize().unwrap_or_else(|_| r.clone())));
    roots
}

/// The folders scanned, with their source, in priority order.
pub fn folders() -> Vec<(PathBuf, Source)> {
    let mut out: Vec<(PathBuf, Source)> = steam_libraries()
        .into_iter()
        .map(|l| (l.join("steamapps/workshop/content").join(APP_ID), Source::Steam))
        .collect();
    out.push((wallora_workshop_dir(), Source::Wallora));
    if let Some(extra) = std::env::var_os("WALLORA_LIBRARY_DIRS") {
        out.extend(std::env::split_paths(&extra).map(|p| (p, Source::Local)));
    }
    out
}

/// Every wallpaper in `folders`, sorted by title; an id already seen is skipped.
pub fn scan_folders(folders: &[(PathBuf, Source)]) -> Vec<Wallpaper> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (folder, source) in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            if let Some(w) = read_wallpaper(&dir, *source)
                && seen.insert(w.id.clone())
            {
                out.push(w);
            }
        }
    }
    out.sort_by_cached_key(|w| w.title.to_lowercase());
    out
}

/// The whole library.
pub fn scan() -> Vec<Wallpaper> {
    scan_folders(&folders())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> PathBuf {
        home().join("Documents/reverse/wallpaper-engine/echantillons")
    }

    #[test]
    fn reads_the_test_wallpapers() {
        if !samples().is_dir() {
            return;
        }
        let all = scan_folders(&[(samples(), Source::Local)]);
        assert_eq!(all.len(), 17, "17 test wallpapers");
        for w in &all {
            assert!(!w.title.is_empty());
            assert_ne!(w.kind, Kind::Unknown, "{}", w.id);
            assert!(w.preview.is_some(), "preview of {}", w.id);
        }
        // An id found in two folders is kept once.
        let twice = scan_folders(&[(samples(), Source::Local), (samples(), Source::Wallora)]);
        assert_eq!(twice.len(), 17);
        assert!(twice.iter().all(|w| w.source == Source::Local));
    }

    #[test]
    fn kinds() {
        assert_eq!(Kind::parse("Scene"), Kind::Scene);
        assert_eq!(Kind::parse("video"), Kind::Video);
        assert!(!Kind::Web.supported());
    }
}
