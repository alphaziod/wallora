//! Per-screen overrides for the rotation worker. Focus is sampled only for explicit app rules.
use crate::{autostart, hotkeys, i18n::tr, launch, rotation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wallora_desktop::{gnome, niri};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Trigger {
    Hours { start: u8, end: u8 },
    App(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub first: PathBuf,
    pub second: PathBuf,
    pub when: Trigger,
}

impl Rule {
    fn choose(&self, hour: u8, focus: Option<&[String]>) -> Option<&Path> {
        let first = match &self.when {
            Trigger::Hours { start, end } => {
                if start == end || *start > 23 || *end > 23 { return None }
                if start < end { (*start..*end).contains(&hour) } else { hour >= *start || hour < *end }
            }
            Trigger::App(name) => wallora_desktop::app_matches(name, focus?),
        };
        Some(if first { &self.first } else { &self.second })
    }
}

pub type Rules = BTreeMap<String, Rule>;

fn path() -> PathBuf {
    wallora_library::config_dir().join("switching.json")
}

pub fn load() -> Result<Rules, String> {
    match std::fs::read(path()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Rules::new()),
        Err(e) => Err(e.to_string()),
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
    }
}

fn focused() -> Option<Vec<String>> {
    let state = if let Some(socket) = niri::socket() {
        niri::state(&socket)?
    } else if let Some(state) = gnome::bus().and_then(|bus| gnome::shell_windows(&bus, &mut Vec::new())) {
        state
    } else {
        let x = wallora_desktop::X11Windows::connect(None)?;
        if !x.sees_whole_desktop() { return None }
        return Some(x.check(&[])?.apps.into_iter().find(|w| w.focused).map(|w| w.names).unwrap_or_default());
    };
    let Some(w) = state.windows.into_iter().find(|w| w.focused) else { return Some(Vec::new()) };
    let mut names = w.names;
    names.extend(wallora_desktop::process_names(w.pid));
    Some(names)
}

fn hour() -> u8 {
    gtk::glib::DateTime::now_local().map_or(0, |time| time.hour() as u8)
}

pub fn changes(rules: &Rules, setups: &wallora_desktop::assign::Setups, started: &Path, protected: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    let focus = rules.values().any(|r| matches!(r.when, Trigger::App(_))).then(focused).flatten();
    let now = hour();
    rules.iter().filter_map(|(screen, rule)| {
        if protected(screen) { return None }
        let target = rule.choose(now, focus.as_deref())?;
        if setups.wallpaper(screen, started) == target || !target.is_absolute() || !target.join("project.json").is_file() {
            return None;
        }
        let w = wallora_library::read_wallpaper(target, wallora_library::Source::Local)?;
        if w.is_mature() && !crate::settings::Content::load().show_mature { return None }
        Some((screen.clone(), target.to_owned()))
    }).collect()
}

pub fn configure(screen: String, rule: Option<Rule>) -> Result<String, String> {
    let had_rule = rule.is_some();
    let result = configure_logged(screen.clone(), rule);
    match &result {
        Ok(said) => crate::journal::info(format!("{screen}: {} rule {}", if had_rule { "time/app" } else { "no" }, said)),
        Err(e) => crate::journal::error(format!("{screen}: rule not saved: {e}")),
    }
    result
}

fn configure_logged(screen: String, rule: Option<Rule>) -> Result<String, String> {
    if let Some(r) = &rule {
        let focus = if let Trigger::App(name) = &r.when {
            if name.trim().is_empty() { return Err(tr("Indique le nom de l’application.")) }
            Some(focused().ok_or_else(|| tr("Application au premier plan indisponible sur ce bureau."))?)
        } else { None };
        let dir = r.choose(hour(), focus.as_deref()).ok_or_else(|| tr("Choisis deux heures différentes."))?;
        let pool = hotkeys::pool(None, false)?;
        if !pool.contains(&r.first) || !pool.contains(&r.second) || r.first == r.second {
            return Err(tr("Choisis deux fonds disponibles et différents."));
        }
        if launch::playing().is_none() {
            launch::apply(dir)?;
        }
        if !autostart::enabled() { autostart::set(true)?; }
    }
    {
        let _lock = rotation::settings_lock()?;
        let mut rules = load()?;
        match rule {
            Some(r) => { rules.insert(screen, r); }
            None => { rules.remove(&screen); }
        }
        crate::atomic::write_atomic(&path(), &serde_json::to_vec_pretty(&rules).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    rotation::ensure()?;
    Ok(tr("Règle d’affichage enregistrée."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_intervals_wrap_and_have_an_exclusive_end() {
        let rule = Rule { first: "/one".into(), second: "/two".into(), when: Trigger::Hours { start: 22, end: 6 } };
        for (hour, expected) in [(21, "/two"), (22, "/one"), (0, "/one"), (5, "/one"), (6, "/two")] {
            assert_eq!(rule.choose(hour, None), Some(Path::new(expected)));
        }
        let day = Rule { when: Trigger::Hours { start: 7, end: 20 }, ..rule };
        assert_eq!(day.choose(7, None), Some(Path::new("/one")));
        assert_eq!(day.choose(20, None), Some(Path::new("/two")));
        let json = serde_json::to_string(&day).unwrap();
        assert_eq!(serde_json::from_str::<Rule>(&json).unwrap(), day);
    }

    #[test]
    fn focus_matches_exact_names_and_keeps_the_current_wallpaper_if_unavailable() {
        let rule = Rule { first: "/one".into(), second: "/two".into(), when: Trigger::App("Editor".into()) };
        assert_eq!(rule.choose(5, Some(&["editor.exe".into()])), Some(Path::new("/one")));
        assert_eq!(rule.choose(5, Some(&["other-editor".into()])), Some(Path::new("/two")));
        assert_eq!(rule.choose(5, Some(&[])), Some(Path::new("/two")));
        assert_eq!(rule.choose(5, None), None);
    }
}
