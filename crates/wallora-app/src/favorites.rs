//! The user's favourite wallpapers: the star of each card and of the details panel, listed as « Favoris ».
//!
//! `$XDG_CONFIG_HOME/wallora/favorites.json` is a sorted list of wallpaper ids. Local only: nothing
//! here is published to Steam.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub fn path() -> PathBuf {
    wallora_library::config_dir().join("favorites.json")
}

pub fn parse(text: &str) -> BTreeSet<String> {
    serde_json::from_str::<Vec<serde_json::Value>>(text)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn load() -> BTreeSet<String> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

/// Stars or unstars `id`, written atomically (temporary file, then renamed).
pub fn set(id: &str, starred: bool) {
    set_in(&path(), id, starred);
}

fn set_in(path: &Path, id: &str, starred: bool) {
    if id.is_empty() {
        return;
    }
    let mut all = std::fs::read_to_string(path).map(|t| parse(&t)).unwrap_or_default();
    let changed = if starred { all.insert(id.to_owned()) } else { all.remove(id) };
    if changed {
        save_to(path, &all);
    }
}

/// Writes the favourites, in one step: the temporary file is created exclusively and renamed
/// over the target, so that a link left where it goes is never written through.
fn save_to(path: &Path, all: &BTreeSet<String>) {
    let text = serde_json::to_string_pretty(all).unwrap_or_else(|_| "[]".into());
    if let Err(e) = crate::atomic::write_atomic(path, text.as_bytes()) {
        eprintln!("favourites not saved ({}): {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wallora-favorites-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ids_are_read_sorted_without_blanks_or_doubles() {
        let all = super::parse(r#"["2", "", "1", "2", 3]"#);
        assert_eq!(all.into_iter().collect::<Vec<_>>(), ["1", "2"]);
        assert!(super::parse("pas du json").is_empty());
    }

    #[test]
    fn a_star_is_kept_and_taken_back() {
        let dir = scratch("set");
        let path = dir.join("favorites.json");
        super::set_in(&path, "42", true);
        super::set_in(&path, "7", true);
        super::set_in(&path, "42", true);
        assert_eq!(super::parse(&std::fs::read_to_string(&path).unwrap()).into_iter().collect::<Vec<_>>(), ["42", "7"]);
        super::set_in(&path, "42", false);
        super::set_in(&path, "", true);
        assert_eq!(super::parse(&std::fs::read_to_string(&path).unwrap()).into_iter().collect::<Vec<_>>(), ["7"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_favorites_file_is_not_written_through_a_link() {
        let dir = scratch("link");
        let path = dir.join("favorites.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        std::os::unix::fs::symlink(&victim, path.with_extension("json.tmp")).unwrap();
        super::save_to(&path, &std::collections::BTreeSet::from(["1".to_string()]));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(super::parse(&std::fs::read_to_string(&path).unwrap()).into_iter().collect::<Vec<_>>(), ["1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
