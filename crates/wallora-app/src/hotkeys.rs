//! Keyboard shortcuts: actions that `wallora-app --action …` runs, bound to keys by the desktop.
//!
//! X11 uses passive grabs. On Wayland, the desktop owns the keys.
//! Under GNOME, Wallora writes the shortcuts as GNOME's own custom shortcuts (`gnome_sync`);
//! elsewhere the Shortcuts page gives the line to put in the desktop's configuration.
//!
//! The shortcuts are in `~/.config/wallora/hotkeys.json`; what the actions remember (each
//! screen's last wallpapers, the screens before the presentable mode) in `hotkeys-state.json`.
//! No shortcut is set by default.

use crate::i18n::{tr, trf};
use gtk::glib;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wallora_library::Wallpaper;

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Opens Wallora's window.
    Open,
    /// A wallpaper picked at random on every screen (one each).
    RandomAll,
    /// Every screen to a wallpaper fit for everyone, and back at the next press.
    Presentable,
    PresentableScreen,
    Work,
    Game,
    Night,
    /// Pauses the wallpapers, and plays them again at the next press.
    Pause,
    /// A wallpaper picked at random on one screen.
    Random,
    /// A wallpaper picked at random in a collection, on one screen.
    RandomCollection,
    /// The wallpaper one screen showed before.
    Previous,
    Next,
}

/// The actions for every screen at once, then those for one screen, as the page lists them.
pub const GLOBAL: [Action; 4] = [Action::Open, Action::RandomAll, Action::Presentable, Action::Pause];
pub const PROFILES: [Action; 3] = [Action::Work, Action::Game, Action::Night];
pub const PER_SCREEN: [Action; 5] = [Action::PresentableScreen, Action::Random, Action::RandomCollection, Action::Previous, Action::Next];

impl Action {
    /// The name `--action` takes, and the file keeps.
    pub fn key(self) -> &'static str {
        match self {
            Action::Work => "profile-work",
            Action::Game => "profile-game",
            Action::Night => "profile-night",
            Action::Open => "open",
            Action::RandomAll => "random-all",
            Action::Presentable => "presentable",
            Action::PresentableScreen => "presentable-screen",
            Action::Pause => "pause",
            Action::Random => "random",
            Action::RandomCollection => "random-collection",
            Action::Previous => "previous",
            Action::Next => "next",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        GLOBAL.into_iter().chain(PROFILES).chain(PER_SCREEN).find(|a| a.key() == key)
    }

    /// Whether the action is for one screen.
    pub fn per_screen(self) -> bool {
        PER_SCREEN.contains(&self)
    }

    /// What the page calls it.
    pub fn label(self) -> String {
        tr(match self {
            Action::Work => "Travail",
            Action::Game => "Jeu",
            Action::Night => "Nuit",
            Action::Open => "Ouvrir Wallora",
            Action::RandomAll => "Fond au hasard sur tous les écrans",
            Action::Presentable => "Mode présentable : fonds tout public / retour",
            Action::PresentableScreen => "Mode présentable sur cet écran / retour",
            Action::Pause => "Pause / reprise des fonds",
            Action::Random => "Fond au hasard",
            Action::RandomCollection => "Fond au hasard dans une collection",
            Action::Previous => "Fond précédent",
            Action::Next => "Fond suivant",
        })
    }
}

/// One shortcut: an action, the screen it is for (its connector), the collection it picks
/// in, and the keys (GTK's accelerator text, `<Super><Alt>r`; empty: no keys).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub screen: Option<String>,
    pub collection: Option<String>,
    pub accel: String,
}

impl Binding {
    /// The arguments of `wallora-app` that run it.
    pub fn args(&self) -> Vec<String> {
        if self.action == Action::Open {
            return Vec::new();
        }
        let mut args = vec!["--action".to_owned(), self.action.key().to_owned()];
        if let Some(s) = &self.screen {
            args.extend(["--screen".to_owned(), s.clone()]);
        }
        if let Some(c) = &self.collection {
            args.extend(["--collection".to_owned(), c.clone()]);
        }
        args
    }

    /// A short name made of letters, digits and dashes only, the same for the same action on
    /// the same screen: the name of its GNOME shortcut.
    pub fn slug(&self) -> String {
        let mut out = format!("wallora-{}", self.action.key());
        if let Some(s) = &self.screen {
            out.push('-');
            out.extend(s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }));
        }
        out
    }

    /// The same action on the same screen: one shortcut each.
    pub fn same_place(&self, other: &Binding) -> bool {
        self.action == other.action && self.screen == other.screen
    }
}

/// The shortcuts, and the collection the presentable mode picks in (None: any wallpaper fit
/// for everyone).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub bindings: Vec<Binding>,
    pub presentable: Option<String>,
    pub safe: BTreeMap<String, PathBuf>,
}

fn file(name: &str) -> PathBuf {
    crate::launch::config_base().join("wallora").join(name)
}

impl Config {
    pub fn from_json(v: &Value) -> Self {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let bindings = v["bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                let action = Action::from_key(b["action"].as_str()?)?;
                let screen = text(b, "screen").filter(|_| action.per_screen());
                // A shortcut for one screen names it.
                if action.per_screen() && screen.is_none() {
                    return None;
                }
                Some(Binding { action, screen, collection: text(b, "collection"), accel: text(b, "accel").unwrap_or_default() })
            })
            .collect();
        Config { bindings, presentable: text(v, "presentable"), safe: serde_json::from_value(v["safe"].clone()).unwrap_or_default() }
    }

    pub fn to_json(&self) -> Value {
        let bindings: Vec<Value> = self
            .bindings
            .iter()
            .map(|b| {
                let mut o = Map::new();
                o.insert("action".into(), b.action.key().into());
                if let Some(s) = &b.screen {
                    o.insert("screen".into(), s.clone().into());
                }
                if let Some(c) = &b.collection {
                    o.insert("collection".into(), c.clone().into());
                }
                o.insert("accel".into(), b.accel.clone().into());
                Value::Object(o)
            })
            .collect();
        let mut v = json!({ "bindings": bindings, "safe": self.safe });
        if let Some(p) = &self.presentable {
            v["presentable"] = p.clone().into();
        }
        v
    }

    pub fn load() -> Self {
        let text = std::fs::read_to_string(file("hotkeys.json")).ok();
        text.and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| Self::from_json(&v)).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = file("hotkeys.json");
        let text = serde_json::to_string_pretty(&self.to_json()).unwrap_or_default();
        std::fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|_| crate::atomic::write_atomic(&path, text.as_bytes()))
            .map_err(|e| trf("{0} : {1}", &[&path.display().to_string(), &e.to_string()]))
    }

    /// The shortcut of `action` on `screen`, if there is one.
    pub fn get(&self, action: Action, screen: Option<&str>) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.action == action && b.screen.as_deref() == screen)
    }

    /// Puts `binding` in place of the one for the same action and screen. Keys taken by
    /// another shortcut are taken from it (one action per keys); the shortcut that lost them
    /// is returned, to say so.
    pub fn set(&mut self, binding: Binding) -> Option<Binding> {
        let mut lost = None;
        if !binding.accel.is_empty() {
            for other in self.bindings.iter_mut().filter(|o| !o.same_place(&binding) && o.accel == binding.accel) {
                lost = Some(other.clone());
                other.accel.clear();
            }
        }
        match self.bindings.iter_mut().find(|o| o.same_place(&binding)) {
            Some(old) => *old = binding,
            None => self.bindings.push(binding),
        }
        // A shortcut with no keys and nothing else to keep is not kept.
        self.bindings.retain(|b| !b.accel.is_empty() || b.collection.is_some());
        lost
    }
}

// ---------- what the actions remember ----------

/// How many wallpapers each screen remembers.
const HISTORY: usize = 20;

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    /// Each screen's wallpapers before the one it shows, the last one last.
    history: BTreeMap<String, Vec<PathBuf>>,
    forward: BTreeMap<String, Vec<PathBuf>>,
    /// A missing assignment means the connector inherited the running wallpaper.
    individual: BTreeMap<String, Option<PathBuf>>,
    started_for_individual: bool,
    /// The screens before the presentable mode: their file, and the wallpaper playing then
    /// (None: nothing was playing). None: the mode is off.
    before: Option<(Value, Option<PathBuf>)>,
}

impl State {
    fn from_json(v: &Value) -> Self {
        let history = v["history"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, l)| (k.clone(), l.as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect()))
            .collect();
        let before = v.get("before").filter(|b| b.is_object()).map(|b| (b["screens"].clone(), b["playing"].as_str().map(PathBuf::from)));
        let forward = serde_json::from_value(v["forward"].clone()).unwrap_or_default();
        let individual = serde_json::from_value(v["individual"].clone()).unwrap_or_default();
        let started_for_individual = v["started_for_individual"].as_bool().unwrap_or(false);
        State { history, forward, before, individual, started_for_individual }
    }

    fn to_json(&self) -> Value {
        let history: Map<String, Value> = self.history.iter().map(|(k, l)| (k.clone(), l.iter().map(|p| p.display().to_string()).collect())).collect();
        let mut v = json!({ "history": history, "forward": self.forward, "individual": self.individual, "started_for_individual": self.started_for_individual });
        if let Some((screens, playing)) = &self.before {
            v["before"] = json!({ "screens": screens, "playing": playing.as_ref().map(|p| p.display().to_string()) });
        }
        v
    }

    fn load() -> Self {
        let text = std::fs::read_to_string(file("hotkeys-state.json")).ok();
        text.and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| Self::from_json(&v)).unwrap_or_default()
    }

    fn save(&self) -> Result<(), String> {
        let path = file("hotkeys-state.json");
        let bytes = serde_json::to_vec_pretty(&self.to_json()).map_err(|e| e.to_string())?;
        crate::atomic::write_atomic(&path, &bytes).map_err(|e| e.to_string())
    }

    /// `screen` showed `old` before: remembered, once in a row.
    fn remember(&mut self, screen: &str, old: &Path) {
        self.forward.remove(screen);
        let list = self.history.entry(screen.to_owned()).or_default();
        if list.last().map(PathBuf::as_path) != Some(old) {
            list.push(old.to_path_buf());
        }
        let extra = list.len().saturating_sub(HISTORY);
        list.drain(..extra);
    }

    // The current wallpaper separates two stacks. Going back moves the cursor,
    // a new pick discards the forward branch.
    fn navigate(&mut self, screen: &str, current: &Path, next: bool, content: &crate::settings::Content) -> Option<PathBuf> {
        let (from, to) = if next { (&mut self.forward, &mut self.history) } else { (&mut self.history, &mut self.forward) };
        let list = from.get_mut(screen)?;
        let dir = std::iter::from_fn(|| list.pop()).find(|p| p.is_absolute() && p != current && p.is_dir() && content.allows_path(p))?;
        let other = to.entry(screen.to_owned()).or_default();
        other.push(current.to_path_buf());
        other.drain(..other.len().saturating_sub(HISTORY));
        Some(dir)
    }
}

// ---------- picking ----------

/// A wallpaper of `pool` at random, not one of `avoid` when there is another choice.
fn pick(pool: &[PathBuf], avoid: &[PathBuf], random: &mut impl FnMut(usize) -> usize) -> Option<PathBuf> {
    let fresh: Vec<&PathBuf> = pool.iter().filter(|p| !avoid.contains(p)).collect();
    let from: Vec<&PathBuf> = if fresh.is_empty() { pool.iter().collect() } else { fresh };
    (!from.is_empty()).then(|| from[random(from.len())].clone())
}

pub(crate) fn random_index(n: usize) -> usize {
    glib::random_int_range(0, n.clamp(1, i32::MAX as usize) as i32) as usize
}

/// The wallpapers an action picks in: the library or a collection, those Wallora plays,
/// without the mature ones when the library hides them (always without them for the
/// presentable mode).
pub(crate) fn pool(collection: Option<&str>, everyone_only: bool) -> Result<Vec<PathBuf>, String> {
    let all = wallora_library::scan();
    let list: Vec<Wallpaper> = match collection {
        Some(crate::collections::FAVORITES) => {
            let c = crate::collections::favorites_collection();
            crate::collections::members(&c, all)
        }
        Some(name) => {
            let found = crate::collections::load().into_iter().find(|c| c.name == name);
            let c = found.ok_or_else(|| trf("La collection « {0} » n'existe plus.", &[name]))?;
            crate::collections::members(&c, all)
        }
        None => all,
    };
    let content = crate::settings::Content::load();
    let listed = |w: &wallora_library::Wallpaper| content.lists(w) && (!everyone_only || !w.is_mature());
    let out: Vec<PathBuf> = list.into_iter().filter(|w| listed(w) && wallora_library::unsupported_reason(w).is_none()).map(|w| w.dir).collect();
    if out.is_empty() {
        return Err(match collection {
            Some(name) => trf("Aucun fond jouable dans la collection « {0} ».", &[&crate::collections::display_name(name)]),
            None => tr("Aucun fond jouable dans la bibliothèque."),
        });
    }
    Ok(out)
}

// ---------- the screens ----------

/// The connectors of the screens, left to right then top to bottom (« écran 1, 2, 3 »).
pub fn screen_order(screens: &[wallora_desktop::screens::Screen]) -> Vec<String> {
    let mut list: Vec<&wallora_desktop::screens::Screen> = screens.iter().filter(|s| !s.connector.is_empty()).collect();
    list.sort_by(|a, b| a.logical[0].total_cmp(&b.logical[0]).then(a.logical[1].total_cmp(&b.logical[1])));
    list.into_iter().map(|s| s.connector.clone()).collect()
}

/// The screens connected now. Needs GTK (started here for the command line).
fn connected() -> Vec<String> {
    if !gtk::is_initialized() && gtk::init().is_err() {
        return Vec::new();
    }
    screen_order(&crate::screens::now())
}

/// Gives each screen of `picks` its wallpaper, and remembers what they showed (`remember`).
/// Starts Wallora when nothing plays.
pub(crate) fn give(picks: &[(String, PathBuf)], remember: bool) -> Result<(), String> {
    write_picks(picks, remember, crate::launch::playing())
}

pub(crate) fn give_playing(picks: &[(String, PathBuf)], started: &Path) -> Result<(), String> {
    write_picks(picks, true, Some(started.to_owned()))
}

fn write_picks(picks: &[(String, PathBuf)], remember: bool, playing: Option<PathBuf>) -> Result<(), String> {
    let path = crate::screens::setups_path().ok_or_else(|| tr("Dossier de configuration introuvable."))?;
    let mut setups = crate::screens::load_setups(&path);
    let content = crate::settings::Content::load();
    if picks.iter().any(|(_, dir)| !content.allows_path(dir)) {
        return Err(tr("Fond indisponible. Choisis un autre fond."));
    }
    if remember {
        let mut state = State::load();
        for (screen, new) in picks {
            let old = setups.get(screen).and_then(|s| s.wallpaper.clone()).or_else(|| playing.clone());
            if let Some(old) = old && old != *new {
                state.remember(screen, &old);
            }
        }
        state.save()?;
    }
    for (screen, dir) in picks {
        crate::screens::set_wallpaper(&mut setups, screen, Some(dir.clone()))?;
    }
    crate::screens::save_setups(&setups, &path).map_err(|e| trf("{0} : {1}", &[&path.display().to_string(), &e.to_string()]))?;
    // Nothing plays: Wallora starts, with the first screen's wallpaper as the one it was
    // started with (each screen then shows its own, from the file just written).
    if playing.is_none()
        && let Some((_, first)) = picks.first()
    {
        crate::launch::apply(first)?;
    }
    Ok(())
}

// ---------- the actions ----------

/// Runs one action. Says what it did.
pub fn run(action: Action, screen: Option<&str>, collection: Option<&str>) -> Result<String, String> {
    let mut what = format!("action {}", action.key());
    if let Some(screen) = screen { what += &format!(" on {screen}"); }
    if let Some(collection) = collection { what += &format!(" from « {collection} »"); }
    let result = run_logged(action, screen, collection);
    match &result {
        Ok(said) if said.is_empty() => crate::journal::info(what),
        Ok(said) => crate::journal::info(format!("{what}: {said}")),
        Err(e) => crate::journal::warn(format!("{what} refused: {e}")),
    }
    result
}

fn run_logged(action: Action, screen: Option<&str>, collection: Option<&str>) -> Result<String, String> {
    let _guard = crate::rotation::settings_lock()?;
    if matches!(action, Action::Random | Action::RandomCollection | Action::Previous | Action::Next | Action::RandomAll) {
        let state = State::load();
        if state.before.is_some() || screen.map_or(!state.individual.is_empty(), |s| state.individual.contains_key(s)) {
            return Err(tr("Désactive d’abord le mode présentable sur les écrans concernés."));
        }
    }
    let need_screen = || screen.map(str::to_owned).ok_or_else(|| tr("Cette action demande un écran : --screen CONNECTEUR (ex. DP-1)."));
    match action {
        Action::Work | Action::Game | Action::Night => crate::profiles::restore(action, crate::launch::apply),
        Action::Open => Ok(String::new()),
        Action::Pause => {
            let paused = !wallora_desktop::user_paused();
            wallora_desktop::set_user_paused(paused).map_err(|e| e.to_string())?;
            Ok(if paused { tr("Fonds en pause.") } else { tr("Fonds relancés.") })
        }
        Action::Random | Action::RandomCollection => {
            let screen = need_screen()?;
            let collection = if action == Action::RandomCollection {
                Some(collection.ok_or_else(|| tr("Choisir la collection de ce raccourci dans la page Raccourcis."))?)
            } else {
                None
            };
            let pool = pool(collection, false)?;
            let path = crate::screens::setups_path();
            let now = path.map(|p| crate::screens::load_setups(&p)).and_then(|s| s.get(&screen).and_then(|s| s.wallpaper.clone())).or_else(crate::launch::playing);
            let dir = pick(&pool, &now.into_iter().collect::<Vec<_>>(), &mut random_index).ok_or_else(|| tr("Aucun fond à choisir."))?;
            give(&[(screen.clone(), dir.clone())], true)?;
            Ok(trf("{0} : {1}", &[&screen, &name(&dir)]))
        }
        Action::Previous | Action::Next => {
            let screen = need_screen()?;
            let mut state = State::load();
            let current = wallora_desktop::assign::Setups::load().get(&screen).and_then(|s| s.wallpaper.clone()).or_else(crate::launch::last);
            let next = action == Action::Next;
            let dir = current.and_then(|p| state.navigate(&screen, &p, next, &crate::settings::Content::load())).ok_or_else(|| {
                if next { trf("Pas de fond suivant pour {0}.", &[&screen]) } else { trf("Pas de fond précédent pour {0}.", &[&screen]) }
            })?;
            give(&[(screen.clone(), dir.clone())], false)?;
            state.save()?;
            Ok(trf("{0} : {1}", &[&screen, &name(&dir)]))
        }
        Action::RandomAll => {
            let screens = connected();
            if screens.is_empty() {
                return Err(tr("Aucun écran trouvé."));
            }
            let pool = pool(None, false)?;
            let picks = spread(&screens, &pool, &mut random_index);
            give(&picks, true)?;
            Ok(trf("Fond au hasard sur {0} écran(s).", &[&picks.len().to_string()]))
        }
        Action::Presentable => presentable(&connected()),
        Action::PresentableScreen => presentable_screen(&need_screen()?),
    }
}

/// One wallpaper each for `screens`, all different while the pool has enough.
fn spread(screens: &[String], pool: &[PathBuf], random: &mut impl FnMut(usize) -> usize) -> Vec<(String, PathBuf)> {
    let mut taken: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for screen in screens {
        if let Some(dir) = pick(pool, &taken, random) {
            taken.push(dir.clone());
            out.push((screen.clone(), dir));
        }
    }
    out
}

/// The presentable mode: on, every screen gets a wallpaper fit for everyone (from the
/// collection chosen for it, if any) and the screens as they were are kept; off, they are
/// given back.
fn presentable(screens: &[String]) -> Result<String, String> {
    let mut state = State::load();
    let path = crate::screens::setups_path().ok_or_else(|| tr("Dossier de configuration introuvable."))?;
    if let Some((screens, playing)) = state.before.take() {
        let setups = wallora_desktop::assign::Setups::from_json(&screens);
        let content = crate::settings::Content::load();
        if playing.iter().chain(setups.screens.values().filter_map(|s| s.wallpaper.as_ref())).any(|p| !content.allows_path(p)) {
            state.save()?;
            return Ok(tr("Mode présentable arrêté. Le fond en cours reste en place."));
        }
        crate::screens::save_setups(&setups, &path).map_err(|e| e.to_string())?;
        match playing {
            // Started by the mode: stopped again.
            None => crate::launch::stop(),
            Some(dir) if crate::launch::playing().as_deref() != Some(dir.as_path()) => {
                crate::launch::apply(&dir)?;
            }
            Some(_) => {}
        }
        state.save()?;
        return Ok(tr("Mode présentable arrêté : les fonds d'avant sont revenus."));
    }
    if screens.is_empty() {
        return Err(tr("Aucun écran trouvé."));
    }
    let picks = safe_picks(screens)?;
    let before = crate::screens::load_setups(&path).to_json();
    state.before = Some((before.clone(), crate::launch::playing()));
    state.save()?;
    if let Err(e) = give(&picks, false) {
        crate::screens::save_setups(&wallora_desktop::assign::Setups::from_json(&before), &path).map_err(|e| e.to_string())?;
        let mut state = State::load();
        state.before = None;
        state.save()?;
        return Err(e);
    }
    Ok(tr("Mode présentable : fonds tout public sur tous les écrans."))
}

/// The GTK button takes its monitor snapshot on the main thread.
pub fn toggle_all(screens: &[String]) -> Result<String, String> {
    let _guard = crate::rotation::settings_lock()?;
    presentable(screens)
}

fn safe_picks(screens: &[String]) -> Result<Vec<(String, PathBuf)>, String> {
    let config = Config::load();
    let mut picks = Vec::new();
    let mut fallback = Vec::new();
    let mut allowed = None;
    for screen in screens {
        if let Some(dir) = config.safe.get(screen) {
            // Validate again at use time: a project may have changed since selection.
            let valid = allowed.get_or_insert_with(|| pool(None, true)).as_ref().map_err(Clone::clone)?;
            if !valid.contains(dir) {
                return Err(trf("Le fond tout public de {0} n’est plus disponible.", &[screen]));
            }
            picks.push((screen.clone(), dir.clone()));
        } else {
            fallback.push(screen.clone());
        }
    }
    if !fallback.is_empty() {
        picks.extend(spread(&fallback, &pool(config.presentable.as_deref(), true)?, &mut random_index));
    }
    Ok(picks)
}

fn presentable_screen(screen: &str) -> Result<String, String> {
    let mut state = State::load();
    if state.before.is_some() {
        return Err(tr("Désactive d’abord le mode présentable global."));
    }
    let path = crate::screens::setups_path().ok_or_else(|| tr("Dossier de configuration introuvable."))?;
    let mut setups = crate::screens::load_setups(&path);
    if let Some(previous) = state.individual.remove(screen) {
        let inherited = crate::launch::playing();
        if previous.as_ref().or(inherited.as_ref()).is_some_and(|p| !crate::settings::Content::load().allows_path(p)) {
            if state.individual.is_empty() { state.started_for_individual = false; }
            state.save()?;
            return Ok(tr("Mode présentable arrêté. Le fond en cours reste en place."));
        }
        setups.set_wallpaper(screen, previous);
        crate::screens::save_setups(&setups, &path).map_err(|e| e.to_string())?;
        if state.individual.is_empty() && state.started_for_individual {
            crate::launch::stop();
            state.started_for_individual = false;
        }
        state.save()?;
        return Ok(trf("{0} : fond précédent restauré.", &[screen]));
    }
    let picks = safe_picks(&[screen.to_owned()])?;
    state.individual.insert(screen.to_owned(), setups.get(screen).and_then(|s| s.wallpaper.clone()));
    let playing = crate::launch::playing();
    state.started_for_individual |= playing.is_none();
    state.save()?;
    if let Err(error) = write_picks(&picks, false, playing) {
        crate::screens::save_setups(&setups, &path).map_err(|e| e.to_string())?;
        state.individual.remove(screen);
        if state.individual.is_empty() {
            state.started_for_individual = false;
        }
        state.save()?;
        return Err(error);
    }
    Ok(trf("{0} : {1}", &[screen, &name(&picks[0].1)]))
}

/// Read the snapshot once per tick, including the global override.
pub fn protected_screens() -> impl Fn(&str) -> bool {
    let state = State::load();
    move |screen| state.before.is_some() || state.individual.contains_key(screen)
}

pub fn any_presentable() -> bool {
    let state = State::load();
    state.before.is_some() || !state.individual.is_empty()
}

/// Whether the global presentable mode is on.
pub fn presentable_on() -> bool {
    State::load().before.is_some()
}

fn name(dir: &Path) -> String {
    wallora_library::read_wallpaper(dir, wallora_library::Source::Local).map(|w| w.title).unwrap_or_else(|| dir.display().to_string())
}

/// A short-lived desktop notification. The title is plain text, never body markup.
fn notification(message: &str) -> glib::Variant {
    use glib::variant::ToVariant;
    let title: String = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
    let hints = BTreeMap::from([("transient", true.to_variant())]);
    ("Wallora", 0u32, crate::APP_ID, title, "", Vec::<String>::new(), hints, 2000i32).to_variant()
}

pub(crate) fn announce(message: &str) {
    use gtk::gio;
    const SERVICE: &str = "org.freedesktop.Notifications";
    // A desktop without a notification daemon must still run the shortcut.
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        let _ = bus.call_sync(Some(SERVICE), "/org/freedesktop/Notifications", SERVICE, "Notify",
            Some(&notification(message)), None, gio::DBusCallFlags::NONE, 800, gio::Cancellable::NONE);
    }
}

/// Command-line use: `--action NAME [--screen CONNECTOR] [--collection NAME]`. Returns the
/// exit status when the arguments were these.
pub fn command_line(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) != Some("--action") {
        return None;
    }
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str);
    let Some(action) = args.get(1).and_then(|a| Action::from_key(a)) else {
        let names: Vec<&str> = GLOBAL.into_iter().chain(PROFILES).chain(PER_SCREEN).map(Action::key).collect();
        problem!("{}", trf("Action inconnue. Actions : {0}", &[&names.join(", ")]));
        return Some(2);
    };
    match run(action, value("--screen"), value("--collection")) {
        Ok(said) => {
            if !said.is_empty() {
                println!("{said}");
                announce(&said);
            }
            Some(0)
        }
        Err(e) => {
            eprintln!("{e}");
            announce(&e);
            Some(1)
        }
    }
}

// ---------- the desktop ----------

/// A word as the desktop reads a command (`g_shell_parse_argv`): in single quotes.
fn shell_quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The command a shortcut runs: this program with the app's own folders (the desktop runs it
/// with its own environment, which a session may keep apart), then the shortcut's arguments.
pub fn command(binding: &Binding) -> Option<String> {
    let program = crate::autostart::program()?;
    let mut words: Vec<String> = vec!["env".into()];
    words.extend(crate::autostart::app_folders().iter().map(|(var, dir)| format!("{var}={}", dir.display())));
    words.push(program.display().to_string());
    words.extend(binding.args());
    Some(words.iter().map(|w| shell_quoted(w)).collect::<Vec<_>>().join(" "))
}

/// What GNOME's settings call a shortcut.
fn gnome_name(binding: &Binding) -> String {
    let mut name = format!("Wallora : {}", binding.action.label());
    if let Some(c) = &binding.collection {
        name.push_str(&format!(" « {c} »"));
    }
    if let Some(s) = &binding.screen {
        name.push_str(&format!(" ({s})"));
    }
    name
}

/// Gives the desktop the shortcuts that have keys. Under GNOME, they become GNOME's own
/// custom shortcuts (used at once); `Ok(false)`: not GNOME, nothing written (the page gives
/// the lines to put in the desktop's configuration). Blocking: off the main thread.
pub fn desktop_sync(config: &Config) -> Result<bool, String> {
    use wallora_desktop::gnome;
    if gnome::shell_pid().is_none() {
        if crate::x11_hotkeys::available() {
            crate::x11_hotkeys::sync(config)?;
            return Ok(true);
        }
        return Ok(false);
    }
    let bus = gnome::bus().ok_or_else(|| tr("Le bus de GNOME est introuvable."))?;
    let shortcuts: Vec<gnome::CustomShortcut> = config
        .bindings
        .iter()
        .filter(|b| !b.accel.is_empty())
        .filter_map(|b| Some(gnome::CustomShortcut { slug: b.slug(), name: gnome_name(b), command: command(b)?, binding: b.accel.clone() }))
        .collect();
    gnome::set_custom_shortcuts(&gnome::shell_root(), &bus, &shortcuts)?;
    Ok(true)
}

/// The line for niri's `binds { }` block that runs `binding` (its keys as niri writes them).
pub fn niri_line(binding: &Binding) -> Option<String> {
    let program = crate::autostart::program()?;
    let keys = niri_keys(&binding.accel)?;
    let mut words = vec![program.display().to_string()];
    words.extend(binding.args());
    let quoted: Vec<String> = words.iter().map(|w| format!("\"{}\"", w.replace('\\', "\\\\").replace('"', "\\\""))).collect();
    Some(format!("{keys} {{ spawn {}; }}", quoted.join(" ")))
}

/// The line for `hyprland.conf` that runs `binding`: `bind = SUPER ALT, R, exec, <command>`.
/// Hyprland hands what follows `exec,` to the shell, so the shell-quoted command is used.
pub fn hyprland_line(binding: &Binding) -> Option<String> {
    let (mods, key) = hyprland_keys(&binding.accel)?;
    Some(format!("bind = {mods}, {key}, exec, {}", command(binding)?))
}

/// New Hyprland configurations use Lua. Escape the command again for the Lua literal.
pub fn hyprland_lua(binding: &Binding) -> Option<String> {
    let (mods, key) = hyprland_keys(&binding.accel)?;
    let chord = mods.split_whitespace().chain([key.as_str()]).collect::<Vec<_>>().join(" + ");
    let cmd = command(binding)?;
    if cmd.chars().any(char::is_control) { return None }
    Some(format!("hl.bind({chord:?}, hl.dsp.exec_cmd({cmd:?}))"))
}

/// Sway uses XKB modifiers. The command keeps each argument shell-quoted.
pub fn sway_line(binding: &Binding) -> Option<String> {
    let keys = niri_keys(&binding.accel)?;
    let keys = keys.split('+').map(|k| match k {
        "Mod" => "Mod4", "Alt" => "Mod1", other => other,
    }).collect::<Vec<_>>().join("+");
    let cmd = command(binding)?;
    if cmd.chars().any(char::is_control) { return None }
    Some(format!("bindsym {keys} exec {cmd}"))
}

/// `<Super><Alt>r` as Hyprland writes it: (`SUPER ALT`, `R`).
fn hyprland_keys(accel: &str) -> Option<(String, String)> {
    let keys = niri_keys(accel)?;
    let mut parts: Vec<&str> = keys.split('+').collect();
    let key = parts.pop()?.to_owned();
    let mods: Vec<&str> = parts.iter().map(|m| match *m { "Mod" => "SUPER", "Ctrl" => "CTRL", "Alt" => "ALT", _ => "SHIFT" }).collect();
    Some((mods.join(" "), key))
}

/// `<Super><Alt>r` as niri writes it: `Mod+Alt+R`.
fn niri_keys(accel: &str) -> Option<String> {
    let (mut mods, mut rest) = (Vec::new(), accel);
    while let Some(after) = rest.strip_prefix('<') {
        let (m, tail) = after.split_once('>')?;
        mods.push(match m.to_ascii_lowercase().as_str() {
            "super" | "meta" => "Mod",
            "control" | "primary" | "ctrl" => "Ctrl",
            "alt" | "mod1" => "Alt",
            "shift" => "Shift",
            _ => return None,
        });
        rest = tail;
    }
    if rest.is_empty() || !rest.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    let key = if rest.chars().count() == 1 { rest.to_uppercase() } else { rest.to_owned() };
    mods.push(&key);
    Some(mods.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(action: Action, screen: Option<&str>, accel: &str) -> Binding {
        Binding { action, screen: screen.map(str::to_owned), collection: None, accel: accel.to_owned() }
    }

    #[test]
    fn the_file_keeps_what_it_is_given_and_drops_what_cannot_run() {
        let mut c = Config { bindings: vec![b(Action::RandomAll, None, "<Super>r"), b(Action::Previous, Some("DP-2"), "<Super>p")], presentable: Some("Boulot".into()), safe: BTreeMap::from([("DP-1".into(), "/test/one".into())]) };
        c.bindings[1].collection = Some("x".into());
        assert_eq!(Config::from_json(&c.to_json()), c);
        // An action for one screen without its screen, an unknown action: left out.
        let v = json!({"bindings": [{"action": "random", "accel": "<Super>x"}, {"action": "explode", "accel": "<Super>y"}, {"action": "pause", "screen": "DP-1", "accel": "<Super>z"}]});
        assert_eq!(Config::from_json(&v).bindings, vec![b(Action::Pause, None, "<Super>z")]);
    }

    #[test]
    fn keys_go_to_one_action_only() {
        let mut c = Config::default();
        assert_eq!(c.set(b(Action::Random, Some("DP-1"), "<Super>r")), None);
        // The same keys for another action: the first one loses them, and is no longer kept.
        let lost = c.set(b(Action::Random, Some("DP-2"), "<Super>r"));
        assert_eq!(lost, Some(b(Action::Random, Some("DP-1"), "<Super>r")));
        assert_eq!(c.bindings, vec![b(Action::Random, Some("DP-2"), "<Super>r")]);
        // Other keys for the same action and screen replace its keys.
        c.set(b(Action::Random, Some("DP-2"), "<Super>t"));
        assert_eq!(c.bindings, vec![b(Action::Random, Some("DP-2"), "<Super>t")]);
        // Cleared: gone, unless it keeps a collection.
        c.set(b(Action::Random, Some("DP-2"), ""));
        assert!(c.bindings.is_empty());
        let mut kept = b(Action::RandomCollection, Some("DP-1"), "");
        kept.collection = Some("Anime".into());
        c.set(kept.clone());
        assert_eq!(c.bindings, vec![kept]);
    }

    #[test]
    fn a_shortcut_runs_its_action_on_its_screen() {
        let mut r = b(Action::RandomCollection, Some("HDMI-A-1"), "<Super>a");
        r.collection = Some("Mes fonds".into());
        assert_eq!(r.args(), ["--action", "random-collection", "--screen", "HDMI-A-1", "--collection", "Mes fonds"]);
        assert_eq!(r.slug(), "wallora-random-collection-hdmi-a-1");
        assert!(b(Action::Open, None, "<Super>w").args().is_empty());
    }

    #[test]
    fn picks_avoid_what_shows_while_there_is_another_choice() {
        let pool: Vec<PathBuf> = ["/a", "/b", "/c"].map(PathBuf::from).to_vec();
        let mut first = |_: usize| 0;
        assert_eq!(pick(&pool, &[PathBuf::from("/a")], &mut first), Some(PathBuf::from("/b")));
        // Only the one that shows: it is taken again rather than nothing.
        assert_eq!(pick(&pool[..1], &[PathBuf::from("/a")], &mut first), Some(PathBuf::from("/a")));
        assert_eq!(pick(&[], &[], &mut first), None);
        // Three screens, three wallpapers: all different.
        let screens: Vec<String> = ["DP-1", "DP-2", "HDMI-A-1"].map(String::from).to_vec();
        let picks = spread(&screens, &pool, &mut first);
        assert_eq!(picks.iter().map(|(_, p)| p.to_str().unwrap()).collect::<Vec<_>>(), ["/a", "/b", "/c"]);
    }

    #[test]
    fn safe_history_skips_old_entries_and_personal_exclusions() {
        let root = std::env::temp_dir().join(format!("wallora-safe-history-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut state = State::default();
        for (id, rating) in [("1", "Everyone"), ("2", "Questionable"), ("3", "Mature"), ("4", "Everyone")] {
            let path = root.join(id);
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("project.json"), json!({"title": id, "type": "video", "contentrating": rating}).to_string()).unwrap();
            state.remember("A", &path);
        }
        let content = crate::settings::Content { safe: true, show_mature: true, show_sensitive: true, excluded: ["4".into()].into(), ..Default::default() };
        assert_eq!(state.navigate("A", &root.join("4"), false, &content), Some(root.join("1")));
        assert_eq!(state.navigate("A", &root.join("1"), true, &content), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_moves_both_ways_and_a_new_choice_discards_forward_entries() {
        let mut s = State::default();
        let content = crate::settings::Content::default();
        let dirs = [Path::new("/"), Path::new("/tmp"), Path::new("/usr")];
        s.remember("A", dirs[0]);
        s.remember("A", dirs[1]);
        s.remember("B", dirs[0]);
        assert_eq!(s.navigate("A", dirs[2], false, &content).as_deref(), Some(dirs[1]));
        let mut s = State::from_json(&s.to_json());
        assert_eq!(s.navigate("A", dirs[1], true, &content).as_deref(), Some(dirs[2]));
        s.navigate("A", dirs[2], false, &content);
        s.remember("A", dirs[1]);
        assert_eq!(s.navigate("A", dirs[0], true, &content), None);
        assert_eq!(s.navigate("B", dirs[1], false, &content).as_deref(), Some(dirs[0]));
    }

    #[test]
    fn desktop_message_is_short_plain_text_and_transient() {
        let v = notification("DP-1 : A & B\nsecond line");
        assert_eq!(v.type_().as_str(), "(susssasa{sv}i)");
        assert_eq!(v.child_value(3).str(), Some("DP-1 : A & B second line"));
        assert_eq!(v.child_value(7).get::<i32>(), Some(2000));
        assert!(v.child_value(6).print(false).contains("transient"));
        assert!(notification(&"❤".repeat(200)).child_value(3).str().unwrap().chars().count() <= 100);
    }

    #[test]
    fn history_is_bounded_and_not_repeated() {
        let mut s = State::default();
        s.remember("DP-1", Path::new("/a"));
        s.remember("DP-1", Path::new("/a"));
        assert_eq!(s.history["DP-1"].len(), 1);
        for i in 0..30 {
            s.remember("DP-1", Path::new(&format!("/w{i}")));
        }
        assert_eq!(s.history["DP-1"].len(), HISTORY);
        assert_eq!(s.history["DP-1"].last().unwrap(), Path::new("/w29"));
        s.before = Some((json!({"DP-1": {"wallpaper": "/x"}}), None));
        assert_eq!(State::from_json(&s.to_json()), s);
    }

    #[test]
    fn the_desktop_gets_a_command_it_can_split() {
        assert_eq!(shell_quoted("a b"), "'a b'");
        assert_eq!(shell_quoted("l'écran"), "'l'\\''écran'");
        assert_eq!(niri_keys("<Super><Alt>r"), Some("Mod+Alt+R".into()));
        assert_eq!(niri_keys("<Control><Shift>F5"), Some("Ctrl+Shift+F5".into()));
        assert_eq!(niri_keys("<Super>"), None);
        let mut r = b(Action::Random, Some("DP-1"), "<Super>r");
        assert!(command(&r).unwrap().ends_with("' '--action' 'random' '--screen' 'DP-1'"));
        r.collection = Some("Mes \"fonds\"".into());
        assert!(niri_line(&r).unwrap().starts_with("Mod+R { spawn \""));
        assert_eq!(hyprland_keys("<Super><Alt>r"), Some(("SUPER ALT".into(), "R".into())));
        assert_eq!(hyprland_keys("<Control><Shift>F5"), Some(("CTRL SHIFT".into(), "F5".into())));
        assert_eq!(hyprland_keys("r"), Some(("".into(), "R".into())));
        assert_eq!(hyprland_keys("<Super>"), None);
        let line = hyprland_line(&r).unwrap();
        assert!(line.starts_with("bind = SUPER, R, exec, '"), "{line}");
        assert!(line.ends_with(&command(&r).unwrap()));
        r.accel = "<Super><Alt>r".into();
        assert_eq!(sway_line(&r).unwrap(), format!("bindsym Mod4+Mod1+R exec {}", command(&r).unwrap()));
        let lua = hyprland_lua(&r).unwrap();
        assert!(lua.starts_with("hl.bind(\"SUPER + ALT + R\", hl.dsp.exec_cmd("));
        assert!(lua.contains(r#"Mes \"fonds\""#));
        r.accel = "<Super>r\nexec other".into();
        assert!(sway_line(&r).is_none());
        assert!(hyprland_lua(&r).is_none());
    }

    #[test]
    fn screens_are_numbered_left_to_right() {
        use wallora_desktop::screens::{Orientation, Screen};
        let s = |c: &str, x: f64, y: f64| Screen { connector: c.into(), logical: [x, y, 100.0, 100.0], native: (1, 1), panel: (1, 1), scale: 1.0, transform: 0, primary: false, refresh_hz: None, orientation: Orientation::Landscape };
        assert_eq!(screen_order(&[s("DP-2", 2048.0, 0.0), s("DP-1", 0.0, 0.0), s("", 9.0, 0.0)]), ["DP-1", "DP-2"]);
    }
}
