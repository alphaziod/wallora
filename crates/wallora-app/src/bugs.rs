//! « Il y a un souci » (listed as « À signaler ») : the wallpapers the user ticked as showing badly, to be fixed later.
//!
//! `$XDG_CONFIG_HOME/wallora/bugs.json` is a sorted list of wallpaper ids (a report of them comes later).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub fn path() -> PathBuf {
    wallora_library::config_dir().join("bugs.json")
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

/// Ticks or unticks `id`, written atomically (temporary file, then renamed).
pub fn set(id: &str, bugged: bool) {
    let mut all = load();
    if bugged { all.insert(id.to_owned()) } else { all.remove(id) };
    save_to(&path(), &all);
}

/// Writes the bugs, in one step: the temporary file is created exclusively and renamed over
/// the target, so that a link left where it goes is never written through.
fn save_to(path: &Path, all: &BTreeSet<String>) {
    let text = serde_json::to_string_pretty(all).unwrap_or_else(|_| "[]".into());
    if let Err(e) = crate::atomic::write_atomic(path, text.as_bytes()) {
        eprintln!("bugs not saved ({}): {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_read_sorted_without_blanks_or_doubles() {
        let all = super::parse(r#"["2", "", "1", "2", 3]"#);
        assert_eq!(all.into_iter().collect::<Vec<_>>(), ["1", "2"]);
        assert!(super::parse("pas du json").is_empty());
    }

    #[test]
    fn the_bugs_file_is_not_written_through_a_link() {
        let dir = std::env::temp_dir().join(format!("wallora-bugs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bugs.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        // A link left where the temporary file goes must not be written through.
        std::os::unix::fs::symlink(&victim, path.with_extension("json.tmp")).unwrap();
        super::save_to(&path, &std::collections::BTreeSet::from(["1".to_string()]));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(super::parse(&std::fs::read_to_string(&path).unwrap()).into_iter().collect::<Vec<_>>(), ["1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
