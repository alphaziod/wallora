//! The user's own collections: a name and the wallpapers put in it, in the order they were added.
//!
//! Local only: nothing here is published to Steam. Kept in
//! `$XDG_CONFIG_HOME/wallora/collections.json`, apart from the settings so that neither file can
//! overwrite the other.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use crate::i18n::tr;
use wallora_library::Wallpaper;

/// Longest name kept: it has to fit the library menu.
const NAME_MAX: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    /// Wallpaper ids (the folder name: the Workshop number for Workshop wallpapers).
    pub ids: Vec<String>,
    pub rotation: crate::rotation::Rotation,
}

/// Why a name cannot be given to a collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Taken,
}

impl NameError {
    pub fn message(self) -> String {
        match self {
            NameError::Empty => tr("Il faut un nom pour la collection."),
            NameError::Taken => tr("Une collection porte déjà ce nom."),
        }
    }
}

pub fn path() -> PathBuf {
    wallora_library::config_dir().join("collections.json")
}

/// The key the favourites go by where a collection name is expected (rotation, shortcuts,
/// profiles). No collection of the user's can be called that.
pub const FAVORITES: &str = "@favorites";

/// Where the favourites' own rotation settings are kept (their wallpapers are the stars).
pub fn favorites_rotation_path() -> PathBuf {
    wallora_library::config_dir().join("favorites-rotation.json")
}

/// The favourites as a collection: the starred wallpapers, and their rotation settings.
pub fn favorites_collection() -> Collection {
    let rotation = std::fs::read(favorites_rotation_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    favorites_with(crate::favorites::load().into_iter().collect(), rotation)
}

fn favorites_with(ids: Vec<String>, mut rotation: crate::rotation::Rotation) -> Collection {
    rotation.minutes = rotation.minutes.clamp(1, 1440);
    rotation.screens.retain(|s| !s.is_empty());
    rotation.screens.sort();
    rotation.screens.dedup();
    Collection { name: FAVORITES.to_owned(), ids, rotation }
}

/// What the rotation picks from: the user's collections, then the favourites. A screen kept
/// by a collection is not also given to the favourites.
pub fn for_rotation() -> Vec<Collection> {
    with_favorites(load(), favorites_collection())
}

fn with_favorites(mut all: Vec<Collection>, mut favorites: Collection) -> Vec<Collection> {
    favorites.rotation.screens.retain(|s| !all.iter().any(|c| c.rotation.screens.contains(s)));
    all.push(favorites);
    all
}

/// Writes what `for_rotation` gave: the collections to their file, the favourites' rotation
/// settings to theirs.
pub fn save_for_rotation(all: &[Collection]) -> Result<(), String> {
    let (favorites, own): (Vec<Collection>, Vec<Collection>) = all.iter().cloned().partition(|c| c.name == FAVORITES);
    crate::atomic::write_atomic(&path(), to_text(&own).as_bytes()).map_err(|e| e.to_string())?;
    let rotation = favorites.into_iter().next().map(|c| c.rotation).unwrap_or_default();
    let text = serde_json::to_string_pretty(&rotation).map_err(|e| e.to_string())?;
    crate::atomic::write_atomic(&favorites_rotation_path(), text.as_bytes()).map_err(|e| e.to_string())
}

/// The collections in `text`; anything unreadable is left out rather than failing the whole file.
pub fn parse(text: &str) -> Vec<Collection> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let mut all: Vec<Collection> = Vec::new();
    for entry in list {
        let Some(name) = entry.get("name").and_then(Value::as_str).map(tidy).filter(|n| !n.is_empty() && !same_name(n, FAVORITES)) else { continue };
        if all.iter().any(|c| same_name(&c.name, &name)) {
            continue;
        }
        let mut seen = HashSet::new();
        let ids = entry
            .get("ids")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).filter(|id| !id.is_empty() && seen.insert(id.to_string())).map(str::to_owned).collect())
            .unwrap_or_default();
        let mut rotation: crate::rotation::Rotation = serde_json::from_value(entry["rotation"].clone()).unwrap_or_default();
        rotation.minutes = rotation.minutes.clamp(1, 1440);
        rotation.screens.retain(|s| !s.is_empty() && !all.iter().any(|c| c.rotation.screens.contains(s)));
        rotation.screens.sort();
        rotation.screens.dedup();
        all.push(Collection { name, ids, rotation });
    }
    all
}

pub fn to_text(all: &[Collection]) -> String {
    let list: Vec<Value> = all.iter().map(|c| json!({ "name": c.name, "ids": c.ids, "rotation": c.rotation })).collect();
    serde_json::to_string_pretty(&Value::Array(list)).unwrap_or_else(|_| "[]".into())
}

pub fn load() -> Vec<Collection> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

/// Writes the collections: a temporary file first, then renamed, so that a crash cannot leave
/// half a file.
pub fn save(all: &[Collection]) {
    save_to(&path(), all);
}

/// Writes the collections in `path`, in one step: the temporary file is created exclusively
/// and renamed over the target, so that a link left where it goes is never written through.
fn save_to(path: &Path, all: &[Collection]) {
    if let Err(e) = crate::atomic::write_atomic(path, to_text(all).as_bytes()) {
        problem!("collections not saved ({}): {e}", path.display());
    }
}

/// A name as typed, made fit to keep: one line, no spaces around, not longer than the menu can show.
fn tidy(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect::<String>().trim_end().to_owned()
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The name `wanted` would be kept under, unless it is empty or another collection has it
/// (`renaming`: the collection being renamed, which may keep its own name).
pub fn name_for(all: &[Collection], wanted: &str, renaming: Option<&str>) -> Result<String, NameError> {
    let name = tidy(wanted);
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if same_name(&name, FAVORITES) || all.iter().any(|c| same_name(&c.name, &name) && renaming.is_none_or(|own| c.name != own)) {
        return Err(NameError::Taken);
    }
    Ok(name)
}

/// Adds a collection holding `ids`; gives back the name it is kept under.
pub fn create(all: &mut Vec<Collection>, wanted: &str, ids: Vec<String>) -> Result<String, NameError> {
    let name = name_for(all, wanted, None)?;
    let mut seen = HashSet::new();
    all.push(Collection { rotation: Default::default(), name: name.clone(), ids: ids.into_iter().filter(|id| seen.insert(id.clone())).collect() });
    Ok(name)
}

pub fn rename(all: &mut [Collection], old: &str, wanted: &str) -> Result<String, NameError> {
    let name = name_for(all, wanted, Some(old))?;
    if let Some(c) = all.iter_mut().find(|c| c.name == old) {
        c.name = name.clone();
    }
    Ok(name)
}

pub fn remove(all: &mut Vec<Collection>, name: &str) {
    all.retain(|c| c.name != name);
}

/// Puts `id` in the collection or takes it out; whether anything changed.
pub fn set_member(all: &mut [Collection], name: &str, id: &str, member: bool) -> bool {
    let Some(c) = all.iter_mut().find(|c| c.name == name) else { return false };
    let at = c.ids.iter().position(|i| i == id);
    match (at, member) {
        (None, true) => c.ids.push(id.to_owned()),
        (Some(at), false) => {
            c.ids.remove(at);
        }
        _ => return false,
    }
    true
}

/// Puts every id in the collection called `wanted`, created when there is none yet. Gives back the
/// name, whether it was created, and how many ids were new to it.
pub fn add_all(all: &mut Vec<Collection>, wanted: &str, ids: &[String]) -> Result<(String, bool, usize), NameError> {
    let name = tidy(wanted);
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if same_name(&name, FAVORITES) {
        return Err(NameError::Taken);
    }
    if let Some(c) = all.iter_mut().find(|c| same_name(&c.name, &name)) {
        let before = c.ids.len();
        for id in ids {
            if !c.ids.contains(id) {
                c.ids.push(id.clone());
            }
        }
        return Ok((c.name.clone(), false, c.ids.len() - before));
    }
    let name = create(all, &name, ids.to_vec())?;
    let added = all.last().map_or(0, |c| c.ids.len());
    Ok((name, true, added))
}

/// The wallpapers of `available` that are in the collection, in the collection's own order.
/// Ids that are not on this disk (yet) are left out.
pub fn members(c: &Collection, available: Vec<Wallpaper>) -> Vec<Wallpaper> {
    let mut by_id: HashMap<String, Wallpaper> = HashMap::new();
    for w in available {
        by_id.entry(w.id.clone()).or_insert(w);
    }
    c.ids.iter().filter_map(|id| by_id.remove(id)).collect()
}

/// "Nom (3)": the collection in the library menu.
pub fn label(c: &Collection) -> String {
    format!("{} ({})", display_name(&c.name), c.ids.len())
}

/// A collection's name as shown: the favourites by their own word.
pub fn display_name(name: &str) -> String {
    if name == FAVORITES { format!("★ {}", tr("Favoris")) } else { name.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|i| i.to_string()).collect()
    }

    #[test]
    fn names() {
        let mut all = Vec::new();
        assert_eq!(create(&mut all, "  Mes   préférés \n", ids(&["1", "2", "1"])), Ok("Mes préférés".into()));
        assert_eq!(all[0].ids, ["1", "2"]);
        assert_eq!(create(&mut all, "mes PRÉFÉRÉS", vec![]), Err(NameError::Taken));
        assert_eq!(create(&mut all, "   ", vec![]), Err(NameError::Empty));
        assert_eq!(create(&mut all, &"x".repeat(200), vec![]).map(|n| n.chars().count()), Ok(NAME_MAX));
        // Renaming: its own name (or another case of it) is allowed, another collection's is not.
        create(&mut all, "Calme", vec![]).unwrap();
        assert_eq!(rename(&mut all, "Calme", "calme"), Ok("calme".into()));
        assert_eq!(rename(&mut all, "calme", "Mes préférés"), Err(NameError::Taken));
        assert_eq!(rename(&mut all, "calme", "Nuit"), Ok("Nuit".into()));
        assert!(all.iter().any(|c| c.name == "Nuit") && !all.iter().any(|c| c.name == "calme"));
        remove(&mut all, "Nuit");
        assert!(!all.iter().any(|c| c.name == "Nuit"));
        assert_eq!(label(&all[0]), "Mes préférés (2)");
    }

    #[test]
    fn membership() {
        let mut all = vec![Collection { rotation: Default::default(), name: "A".into(), ids: ids(&["1"]) }];
        assert!(set_member(&mut all, "A", "2", true));
        assert!(!set_member(&mut all, "A", "2", true), "already in");
        assert!(set_member(&mut all, "A", "1", false));
        assert!(!set_member(&mut all, "A", "1", false), "already out");
        assert!(!set_member(&mut all, "B", "1", true), "no such collection");
        assert_eq!(all[0].ids, ["2"]);

        // A Workshop collection kept twice is completed, not duplicated.
        assert_eq!(add_all(&mut all, "Anime", &ids(&["5", "6"])), Ok(("Anime".into(), true, 2)));
        assert_eq!(add_all(&mut all, "anime", &ids(&["6", "7"])), Ok(("Anime".into(), false, 1)));
        assert_eq!(all[1].ids, ["5", "6", "7"]);
        assert_eq!(add_all(&mut all, " ", &[]), Err(NameError::Empty));
    }

    #[test]
    fn the_collections_file_is_not_written_through_a_link() {
        let dir = std::env::temp_dir().join(format!("wallora-collections-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collections.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        // A link left where the temporary file goes must not be written through.
        std::os::unix::fs::symlink(&victim, path.with_extension("json.tmp")).unwrap();
        let all = vec![Collection { rotation: Default::default(), name: "A".into(), ids: ids(&["1"]) }];
        save_to(&path, &all);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(parse(&std::fs::read_to_string(&path).unwrap()), all);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_round_trip_and_damage() {
        let all = vec![Collection { rotation: Default::default(), name: "Été « 2026 »".into(), ids: ids(&["3", "mon-fond"]) }, Collection { rotation: Default::default(), name: "Vide".into(), ids: vec![] }];
        assert_eq!(parse(&to_text(&all)), all);
        assert!(parse("").is_empty());
        assert!(parse("{\"name\": \"pas une liste\"}").is_empty());
        // Entries without a usable name, repeated names and repeated or odd ids are dropped.
        let damaged = r#"[{"ids": ["1"]}, {"name": " ", "ids": []}, {"name": "A", "ids": ["1", 2, "1", ""]}, {"name": "a", "ids": ["9"]}, {"name": "B"}]"#;
        assert_eq!(parse(damaged), [Collection { rotation: Default::default(), name: "A".into(), ids: ids(&["1"]) }, Collection { rotation: Default::default(), name: "B".into(), ids: vec![] }]);
    }

    #[test]
    fn the_favourites_rotate_like_a_collection_without_taking_a_screen_twice() {
        let mut own = parse(r#"[{"name":"A","ids":["1"],"rotation":{"screens":["DP-1"]}}]"#);
        let favorites = favorites_with(ids(&["7", "8"]), crate::rotation::Rotation { screens: vec!["DP-2".into(), "DP-1".into()], minutes: 0, ..Default::default() });
        let all = with_favorites(own.clone(), favorites);
        let f = all.last().unwrap();
        assert_eq!((f.name.as_str(), f.ids.clone()), (FAVORITES, ids(&["7", "8"])));
        assert_eq!(f.rotation.screens, ["DP-2"], "DP-1 stays with collection A");
        assert_eq!(f.rotation.minutes, 1);
        assert!(display_name(FAVORITES).contains('★'));
        assert_eq!(display_name("A"), "A");
        // Nobody can make a collection that would be taken for the favourites.
        assert_eq!(create(&mut own, "@Favorites", Vec::new()), Err(NameError::Taken));
        assert_eq!(add_all(&mut own, "@favorites", &ids(&["1"])).map(|r| r.0), Err(NameError::Taken));
        assert!(parse(r#"[{"name":"@favorites","ids":["1"]}]"#).is_empty());
    }
}
