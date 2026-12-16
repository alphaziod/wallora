//! File lookup for a wallpaper: its package (or extracted folder) first, then the application's assets.

use std::borrow::Cow;
use std::path::PathBuf;
use wallora_formats::{paths, Package};
use crate::diagnostics::Resources;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub struct Assets {
    pub(crate) web: Option<crate::web::Page>,
    package: Option<Package>,
    dirs: Vec<PathBuf>,
    /// The wallpaper's own folder: its parent when the wallpaper is a `scene.pkg` file.
    root: Option<PathBuf>,
    /// Files made up in memory (the scene built for a video wallpaper); looked up first.
    virtual_files: std::collections::HashMap<String, Vec<u8>>,
    /// The scene's own name when it is not `scene.json` (project `file`, e.g. `gifscene.json`):
    /// `get("scene.json")` returns it.
    scene_file: Option<String>,
    auto_projection: bool,
    diagnostics: OnceLock<Mutex<Resources>>,
    /// The bytes this wallpaper may keep in memory (its decoded pictures), and what it keeps.
    ram: Arc<Meter>,
    /// This wallpaper's number: two wallpapers have two numbers, so a cache or a renderer
    /// that outlives one of them can tell that the wallpaper changed.
    id: u64,
    /// Whether the memory budget has already been said out loud (once per wallpaper).
    said: AtomicBool,
}

/// Bytes of decoded pictures a wallpaper may keep in memory (RAM).
///
/// The reference corpus (the 93 wallpapers of the Steam workshop 431960, played offscreen on
/// 2026-12-09) peaks at 1 122 MiB of resident memory for one wallpaper (3219908813), the
/// average being 203 MiB. This budget leaves every wallpaper of the corpus untouched, while a
/// wallpaper that declares dozens of 500 MiB textures (each of them under the per-texture
/// ceiling of `wallora-formats`) cannot take the machine down.
pub const RAM_BUDGET: u64 = 4 << 30;

/// Bytes a wallpaper may keep on the GPU (VRAM).
///
/// Same corpus, same day: the peak of GPU memory is 2 673 MiB for one wallpaper (1204132490)
/// on a card with 16 GiB. This budget leaves every wallpaper of the corpus untouched. Each
/// screen keeps its own copy of the textures, so a wallpaper shown on several screens takes
/// one budget per screen.
pub const VRAM_BUDGET: u64 = 4 << 30;

/// A counter of bytes, with the limit it may not pass.
///
/// The counter is shared by everything that holds the bytes of one wallpaper (the pictures a
/// cache keeps, the textures a renderer uploads), so the limit applies to their sum.
pub struct Meter {
    used: AtomicU64,
    limit: AtomicU64,
}

impl Meter {
    pub fn new(limit: u64) -> Self {
        Self { used: AtomicU64::new(0), limit: AtomicU64::new(limit) }
    }

    /// Takes `bytes` when they fit in the limit; false (and nothing taken) when they do not.
    pub fn take(&self, bytes: u64) -> bool {
        let mut used = self.used.load(Ordering::Relaxed);
        loop {
            if used.saturating_add(bytes) > self.limit.load(Ordering::Relaxed) {
                return false;
            }
            match self.used.compare_exchange_weak(used, used + bytes, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(current) => used = current,
            }
        }
    }

    /// Takes `bytes` whatever the limit: a buffer the renderer cannot do without (the
    /// screen's own picture) is always made, and the budget may be passed by it.
    pub fn force(&self, bytes: u64) {
        self.used.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Gives back the bytes of something that was freed.
    pub fn give_back(&self, bytes: u64) {
        let used = self.used.load(Ordering::Relaxed);
        self.used.fetch_sub(bytes.min(used), Ordering::Relaxed);
    }

    /// The bytes taken so far.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// The limit the counter may not pass.
    pub fn limit(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Changes the limit (the tests use a small one).
    pub fn set_limit(&self, limit: u64) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    /// Zeroes the counter: a new wallpaper starts at zero.
    pub fn reset(&self) {
        self.used.store(0, Ordering::Relaxed);
    }
}

/// Numbers the wallpapers: two wallpapers have two numbers, so a cache or a renderer that
/// outlives one of them can tell that the wallpaper changed.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Texture name of a video file played as a texture (`VIDEO_FILE` + absolute path).
pub const VIDEO_FILE: &str = "\0file:";

impl Assets {
    /// `wallpaper`: a `scene.pkg` file or an extracted folder; `shared`: the application's `assets/` folder.
    pub fn open(wallpaper: impl Into<PathBuf>, shared: Option<PathBuf>) -> std::io::Result<Self> {
        Self::open_scene(wallpaper, "scene.json", shared)
    }

    /// Like `open`, for a scene named `scene_file` (its package: the same name in `.pkg`).
    fn open_scene(wallpaper: impl Into<PathBuf>, scene_file: &str, shared: Option<PathBuf>) -> std::io::Result<Self> {
        let wallpaper = wallpaper.into();
        // The scene's name comes from the wallpaper's own files: one that leaves the wallpaper
        // is refused, the standard name is used instead.
        let scene_file = if paths::is_contained(scene_file) { scene_file } else { "scene.json" };
        let pkg = std::path::Path::new(scene_file).with_extension("pkg");
        let root = if wallpaper.is_dir() {
            Some(wallpaper.clone())
        } else {
            wallpaper.parent().filter(|p| !p.as_os_str().is_empty()).map(std::path::Path::to_path_buf)
        };
        let (package, mut dirs) = if wallpaper.is_dir() {
            // The package's name comes from the wallpaper's own files: a link that leaves the
            // wallpaper's folder is not opened, and the folder is read as an extracted one.
            let pkg = paths::safe_join(&wallpaper, &pkg.to_string_lossy()).and_then(|p| Package::open(p).ok());
            match pkg {
                Some(p) => (Some(p), vec![]),
                None => (None, vec![wallpaper]),
            }
        } else {
            let p = Package::open(&wallpaper).map_err(std::io::Error::other)?;
            (Some(p), vec![])
        };
        dirs.extend(shared);
        let mut this = Self { web: None, package, dirs, root, virtual_files: Default::default(), scene_file: None, auto_projection: false, diagnostics: OnceLock::new(), ram: Arc::new(Meter::new(RAM_BUDGET)), id: next_id(), said: AtomicBool::new(false) };
        if let Some(fixed) = this.get(scene_file).and_then(|b| auto_projection(&b)) {
            this.virtual_files.insert(scene_file.to_string(), fixed);
            this.auto_projection = true;
        }
        this.scene_file = (scene_file != "scene.json").then(|| scene_file.to_string());
        Ok(this)
    }

    /// Opens any wallpaper folder: a video wallpaper gets its one-layer scene (see `video`).
    pub fn for_wallpaper(dir: impl Into<PathBuf>, shared: Option<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        let project: Option<wallora_scene::Project> =
            std::fs::read(dir.join("project.json")).ok().and_then(|b| wallora_scene::from_slice(&b).ok());
        if let Some(p) = project.as_ref().filter(|p| p.kind.eq_ignore_ascii_case("web")) {
            let page = crate::web::Page::open(&dir, &p.file)?;
            let mut assets = Self::surface(dir, crate::web::TEXTURE.into(), crate::web::SIZE, shared);
            assets.web = Some(page);
            return Ok(assets);
        }
        if let Some(p) = project.as_ref().filter(|p| p.kind.eq_ignore_ascii_case("video") && !p.file.is_empty())
            && let Some(file) = paths::safe_join(&dir, &p.file)
        {
            let sound = wallora_scene::sound::video_has_sound(&file);
            let st = crate::video::Stream::open(file).map_err(std::io::Error::other)?;
            let mut assets = Self::video(&dir, &p.file, st.size(), shared);
            if sound {
                assets.with_sound(&p.file);
            }
            return Ok(assets);
        }
        // Scenes are usually scene.json in scene.pkg; older ones name theirs (gifscene.json).
        let scene = project.as_ref().map(|p| p.file.as_str()).filter(|f| f.ends_with(".json")).unwrap_or("scene.json");
        Self::open_scene(dir, scene, shared)
    }

    /// A video wallpaper (`project.json` of type video, its `file` an MP4/WebM next to it): a scene
    /// of one layer, the size of the video, whose texture is the video file.
    pub fn video(dir: impl Into<PathBuf>, file: &str, size: (u32, u32), shared: Option<PathBuf>) -> Self {
        let dir = dir.into();
        let path = dir.join(file);
        Self::surface(dir, format!("{VIDEO_FILE}{}", path.display()), size, shared)
    }

    /// The video's own sound track, played as the sound of its one layer (`sound` of the
    /// object, relative to the folder): the same volume, mute and pause as a scene's sounds.
    fn with_sound(&mut self, file: &str) {
        let Some(bytes) = self.virtual_files.get("scene.json") else { return };
        let Ok(mut scene) = serde_json::from_slice::<serde_json::Value>(bytes) else { return };
        if let Some(object) = scene.pointer_mut("/objects/0").and_then(serde_json::Value::as_object_mut) {
            object.insert("sound".into(), serde_json::json!([file]));
            object.insert("playbackmode".into(), "loop".into());
        }
        self.virtual_files.insert("scene.json".into(), scene.to_string().into_bytes());
    }

    fn surface(dir: PathBuf, texture: String, size: (u32, u32), shared: Option<PathBuf>) -> Self {
        let (w, h) = size;
        let scene = serde_json::json!({
            "general": {"orthogonalprojection": {"width": w, "height": h}, "clearcolor": "0 0 0"},
            "objects": [{"id": 1, "name": "video", "image": "models/wallora-video.json",
                         "origin": format!("{} {} 0", w as f32 / 2.0, h as f32 / 2.0), "size": format!("{w} {h}")}]
        });
        let model = serde_json::json!({"material": "materials/wallora-video.json"});
        let material = serde_json::json!({"passes": [{"blending": "normal", "shader": "genericimage4",
            "textures": [texture]}]});
        let virtual_files = [
            ("scene.json", scene),
            ("models/wallora-video.json", model),
            ("materials/wallora-video.json", material),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string().into_bytes()))
        .collect();
        Self { web: None, package: None, dirs: shared.into_iter().collect(), root: Some(dir.clone()), virtual_files, scene_file: None, auto_projection: false, diagnostics: OnceLock::new(), ram: Arc::new(Meter::new(RAM_BUDGET)), id: next_id(), said: AtomicBool::new(false) }
    }

    pub fn enable_diagnostics(&self) {
        self.diagnostics.get_or_init(Mutex::default);
    }

    pub fn diagnostics_enabled(&self) -> bool {
        self.diagnostics.get().is_some()
    }

    pub fn resources(&self) -> Resources {
        self.diagnostics.get().map(|log| log.lock().unwrap().clone()).unwrap_or_default()
    }

    pub fn package_version(&self) -> Option<u32> {
        self.package.as_ref().map(|p| p.version)
    }

    pub fn auto_projection(&self) -> bool {
        self.auto_projection
    }

    pub(crate) fn issue(&self, kind: &'static str, path: &str, reason: &'static str) {
        if let Some(log) = self.diagnostics.get() {
            log.lock().unwrap().issue(kind, path, reason);
        }
    }

    /// The bytes this wallpaper may keep in memory, and what it keeps.
    pub fn ram(&self) -> &Arc<Meter> {
        &self.ram
    }

    /// This wallpaper's number: two wallpapers have two numbers.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Says that the wallpaper's memory budget is full: the pictures that do not fit are left
    /// out, and the log says it once (not once per picture).
    pub(crate) fn budget_full(&self, kind: &'static str, path: &str) {
        self.issue(kind, path, "the wallpaper's memory budget is full");
        if !self.said.swap(true, Ordering::Relaxed) {
            eprintln!("wallpaper: memory budget full, the pictures that do not fit are left out");
        }
    }

    pub fn get(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let path = match &self.scene_file {
            Some(f) if path == "scene.json" => f.as_str(),
            _ => path,
        };
        let data = self.virtual_files.get(path).map(|b| Cow::Borrowed(b.as_slice()))
            .or_else(|| self.package.as_ref().and_then(|p| p.get(path)).map(Cow::Borrowed))
            .or_else(|| self.dirs.iter().find_map(|d| paths::safe_join(d, path).and_then(|p| std::fs::read(p).ok())).map(Cow::Owned));
        if let Some(log) = self.diagnostics.get()
            && matches!(std::path::Path::new(path).extension().and_then(|e| e.to_str()), Some("mdl" | "tex" | "json"))
        {
            log.lock().unwrap().observe(path, data.as_deref());
        }
        data
    }

    /// Whether a path on disk is inside the wallpaper's folder or inside the folders looked up.
    pub fn contains(&self, path: &str) -> bool {
        let Ok(real) = std::fs::canonicalize(path) else { return false };
        self.root.iter().chain(self.dirs.iter()).any(|root| std::fs::canonicalize(root).is_ok_and(|c| real.starts_with(c)))
    }

    pub fn json(&self, path: &str) -> Option<serde_json::Value> {
        wallora_scene::from_slice(&self.get(path)?).ok()
    }
}

/// `"orthogonalprojection": {"auto": true}` (scenes made by Wallpaper Engine's GIF import): the
/// scene is the size of its picture, which the import centres, so twice the first layer's origin.
/// Returns the scene with that width and height written in, or None when nothing is to change.
fn auto_projection(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut scene: serde_json::Value = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).ok()?;
    let proj = scene.get("general")?.get("orthogonalprojection")?;
    if proj.get("auto").and_then(|v| v.as_bool()) != Some(true) || proj.get("width").is_some() {
        return None;
    }
    let origin = scene.get("objects")?.as_array()?.first()?.get("origin")?.as_str()?.to_string();
    let mut it = origin.split_whitespace().filter_map(|v| v.parse::<f64>().ok());
    let (x, y) = (it.next()?, it.next()?);
    let (w, h) = ((2.0 * x).round() as u64, (2.0 * y).round() as u64);
    if w == 0 || h == 0 {
        return None;
    }
    scene["general"]["orthogonalprojection"] = serde_json::json!({"width": w, "height": h});
    Some(scene.to_string().into_bytes())
}

#[cfg(test)]
impl Assets {
    pub(crate) fn test_files(files: &[(&str, &str)], shared: Option<PathBuf>) -> Self {
        Self {
            web: None,
            package: None,
            dirs: shared.into_iter().collect(),
            root: None,
            virtual_files: files.iter().map(|(name, data)| ((*name).into(), data.as_bytes().to_vec())).collect(),
            scene_file: None,
            auto_projection: false,
            diagnostics: OnceLock::new(),
            ram: Arc::new(Meter::new(RAM_BUDGET)),
            id: next_id(),
            said: AtomicBool::new(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wallpaper folder with a file in it, and files next to it, outside of it.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("wallora-assets-{name}-{}", std::process::id()));
        let wallpaper = root.join("wallpaper");
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&wallpaper).unwrap();
        std::fs::write(wallpaper.join("plain.json"), "{}").unwrap();
        std::fs::write(root.join("outside.json"), "{}").unwrap();
        std::os::unix::fs::symlink(root.join("outside.json"), wallpaper.join("out.json")).unwrap();
        (wallpaper, root)
    }

    /// A `PKGV` archive holding one file.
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
    fn a_package_that_leaves_the_wallpaper_is_not_opened() {
        let (wallpaper, root) = scratch("pkg-out");
        std::fs::write(root.join("outside.pkg"), package("scene.json", b"{}")).unwrap();
        std::os::unix::fs::symlink(root.join("outside.pkg"), wallpaper.join("scene.pkg")).unwrap();
        let assets = Assets::open(&wallpaper, None).unwrap();
        assert!(assets.package.is_none(), "a package that leaves the wallpaper is not opened");
        assert!(assets.get("plain.json").is_some(), "the folder is read as an extracted one");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_wallpaper_s_own_package_is_opened() {
        let (wallpaper, root) = scratch("pkg-in");
        std::fs::write(wallpaper.join("scene.pkg"), package("scene.json", b"{}")).unwrap();
        let assets = Assets::open(&wallpaper, None).unwrap();
        assert!(assets.package.is_some(), "the wallpaper's own package is opened");
        assert!(assets.get("scene.json").is_some(), "a file of the package is read");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_scene_name_cannot_leave_the_wallpaper() {
        let (wallpaper, root) = scratch("scene");
        std::fs::write(wallpaper.join("project.json"), r#"{"type":"scene","file":"../outside.json"}"#).unwrap();
        let assets = Assets::for_wallpaper(&wallpaper, None).unwrap();
        assert!(assets.get("scene.json").is_none(), "a scene name that climbs out is refused");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_file_outside_the_wallpaper_is_not_read() {
        let (wallpaper, root) = scratch("read");
        let assets = Assets::open(&wallpaper, None).unwrap();
        assert!(assets.get("/etc/passwd").is_none(), "a path at the root is not read");
        assert!(assets.get("../outside.json").is_none(), "a path that climbs out is not read");
        assert!(assets.get("plain.json").is_some(), "the wallpaper's own file is read");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_video_outside_the_wallpaper_is_not_played() {
        let (wallpaper, root) = scratch("video");
        std::fs::write(wallpaper.join("project.json"), r#"{"type":"video","file":"../outside.mp4"}"#).unwrap();
        std::fs::write(root.join("outside.mp4"), "not a video").unwrap();
        assert!(Assets::for_wallpaper(&wallpaper, None).is_ok(), "a video that leaves the wallpaper is not played");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn contains_follows_the_real_paths() {
        let (wallpaper, root) = scratch("contains");
        let assets = Assets::open(&wallpaper, None).unwrap();
        assert!(assets.contains(&wallpaper.join("plain.json").display().to_string()));
        assert!(!assets.contains(&root.join("outside.json").display().to_string()));
        assert!(!assets.contains(&wallpaper.join("out.json").display().to_string()), "a link pointing out is refused");
        assert!(!assets.contains("/etc/passwd"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn auto_projection_is_twice_the_centred_picture() {
        let s = br#"{"general":{"orthogonalprojection":{"auto":true}},"objects":[{"origin":"240.000 150.000 0.000"}]}"#;
        let v: serde_json::Value = serde_json::from_slice(&super::auto_projection(s).unwrap()).unwrap();
        assert_eq!(v["general"]["orthogonalprojection"], serde_json::json!({"width": 480, "height": 300}));
        assert!(super::auto_projection(br#"{"general":{"orthogonalprojection":{"width":1920,"height":1080}},"objects":[]}"#).is_none());
    }
}
