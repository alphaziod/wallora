//! « Il y a un souci » (listed as « À signaler ») : the wallpapers the user ticked as showing badly, to be fixed later.
//!
//! `$XDG_CONFIG_HOME/wallora/bugs.json` is a sorted list of wallpaper ids (a report of them comes later).

use std::collections::BTreeSet;
use std::path::PathBuf;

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
    let path = path();
    let temp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(&all).unwrap_or_else(|_| "[]".into());
    let written = std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| std::fs::write(&temp, text)).and_then(|_| std::fs::rename(&temp, &path));
    if let Err(e) = written {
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
}
