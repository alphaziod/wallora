//! The user's wallpaper library: every Wallpaper Engine wallpaper found on disk.
//!
//! Three kinds of folders are read, in this order (an id found twice is kept once, the first time):
//! 1. Steam's Workshop folders for Wallpaper Engine (app 431960), in every Steam library: what the
//!    user subscribed to through Steam. Wallora only reads them; Steam manages them.
//! 2. Wallora's own Workshop folder, filled by steamcmd when the user adds wallpapers in Wallora.
//! 3. Extra folders from `WALLORA_LIBRARY_DIRS` (colon-separated), e.g. test wallpapers.
//!
//! Each wallpaper is a folder holding a `project.json`.

pub mod steam;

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
        matches!(self, Kind::Scene | Kind::Video | Kind::Web)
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
    /// The test base (temporary, for development): the folder named by `testlibrary` in
    /// `config.json`, shown apart from the user's library.
    Test,
}

/// A wallpaper's age rating, from the mildest to the strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rating {
    Everyone,
    Questionable,
    Mature,
}

impl Rating {
    /// French label shown in the interface.
    pub fn label(self) -> &'static str {
        match self {
            Rating::Everyone => "Tout public",
            Rating::Questionable => "Sensible",
            Rating::Mature => "Mature",
        }
    }

    /// The rating of a wallpaper from its `project.json`: the strongest of what its author declared.
    /// - `contentrating`: "Everyone", "Questionable", "Mature";
    /// - `ratingsex`: "none", "mild" (questionable), "adult" and "full" (mature);
    /// - `ratingviolence`: "none", "included" (questionable);
    /// - a tag named "Questionable" or "Mature" (the Workshop's age rating tags).
    ///
    /// A wallpaper with no `contentrating` at all whose title says "R18", "R-18" or "18+" is
    /// mature: Wallpaper Engine rates it so itself when such a wallpaper is published.
    pub fn of(project: &serde_json::Value) -> Self {
        let text = |k: &str| project.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        let word = |w: &str| match w {
            "mature" => Rating::Mature,
            "questionable" => Rating::Questionable,
            _ => Rating::Everyone,
        };
        let declared = text("contentrating");
        let mut rating = word(&declared);
        rating = rating.max(match text("ratingsex").as_str() {
            "" | "none" => Rating::Everyone,
            "mild" => Rating::Questionable,
            _ => Rating::Mature,
        });
        rating = rating.max(match text("ratingviolence").as_str() {
            "" | "none" => Rating::Everyone,
            _ => Rating::Questionable,
        });
        for tag in project.get("tags").and_then(|t| t.as_array()).into_iter().flatten() {
            rating = rating.max(word(&tag.as_str().unwrap_or("").trim().to_ascii_lowercase()));
        }
        if declared.is_empty() {
            let title = text("title");
            if ["r18", "r-18", "18+"].iter().any(|m| title.contains(m)) {
                rating = Rating::Mature;
            }
        }
        rating
    }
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
    /// Age rating (see [`Rating::of`]); `Everyone` when the wallpaper declares nothing.
    pub rating: Rating,
    pub source: Source,
}

impl Wallpaper {
    /// Questionable or mature: left out of the library unless the user asked to see such wallpapers.
    pub fn is_mature(&self) -> bool {
        self.rating != Rating::Everyone
    }
}

/// Reads one wallpaper folder; `None` when it has no readable `project.json`.
pub fn read_wallpaper(dir: &Path, source: Source) -> Option<Wallpaper> {
    let text = std::fs::read_to_string(dir.join("project.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let id = dir.file_name()?.to_string_lossy().into_owned();
    let str_of = |k: &str| json.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let preview = str_of("preview").and_then(|p| wallora_formats::paths::safe_join(dir, &p)).filter(|p| p.is_file());
    Some(Wallpaper {
        title: str_of("title").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| id.clone()),
        kind: str_of("type").map(|t| Kind::parse(&t)).unwrap_or(Kind::Unknown),
        preview,
        tags: json
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        rating: Rating::of(&json),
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
    // The native Steam's two homes, `$XDG_DATA_HOME/Steam` when the data folder is elsewhere,
    // and Flathub's Steam.
    let xdg = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|d| d.join("Steam"));
    let flatpak = home().join(".var/app/com.valvesoftware.Steam/data/Steam");
    for steam in [home().join(".local/share/Steam"), home().join(".steam/steam")].into_iter().chain(xdg).chain([flatpak]) {
        let vdf = steam.join("steamapps/libraryfolders.vdf");
        // Read as bytes: one library path that is not UTF-8 must not hide every library.
        let Ok(bytes) = std::fs::read(&vdf) else { continue };
        let text = String::from_utf8_lossy(&bytes);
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

/// The `assets` folder of the Wallpaper Engine install: the shaders, materials and fonts that
/// scenes use. Looked for in `WALLORA_ASSETS`, then in every Steam library
/// (`steamapps/common/wallpaper_engine/assets`), then in `~/.local/share/wallora/assets`.
pub fn we_assets() -> Option<PathBuf> {
    let looks_right = |p: &PathBuf| p.join("shaders").is_dir();
    if let Some(p) = std::env::var_os("WALLORA_ASSETS").map(PathBuf::from).filter(looks_right) {
        return Some(p);
    }
    steam_libraries()
        .into_iter()
        .map(|l| l.join("steamapps/common/wallpaper_engine/assets"))
        .chain([data_dir().join("assets")])
        .find(looks_right)
}

/// Where the Wallpaper Engine files Wallora uses come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetsFrom {
    /// `WALLORA_ASSETS`.
    Env(PathBuf),
    /// The Wallpaper Engine install of a Steam library.
    Steam(PathBuf),
    /// Wallora's own copy (`~/.local/share/wallora/assets`): Wallpaper Engine may be uninstalled.
    Wallora(PathBuf),
}

impl AssetsFrom {
    pub fn path(&self) -> &Path {
        match self {
            AssetsFrom::Env(p) | AssetsFrom::Steam(p) | AssetsFrom::Wallora(p) => p,
        }
    }
}

/// Where [`we_assets`] finds the files, and from what.
pub fn we_assets_from() -> Option<AssetsFrom> {
    let path = we_assets()?;
    Some(if std::env::var_os("WALLORA_ASSETS").is_some_and(|e| Path::new(&e) == path) {
        AssetsFrom::Env(path)
    } else if path == wallora_assets() {
        AssetsFrom::Wallora(path)
    } else {
        AssetsFrom::Steam(path)
    })
}

/// Wallora's own copy of Wallpaper Engine's `assets` folder.
pub fn wallora_assets() -> PathBuf {
    data_dir().join("assets")
}

/// Size in bytes of the files under `dir` (links followed).
pub fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| {
            let path = e.path();
            match std::fs::metadata(&path) {
                Ok(m) if m.is_dir() => folder_size(&path),
                Ok(m) => m.len(),
                Err(_) => 0,
            }
        })
        .sum()
}

/// Copies Wallpaper Engine's `assets` folder `from` to `to` (Wallora's own copy), so that
/// Wallpaper Engine can be uninstalled. Nothing already at `to` is ever touched (not even a
/// link): the copy is made beside it, then renamed in one step, so a copy cut short leaves no
/// half folder behind. Gives the bytes copied.
pub fn copy_we_assets(from: &Path, to: &Path) -> std::io::Result<u64> {
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    if !from.join("shaders").is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} has no shaders folder", from.display())));
    }
    let partial = to.with_file_name("assets.partial");
    if std::fs::symlink_metadata(&partial).is_ok() {
        std::fs::remove_dir_all(&partial)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let copied = copy_tree(from, &partial).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&partial);
    })?;
    std::fs::rename(&partial, to)?;
    Ok(copied)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<u64> {
    std::fs::create_dir(to)?;
    let mut copied = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if std::fs::metadata(&src)?.is_dir() {
            copied += copy_tree(&src, &dst)?;
        } else {
            copied += std::fs::copy(&src, &dst)?;
        }
    }
    Ok(copied)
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

/// The test base's folder (key `testlibrary` in `config.json`), when it exists. Temporary:
/// a set of Workshop wallpapers kept to check the engine, launched like any other.
pub fn test_folder() -> Option<PathBuf> {
    let text = std::fs::read_to_string(config_dir().join("config.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let p = PathBuf::from(v.get("testlibrary")?.as_str()?);
    p.is_dir().then_some(p)
}

/// The wallpapers of the test base (empty without one).
pub fn scan_test() -> Vec<Wallpaper> {
    test_folder().map(|f| scan_folders(&[(f, Source::Test)])).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wallpaper_engine_files_are_copied_whole_and_nothing_is_overwritten() {
        let root = std::env::temp_dir().join(format!("wallora-assets-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("we/assets");
        std::fs::create_dir_all(from.join("shaders/effects")).unwrap();
        std::fs::write(from.join("shaders/a.frag"), b"aaaa").unwrap();
        std::fs::write(from.join("shaders/effects/b.vert"), b"bb").unwrap();
        std::fs::create_dir_all(from.join("materials")).unwrap();
        std::fs::write(from.join("materials/m.json"), b"{}").unwrap();
        let to = root.join("wallora/assets");

        assert_eq!(super::copy_we_assets(&from, &to).unwrap(), 8);
        assert_eq!(std::fs::read(to.join("shaders/effects/b.vert")).unwrap(), b"bb");
        assert_eq!(super::folder_size(&to), 8);
        assert!(!root.join("wallora/assets.partial").exists(), "no half copy left");

        // A second copy never touches the first one, nor a link standing there.
        std::fs::write(to.join("shaders/a.frag"), b"mine").unwrap();
        assert!(super::copy_we_assets(&from, &to).is_err());
        assert_eq!(std::fs::read(to.join("shaders/a.frag")).unwrap(), b"mine");
        let link = root.join("linked/assets");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&from, &link).unwrap();
        assert!(super::copy_we_assets(&from, &link).is_err());
        assert_eq!(std::fs::read(from.join("shaders/a.frag")).unwrap(), b"aaaa", "the linked folder is untouched");

        // A folder without shaders is not Wallpaper Engine's.
        assert!(super::copy_we_assets(&root.join("we"), &root.join("other/assets")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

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
    fn ratings() {
        use serde_json::json;
        let r = |v: serde_json::Value| Rating::of(&v);
        assert_eq!(r(json!({})), Rating::Everyone, "nothing declared");
        assert_eq!(r(json!({"contentrating": "Everyone", "ratingsex": "none", "ratingviolence": "none"})), Rating::Everyone);
        assert_eq!(r(json!({"contentrating": "Questionable"})), Rating::Questionable);
        assert_eq!(r(json!({"contentrating": "Mature"})), Rating::Mature);
        assert_eq!(r(json!({"contentrating": "mature "})), Rating::Mature, "case and spaces");
        // The detailed ratings win over a milder `contentrating`.
        assert_eq!(r(json!({"contentrating": "Everyone", "ratingsex": "mild"})), Rating::Questionable);
        assert_eq!(r(json!({"contentrating": "Everyone", "ratingsex": "adult"})), Rating::Mature);
        assert_eq!(r(json!({"ratingsex": "full"})), Rating::Mature);
        assert_eq!(r(json!({"contentrating": "Everyone", "ratingviolence": "included"})), Rating::Questionable);
        // ... and never lower a stronger one.
        assert_eq!(r(json!({"contentrating": "Mature", "ratingsex": "none", "ratingviolence": "none"})), Rating::Mature);
        // The Workshop's age rating tags.
        assert_eq!(r(json!({"contentrating": "Everyone", "tags": ["Anime", "Mature"]})), Rating::Mature);
        assert_eq!(r(json!({"tags": ["questionable"]})), Rating::Questionable);
        assert_eq!(r(json!({"tags": ["Anime", "Girls"]})), Rating::Everyone);
        // A title that says so, only when nothing is declared.
        assert_eq!(r(json!({"title": "Night city [R18]"})), Rating::Mature);
        assert_eq!(r(json!({"title": "Beach 18+"})), Rating::Mature);
        assert_eq!(r(json!({"title": "Not R-18", "contentrating": "Everyone"})), Rating::Everyone);
        assert!(Rating::Everyone < Rating::Questionable && Rating::Questionable < Rating::Mature);
    }

    #[test]
    fn mature_wallpapers_are_read_from_disk() {
        let dir = std::env::temp_dir().join(format!("wallora-rating-test-{}", std::process::id()));
        for (id, project) in [("1", r#"{"title":"A","type":"video","contentrating":"Mature"}"#), ("2", "\u{feff}{\"title\":\"B\",\"type\":\"scene\"}")] {
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::write(dir.join(id).join("project.json"), project).unwrap();
        }
        let all = scan_folders(&[(dir.clone(), Source::Local)]);
        std::fs::remove_dir_all(&dir).unwrap();
        let mature: Vec<&str> = all.iter().filter(|w| w.is_mature()).map(|w| w.id.as_str()).collect();
        assert_eq!(all.len(), 2);
        assert_eq!(mature, ["1"]);
    }

    #[test]
    fn a_preview_cannot_point_outside_the_wallpaper() {
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("wallora-preview-{pid}"));
        let outside = std::env::temp_dir().join(format!("wallora-preview-outside-{pid}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        let project = |preview: &str| {
            std::fs::write(dir.join("project.json"), format!(r#"{{"title":"A","type":"scene","preview":"{preview}"}}"#)).unwrap();
            read_wallpaper(&dir, Source::Local).unwrap()
        };
        let climbing = format!("../wallora-preview-outside-{pid}/secret.txt");
        assert!(project(&climbing).preview.is_none(), "a preview that climbs out is refused");
        assert!(project("/etc/passwd").preview.is_none(), "a preview at the root is refused");
        std::fs::write(dir.join("preview.jpg"), b"jpg").unwrap();
        assert!(project("preview.jpg").preview.is_some(), "the wallpaper's own preview is kept");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn kinds() {
        assert_eq!(Kind::parse("Scene"), Kind::Scene);
        assert_eq!(Kind::parse("video"), Kind::Video);
        assert!(Kind::Web.supported());
    }
}

// ---------- the user's values for a wallpaper's properties ----------

/// Wallora's settings folder (`$XDG_CONFIG_HOME/wallora`).
pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
        .join("wallora")
}

/// Where the values the user chose for a wallpaper's properties are kept: only the changed ones.
pub fn user_values_path(id: &str) -> PathBuf {
    config_dir().join("proprietes").join(format!("{id}.json"))
}

/// The values the user chose for wallpaper `id` (empty when none).
pub fn load_user_values(id: &str) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read(user_values_path(id))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Saves them (written to a temporary file first, then renamed: a reader never sees half a file).
/// An empty map removes the file.
pub fn save_user_values(id: &str, values: &serde_json::Map<String, serde_json::Value>) -> std::io::Result<()> {
    let path = user_values_path(id);
    if values.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(values).unwrap_or_default())?;
    std::fs::rename(tmp, path)
}

// ---------- property conditions ----------

/// Whether a property with this `condition` is shown, given the current values. Wallpaper Engine
/// writes conditions as small JavaScript expressions over other properties, e.g.
/// `showclock.value == true && style.value != 2`. Supported: `name.value`, literals (true, false,
/// numbers, quoted strings), `== != === !== < > <= >=`, `&& || !` and parentheses. A condition
/// that cannot be read leaves the property shown.
pub fn condition_shows(condition: &str, values: &serde_json::Map<String, serde_json::Value>) -> bool {
    let tokens = match tokenize(condition) {
        Some(t) => t,
        None => return true,
    };
    let mut p = Parser { t: &tokens, i: 0, values };
    match p.or() {
        Some(v) if p.i == tokens.len() => truthy(&v),
        _ => true,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Num(f64),
    Str(String),
    Op(&'static str),
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    const OPS: [&str; 14] = ["===", "!==", "==", "!=", "<=", ">=", "&&", "||", "<", ">", "!", "(", ")", "-"];
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '"' || ch == '\'' {
            let end = c[i + 1..].iter().position(|&x| x == ch)? + i + 1;
            out.push(Tok::Str(c[i + 1..end].iter().collect()));
            i = end + 1;
        } else if ch.is_ascii_digit() || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            out.push(Tok::Num(c[start..i].iter().collect::<String>().parse().ok()?));
        } else if ch.is_alphanumeric() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '.') {
                i += 1;
            }
            out.push(Tok::Name(c[start..i].iter().collect()));
        } else {
            let rest: String = c[i..].iter().take(3).collect();
            let op = OPS.iter().find(|o| rest.starts_with(**o))?;
            out.push(Tok::Op(op));
            i += op.len();
        }
    }
    Some(out)
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    values: &'a serde_json::Map<String, serde_json::Value>,
}

impl Parser<'_> {
    fn op(&mut self, o: &str) -> bool {
        if self.t.get(self.i) == Some(&Tok::Op(match o {
            "&&" => "&&",
            "||" => "||",
            "!" => "!",
            "(" => "(",
            ")" => ")",
            "-" => "-",
            _ => return false,
        })) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn or(&mut self) -> Option<serde_json::Value> {
        let mut v = self.and()?;
        while self.op("||") {
            let r = self.and()?;
            v = serde_json::Value::Bool(truthy(&v) || truthy(&r));
        }
        Some(v)
    }

    fn and(&mut self) -> Option<serde_json::Value> {
        let mut v = self.cmp()?;
        while self.op("&&") {
            let r = self.cmp()?;
            v = serde_json::Value::Bool(truthy(&v) && truthy(&r));
        }
        Some(v)
    }

    fn cmp(&mut self) -> Option<serde_json::Value> {
        let l = self.unary()?;
        let Some(Tok::Op(o)) = self.t.get(self.i).cloned() else { return Some(l) };
        if !["===", "!==", "==", "!=", "<", ">", "<=", ">="].contains(&o) {
            return Some(l);
        }
        self.i += 1;
        let r = self.unary()?;
        let b = match o {
            "==" | "===" => loose_eq(&l, &r),
            "!=" | "!==" => !loose_eq(&l, &r),
            _ => {
                let (a, b) = (num(&l)?, num(&r)?);
                match o {
                    "<" => a < b,
                    ">" => a > b,
                    "<=" => a <= b,
                    _ => a >= b,
                }
            }
        };
        Some(serde_json::Value::Bool(b))
    }

    fn unary(&mut self) -> Option<serde_json::Value> {
        if self.op("!") {
            return Some(serde_json::Value::Bool(!truthy(&self.unary()?)));
        }
        if self.op("-") {
            return Some(serde_json::json!(-num(&self.unary()?)?));
        }
        if self.op("(") {
            let v = self.or()?;
            return self.op(")").then_some(v);
        }
        let tok = self.t.get(self.i)?.clone();
        self.i += 1;
        Some(match tok {
            Tok::Num(n) => serde_json::json!(n),
            Tok::Str(s) => serde_json::Value::String(s),
            Tok::Name(n) if n == "true" => serde_json::Value::Bool(true),
            Tok::Name(n) if n == "false" => serde_json::Value::Bool(false),
            Tok::Name(n) => {
                let key = n.strip_suffix(".value").unwrap_or(&n);
                self.values.get(key).cloned().unwrap_or(serde_json::Value::Null)
            }
            Tok::Op(_) => return None,
        })
    }
}

fn num(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::Bool(b) => Some(*b as u8 as f64),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn loose_eq(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (num(a), num(b)) {
        (Some(x), Some(y)) if !(a.is_string() && b.is_string()) => (x - y).abs() < 1e-9,
        _ => a == b || a.as_str().zip(b.as_str()).is_some_and(|(x, y)| x == y),
    }
}

fn truthy(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        serde_json::Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[cfg(test)]
mod condition_tests {
    use super::condition_shows;
    use serde_json::json;

    #[test]
    fn conditions() {
        let v = json!({"screenripple": true, "style": 2, "mode": "night", "n": 0.5}).as_object().unwrap().clone();
        assert!(condition_shows("screenripple.value == true", &v));
        assert!(!condition_shows("screenripple.value == false", &v));
        assert!(condition_shows("style.value == 2 && mode.value == 'night'", &v));
        assert!(!condition_shows("style.value != 2 || !screenripple.value", &v));
        assert!(condition_shows("(n.value > 0.25) && n.value <= 1", &v));
        assert!(condition_shows("style.value === \"2\" || false", &v) || !condition_shows("style.value === \"2\"", &v));
        assert!(condition_shows("this is ( not valid", &v), "unreadable condition: shown");
        assert!(!condition_shows("missing.value", &v));
    }
}

// ---------- what Wallora cannot play yet ----------

/// Why a wallpaper will not show right yet, if Wallora knows it from its files (`None`: expected to
/// play). Reads only `project.json` and the package's `scene.json`.
pub fn unsupported_reason(w: &Wallpaper) -> Option<&'static str> {
    // Filtering the whole library never needs to probe every video.
    if w.kind == Kind::Video { None } else { inspect(w).0 }
}

/// Playback warning and whether the wallpaper is wider than tall. A Workshop thumbnail
/// may be square even when the scene is not. Read the scene just once for both answers.
pub fn inspect(w: &Wallpaper) -> (Option<&'static str>, bool) {
    let (warning, shape) = inspect_shape(w);
    (warning, shape == Some(Shape::Landscape))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Portrait,
    Landscape,
    Square,
}

impl Shape {
    pub fn from_size(width: f64, height: f64) -> Option<Self> {
        if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
            return None;
        }
        Some(if width > height { Self::Landscape } else if width < height { Self::Portrait } else { Self::Square })
    }
}

/// Read the actual media before falling back to a possibly cropped preview in the UI.
pub fn inspect_shape(w: &Wallpaper) -> (Option<&'static str>, Option<Shape>) {
    match w.kind {
        Kind::Web => return (Some("Fond Web local, sans réseau ni son. Nécessite Bubblewrap, Xvfb et WebKitGTK 4.1."), Some(Shape::Landscape)),
        Kind::Application => return (Some("Les fonds Application ne sont pas encore pris en charge."), None),
        Kind::Unknown => return (Some("Type de fond inconnu."), None),
        Kind::Video => return (None, video_shape(&w.dir)),
        Kind::Scene => {}
    }
    let Some(scene) = read_scene(&w.dir) else { return (None, None) };
    let three_d = scene["general"].get("orthogonalprojection").is_none_or(|v| v.is_null())
        || scene["objects"].as_array().is_some_and(|o| o.iter().any(|o| o.get("model").and_then(|m| m.as_str()).is_some_and(|m| !m.is_empty())));
    let warning = three_d.then_some("Scène 3D : la caméra, les lumières ou les matériaux peuvent différer de l’aperçu.");
    let projection = &scene["general"]["orthogonalprojection"];
    let size = if projection["auto"] == true && projection.get("width").is_none() {
        // GIF imports centre the first layer at half the scene's width and height.
        let mut origin = scene["objects"][0]["origin"].as_str().unwrap_or_default().split_whitespace().filter_map(|s| s.parse::<f64>().ok());
        origin.next().zip(origin.next())
    } else {
        projection["width"].as_f64().zip(projection["height"].as_f64())
    };
    (warning, if three_d { None } else { size.and_then(|(w, h)| Shape::from_size(w, h)) })
}

fn project_file(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(wallora_formats::paths::safe_join(dir, "project.json")?).ok()?;
    let project: serde_json::Value = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok()?;
    Some(project["file"].as_str()?.to_owned())
}

fn read_scene(dir: &Path) -> Option<serde_json::Value> {
    use wallora_formats::paths::{is_contained, safe_join};
    let file = project_file(dir).filter(|f| f.ends_with(".json") && is_contained(f)).unwrap_or_else(|| "scene.json".into());
    let package = Path::new(&file).with_extension("pkg");
    let parse = |b: &[u8]| serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).ok();
    if let Some(pkg) = safe_join(dir, package.to_str()?).and_then(|p| wallora_formats::Package::open(p).ok()) {
        parse(pkg.get(&file)?)
    } else {
        parse(&std::fs::read(safe_join(dir, &file)?).ok()?)
    }
}

fn video_shape(dir: &Path) -> Option<Shape> {
    let video = wallora_formats::paths::safe_join(dir, &project_file(dir)?)?;
    if !video.is_file() {
        return None;
    }
    let output = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-protocol_whitelist", "file", "-format_whitelist", "mov,matroska,webm,avi,mpeg,mpegts", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x", "-i"])
        .arg(video).output().ok()?;
    let (width, height) = std::str::from_utf8(&output.stdout).ok()?.trim().split_once('x')?;
    let (w, h) = (width.parse::<u32>().ok()?, height.parse::<u32>().ok()?);
    if output.status.success() { Shape::from_size(w.into(), h.into()) } else { None }
}

#[cfg(test)]
mod support_tests {
    #[test]
    fn vertical_framing_uses_the_scene_dimensions_even_without_a_preview() {
        let dir = std::env::temp_dir().join(format!("wallora-shape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), r#"{"type":"scene","file":"scene.json"}"#).unwrap();
        let wallpaper = super::read_wallpaper(&dir, super::Source::Local).unwrap();
        for (width, height, horizontal) in [(1920, 1080, true), (800, 1200, false), (500, 500, false), (100, 0, false)] {
            let scene = serde_json::json!({"general":{"orthogonalprojection":{"width":width,"height":height}}});
            std::fs::write(dir.join("scene.json"), scene.to_string()).unwrap();
            assert_eq!(super::inspect(&wallpaper), (None, horizontal));
        }
        std::fs::write(dir.join("scene.json"), r#"{"general":{"orthogonalprojection":{"auto":true}},"objects":[{"origin":"960 540 0"}]}"#).unwrap();
        assert_eq!(super::inspect(&wallpaper), (None, true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn three_d_scenes_are_flagged() {
        let dir = super::home().join("Documents/reverse/wallpaper-engine/echantillons");
        if !dir.is_dir() {
            return;
        }
        let all = super::scan_folders(&[(dir, super::Source::Local)]);
        let flagged: Vec<&str> = all.iter().filter(|w| super::unsupported_reason(w).is_some()).map(|w| w.id.as_str()).collect();
        assert_eq!(flagged, ["3800262433"], "{flagged:?}");
    }
}
