//! File lookup for a wallpaper: its package (or extracted folder) first, then the application's assets.

use std::borrow::Cow;
use std::path::PathBuf;
use wallora_formats::Package;

pub struct Assets {
    package: Option<Package>,
    dirs: Vec<PathBuf>,
}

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
        Ok(Self { package, dirs })
    }

    pub fn get(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some(b) = self.package.as_ref().and_then(|p| p.get(path)) {
            return Some(Cow::Borrowed(b));
        }
        self.dirs.iter().find_map(|d| std::fs::read(d.join(path)).ok()).map(Cow::Owned)
    }

    pub fn json(&self, path: &str) -> Option<serde_json::Value> {
        wallora_scene::from_slice(&self.get(path)?).ok()
    }
}
