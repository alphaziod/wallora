//! Paths written in a wallpaper's own files: they must stay inside the wallpaper's folder.
//!
//! A wallpaper comes from the Workshop: its `project.json`, `scene.json` and materials are
//! hostile files that may name any path, including one that leaves the wallpaper.

use std::path::{Path, PathBuf};

/// Whether a path written in a wallpaper's files stays inside the wallpaper's folder.
///
/// The path is read as a relative one: an empty path, a path at the root, one that names a
/// Windows drive or share, or one that climbs out with `..`, is not one of the wallpaper's own
/// files.
pub fn is_contained(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    if rel.starts_with('/') || rel.starts_with('\\') || has_drive_letter(rel) {
        return false;
    }
    !rel.split(['/', '\\']).any(|component| component == "..")
}

/// A Windows drive at the start of the path (`C:`, `C:folder`).
fn has_drive_letter(rel: &str) -> bool {
    let mut chars = rel.chars();
    matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic())
}

/// Joins a path written in a wallpaper's files to the wallpaper's folder.
///
/// `None` when the path leaves the folder, when the file is not there, or when the real path
/// (symbolic links resolved) is not under the folder.
pub fn safe_join(dir: &Path, rel: &str) -> Option<PathBuf> {
    if !is_contained(rel) {
        return None;
    }
    let base = dir.canonicalize().ok()?;
    let joined = dir.join(rel);
    // The real path must stay under the folder: a link may not point at a file outside of it.
    let real = joined.canonicalize().ok()?;
    real.starts_with(&base).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with a file, a subfolder, a link pointing out of it and a link pointing in.
    fn scratch(name: &str) -> PathBuf {
        let outside = std::env::temp_dir().join(format!("wallora-paths-outside-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&outside).ok();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        let dir = std::env::temp_dir().join(format!("wallora-paths-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/b.json"), "{}").unwrap();
        std::fs::write(dir.join("plain.json"), "{}").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("out.json")).unwrap();
        std::os::unix::fs::symlink(dir.join("plain.json"), dir.join("in.json")).unwrap();
        dir
    }

    #[test]
    fn a_path_that_climbs_out_is_refused() {
        assert!(!is_contained("../../x"));
        assert!(!is_contained("a/../../b"));
        assert!(!is_contained("/etc/passwd"));
        assert!(!is_contained(".."));
        assert!(!is_contained("C:\\Windows\\system32"));
    }

    #[test]
    fn a_path_inside_is_accepted() {
        assert!(is_contained("a/b.json"));
        assert!(is_contained("./a/b.json"));
        assert!(is_contained("a/./b.json"));
        assert!(is_contained("plain.json"));
    }

    #[test]
    fn a_path_that_climbs_out_is_not_joined() {
        let dir = scratch("climb");
        assert!(safe_join(&dir, "../../x").is_none());
        assert!(safe_join(&dir, "a/../../b").is_none());
        assert!(safe_join(&dir, "/etc/passwd").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_path_inside_is_joined() {
        let dir = scratch("inside");
        assert_eq!(safe_join(&dir, "a/b.json"), Some(dir.join("a/b.json")));
        assert_eq!(safe_join(&dir, "./a/b.json"), Some(dir.join("a/b.json")));
        assert_eq!(safe_join(&dir, "plain.json"), Some(dir.join("plain.json")));
        assert!(safe_join(&dir, "absent.json").is_none(), "a file that is not there");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_link_that_leaves_the_folder_is_refused() {
        let dir = scratch("link");
        assert!(safe_join(&dir, "out.json").is_none(), "a link pointing outside");
        assert!(safe_join(&dir, "in.json").is_some(), "a link pointing inside");
        std::fs::remove_dir_all(&dir).ok();
    }
}
