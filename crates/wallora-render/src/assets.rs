//! File lookup for a wallpaper: its package (or extracted folder) first, then the application's assets.

use std::borrow::Cow;
use std::path::PathBuf;
use wallora_formats::Package;

pub struct Assets {
    package: Option<Package>,
    dirs: Vec<PathBuf>,
    /// Files made up in memory (the scene built for a video wallpaper); looked up first.
    virtual_files: std::collections::HashMap<String, Vec<u8>>,
}

/// Texture name of a video file played as a texture (`VIDEO_FILE` + absolute path).
pub const VIDEO_FILE: &str = "\0file:";

impl Assets {
    /// `wallpaper`: a `scene.pkg` file or an extracted folder; `shared`: the application's `assets/` folder.
    pub fn open(wallpaper: impl Into<PathBuf>, shared: Option<PathBuf>) -> std::io::Result<Self> {
        let wallpaper = wallpaper.into();
        let (package, mut dirs) = if wallpaper.is_dir() {
            match Package::open(wallpaper.join("scene.pkg")) {
                Ok(p) => (Some(p), vec![]),
                Err(_) => (None, vec![wallpaper]),
            }
        } else {
            let p = Package::open(&wallpaper).map_err(std::io::Error::other)?;
            (Some(p), vec![])
        };
        dirs.extend(shared);
        Ok(Self { package, dirs, virtual_files: Default::default() })
    }

    /// Opens any wallpaper folder: a video wallpaper gets its one-layer scene (see `video`).
    pub fn for_wallpaper(dir: impl Into<PathBuf>, shared: Option<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        let project: Option<wallora_scene::Project> =
            std::fs::read(dir.join("project.json")).ok().and_then(|b| wallora_scene::from_slice(&b).ok());
        if let Some(p) = project.filter(|p| p.kind.eq_ignore_ascii_case("video") && !p.file.is_empty()) {
            let st = crate::video::Stream::open(dir.join(&p.file)).map_err(std::io::Error::other)?;
            return Ok(Self::video(&dir, &p.file, st.size(), shared));
        }
        Self::open(dir, shared)
    }

    /// A video wallpaper (`project.json` of type video, its `file` an MP4/WebM next to it): a scene
    /// of one layer, the size of the video, whose texture is the video file.
    pub fn video(dir: impl Into<PathBuf>, file: &str, size: (u32, u32), shared: Option<PathBuf>) -> Self {
        let dir = dir.into();
        let path = dir.join(file);
        let (w, h) = size;
        let scene = serde_json::json!({
            "general": {"orthogonalprojection": {"width": w, "height": h}, "clearcolor": "0 0 0"},
            "objects": [{"id": 1, "name": "video", "image": "models/wallora-video.json",
                         "origin": format!("{} {} 0", w as f32 / 2.0, h as f32 / 2.0), "size": format!("{w} {h}")}]
        });
        let model = serde_json::json!({"material": "materials/wallora-video.json"});
        let material = serde_json::json!({"passes": [{"blending": "normal", "shader": "genericimage4",
            "textures": [format!("{VIDEO_FILE}{}", path.display())]}]});
        let virtual_files = [
            ("scene.json", scene),
            ("models/wallora-video.json", model),
            ("materials/wallora-video.json", material),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string().into_bytes()))
        .collect();
        Self { package: None, dirs: shared.into_iter().collect(), virtual_files }
    }

    pub fn get(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some(b) = self.virtual_files.get(path) {
            return Some(Cow::Borrowed(b));
        }
        if let Some(b) = self.package.as_ref().and_then(|p| p.get(path)) {
            return Some(Cow::Borrowed(b));
        }
        self.dirs.iter().find_map(|d| std::fs::read(d.join(path)).ok()).map(Cow::Owned)
    }

    pub fn json(&self, path: &str) -> Option<serde_json::Value> {
        wallora_scene::from_slice(&self.get(path)?).ok()
    }
}
