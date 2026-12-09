//! A picture of the whole scene of every wallpaper the player draws, for the framing window.
//!
//! The player saves it once a screen has drawn a wallpaper for a moment; the framing window
//! shows it at once instead of starting a preview of its own (a second player loading the same
//! scene, two seconds before its first image, while the real one loads it too). The file name
//! carries the scene's own size: the framing needs the picture's proportions and size.

use std::path::{Path, PathBuf};

/// `$XDG_CACHE_HOME/wallora/scenes`, else `~/.cache/wallora/scenes`.
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("wallora/scenes"))
}

/// The key of a wallpaper's folder: FNV-1a 64 of its path, the same in the app and the player.
fn key(wallpaper: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in wallpaper.as_os_str().as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Where the picture of `wallpaper`'s scene, `size` pixels large, is saved in `folder`.
pub fn path_in(folder: &Path, wallpaper: &Path, size: (u32, u32)) -> PathBuf {
    folder.join(format!("{}-{}x{}.jpg", key(wallpaper), size.0, size.1))
}

/// The saved picture of `wallpaper`'s scene in `folder`, and the scene's size.
pub fn find_in(folder: &Path, wallpaper: &Path) -> Option<(PathBuf, (u32, u32))> {
    let prefix = format!("{}-", key(wallpaper));
    std::fs::read_dir(folder).ok()?.flatten().find_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let size = name.strip_prefix(&prefix)?.strip_suffix(".jpg")?;
        let (w, h) = size.split_once('x')?;
        Some((e.path(), (w.parse().ok()?, h.parse().ok()?)))
    })
}

/// The saved pictures of `wallpaper` in `folder` other than `keep`: an older size of it.
pub fn others_in(folder: &Path, wallpaper: &Path, keep: &Path) -> Vec<PathBuf> {
    let prefix = format!("{}-", key(wallpaper));
    std::fs::read_dir(folder)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p != keep && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix))).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_picture_is_found_with_its_size() {
        let dir = std::env::temp_dir().join(format!("wallora-scene-still-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wp = Path::new("/srv/wallpapers/431960/123");
        assert_eq!(find_in(&dir, wp), None, "nothing saved yet");
        let p = path_in(&dir, wp, (3840, 2160));
        std::fs::write(&p, b"jpg").unwrap();
        assert_eq!(find_in(&dir, wp), Some((p.clone(), (3840, 2160))));
        // Another wallpaper's picture is not this one's.
        assert_eq!(find_in(&dir, Path::new("/srv/wallpapers/431960/1234")), None);
        // An older size of the same wallpaper is told apart from the one kept.
        let old = path_in(&dir, wp, (1920, 1080));
        std::fs::write(&old, b"jpg").unwrap();
        assert_eq!(others_in(&dir, wp, &p), vec![old]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
