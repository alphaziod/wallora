//! The Settings window: quality (Wallpaper Engine's presets plus Wallora's MAX and ULTRA), frame rate,
//! sharpness and when the wallpaper pauses. Written to `~/.config/wallora/config.json` with
//! Wallpaper Engine's key names; other keys in the file are kept.
//!
//! A second page holds what the library shows: mature content (keys `showmature`, `blurmature`,
//! Wallora's own).

use adw::prelude::*;
use serde_json::{Map, Value};
use crate::i18n::{tr, trf};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// Presets as the engine knows them: key, label, frames per second (0: the screen's own rate).
/// Wallpaper Engine's `ultra` (30 i/s) is labelled "Très haute" so that ULTRA names Wallora's
/// fastest preset (key `screen`).
const PRESETS: [(&str, &str, u32); 6] = [
    ("low", "Basse — 10 i/s", 10),
    ("medium", "Moyenne — 15 i/s", 15),
    ("high", "Haute — 25 i/s", 25),
    ("ultra", "Très haute — 30 i/s", 30),
    ("max", "MAX — 60 i/s", 60),
    ("screen", "ULTRA — fréquence de l'écran", 0),
];

/// Refresh rate of the fastest screen, in Hz (GDK gives millihertz).
fn screen_rate() -> Option<u32> {
    let display = gtk::gdk::Display::default()?;
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i)?.downcast::<gtk::gdk::Monitor>().ok())
        .map(|m| m.refresh_rate())
        .filter(|&mhz| mhz > 0)
        .max()
        .map(|mhz| ((mhz as f32) / 1000.0).round() as u32)
}

/// A preset's frame rate, ULTRA's being the fastest screen's refresh rate.
fn preset_rate(rate: u32) -> u32 {
    if rate == 0 { screen_rate().unwrap_or(wallora_desktop::settings::UNKNOWN_SCREEN_RATE as u32) } else { rate }
}

/// Playback actions for "another window is maximized / fullscreen / focused".
const ACTIONS: [(&str, &str); 3] = [("run", "Continuer"), ("pause", "Pause sur cet écran"), ("pauseall", "Pause sur tous les écrans")];

pub fn path() -> Option<PathBuf> {
    // A relative XDG_CONFIG_HOME is ignored, as the launcher and the player ignore it.
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("wallora/config.json"))
}

pub fn load() -> Map<String, Value> {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn save(m: &Map<String, Value>) {
    let Some(p) = path() else { return };
    let text = serde_json::to_string_pretty(&Value::Object(m.clone())).unwrap_or_default();
    if let Err(e) = crate::atomic::write_atomic(&p, text.as_bytes()) {
        problem!("settings not saved ({}): {e}", p.display());
    }
}

/// What the library shows of the wallpapers rated « Sensible » (questionable) or mature.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Content {
    pub excluded: std::collections::BTreeSet<String>,
    /// Override the other controls without changing the saved preferences.
    pub safe: bool,
    /// Wallpapers rated « Sensible » listed at all (key `showsensitive`; before it existed,
    /// `showmature` said it for both).
    pub show_sensitive: bool,
    /// Mature wallpapers listed at all (off by default).
    pub show_mature: bool,
    /// Those listed are shown with a blurred preview.
    pub blur_mature: bool,
}

impl Content {
    fn of(cfg: &Map<String, Value>) -> Self {
        let on = |k: &str| cfg.get(k).and_then(Value::as_bool).unwrap_or(false);
        let show_mature = on("showmature");
        let show_sensitive = cfg.get("showsensitive").and_then(Value::as_bool).unwrap_or(show_mature);
        let excluded = cfg.get("safeexcluded").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        Content { excluded, safe: on("safemode"), show_sensitive, show_mature, blur_mature: on("blurmature") }
    }

    /// Whether a wallpaper of this rating is listed.
    pub fn shows(&self, rating: wallora_library::Rating) -> bool {
        if self.safe { return rating == wallora_library::Rating::Everyone; }
        match rating {
            wallora_library::Rating::Everyone => true,
            wallora_library::Rating::Questionable => self.show_sensitive,
            wallora_library::Rating::Mature => self.show_mature,
        }
    }

    /// Local copies and Workshop results share the same id.
    pub fn allows(&self, id: &str, title: &str, rating: wallora_library::Rating) -> bool {
        self.shows(rating) && (!self.safe || !self.excluded.contains(id) && neutral(title))
    }

    /// Recheck stored choices, including history, profiles and pending trials, at use time.
    pub fn allows_path(&self, path: &std::path::Path) -> bool {
        !self.safe || wallora_library::read_wallpaper(path, wallora_library::Source::Local).is_some_and(|w| self.lists(&w))
    }

    pub fn lists(&self, w: &wallora_library::Wallpaper) -> bool {
        self.allows(&w.id, &w.title, w.rating) && (!self.safe || w.tags.iter().all(|t| neutral(t)))
    }

    pub fn lists_item(&self, item: &wallora_library::steam::WorkshopItem) -> bool {
        self.allows(&item.id, &item.title, item.rating()) && (!self.safe || item.tags.iter().all(|t| neutral(t)))
    }

    /// The Workshop's age rating tags of the wallpapers left out.
    pub fn hidden_tags(&self) -> Vec<&'static str> {
        let mut tags = Vec::new();
        if self.safe || !self.show_sensitive {
            tags.push("Questionable");
        }
        if self.safe || !self.show_mature {
            tags.push("Mature");
        }
        tags
    }

    /// Whether wallpapers not rated « Tout public » that are listed get a blurred preview.
    pub fn blurs(&self) -> bool {
        !self.safe && self.blur_mature && (self.show_sensitive || self.show_mature)
    }

    /// As saved in the settings file.
    pub fn load() -> Self {
        Self::of(&load())
    }
}

/// Keep the choice across restarts without editing the wallpaper or the Steam subscription.
pub fn set_excluded(id: &str, excluded: bool) -> std::io::Result<()> {
    let path = path().ok_or_else(|| std::io::Error::other("no config directory"))?;
    let mut cfg: Map<String, Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(e),
    };
    let mut ids = Content::of(&cfg).excluded;
    if excluded { ids.insert(id.to_owned()); } else { ids.remove(id); }
    cfg.insert("safeexcluded".into(), serde_json::to_value(ids)?);
    crate::atomic::write_atomic(&path, &serde_json::to_vec_pretty(&cfg)?)
}

/// Free text in a title, tag, old journal line or release note may contain a rating too.
/// Match whole words: "image", "page" and "paysage" must remain readable.
pub fn neutral(text: &str) -> bool {
    !text.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|word|
        matches!(word, "mature" | "matures" | "sensible" | "sensibles" | "âge" | "masqué" | "masqués" | "masquée" | "masquées" | "questionable" | "sensitive" | "age" | "hidden"))
}

/// What a visit to the Settings window changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changed {
    /// Quality or pauses: the wallpaper playing must be restarted.
    pub playback: bool,
    /// What the library shows: the grid must be rebuilt.
    pub library: bool,
}

/// The graphics APIs the wallpaper can draw with: key `renderer`. None: wgpu's own choice
/// (Vulkan, else OpenGL).
pub const RENDERERS: [(&str, &str); 2] = [("vulkan", "Vulkan"), ("gl", "OpenGL")];

/// The environment the player gets for the renderer saved: `WGPU_BACKEND=gl` for OpenGL,
/// nothing for Vulkan (wgpu then falls back to OpenGL by itself when Vulkan is missing).
pub fn renderer_env() -> Option<(&'static str, &'static str)> {
    (load().get("renderer").and_then(|v| v.as_str()) == Some("gl")).then_some(("WGPU_BACKEND", "gl"))
}

/// Interface languages offered. French is the source language, English comes from `i18n/en.json`.
pub const LANGUAGES: [(&str, &str); 2] = [("fr", "Français"), ("en", "English")];

/// The language saved, else the system's (`system_language`).
pub fn language() -> &'static str {
    let saved = load().get("language").and_then(|v| v.as_str()).and_then(|l| LANGUAGES.iter().find(|(code, _)| *code == l)).map(|(code, _)| *code);
    saved.unwrap_or_else(|| system_language(|key| std::env::var(key).ok()))
}

/// The system's language as gettext finds it: `LC_ALL`, else `LC_MESSAGES`, else `LANG` names
/// the locale; `LANGUAGE`, a list of preferences, comes first unless that locale is `C`.
/// French when the first known language is French, English otherwise.
fn system_language(env: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |key: &str| env(key).filter(|v| !v.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).unwrap_or_default();
    let plain = locale.is_empty() || locale == "C" || locale == "POSIX" || locale.starts_with("C.");
    let wanted = set("LANGUAGE").filter(|_| !plain).into_iter().flat_map(|l| l.split(':').map(str::to_owned).collect::<Vec<_>>()).chain([locale]);
    for code in wanted {
        if code.starts_with("fr") {
            return "fr";
        }
        if code.starts_with("en") {
            return "en";
        }
    }
    "en"
}

#[cfg(test)]
mod language_tests {
    use super::system_language;

    fn with(pairs: &[(&str, &str)]) -> &'static str {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        system_language(move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()))
    }

    #[test]
    fn the_system_language_follows_gettext_order() {
        assert_eq!(with(&[("LANG", "fr_FR.UTF-8")]), "fr");
        assert_eq!(with(&[("LANG", "en_US.UTF-8")]), "en");
        assert_eq!(with(&[]), "en");
        // LC_ALL and LC_MESSAGES win over LANG.
        assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "fr_FR.UTF-8")]), "fr");
        assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "fr_FR.UTF-8")]), "fr");
        assert_eq!(with(&[("LANG", "fr_FR.UTF-8"), ("LC_ALL", "en_GB.UTF-8")]), "en");
        // LANGUAGE comes first, its first known language wins.
        assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "fr")]), "fr");
        assert_eq!(with(&[("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "de:en_US")]), "en");
        assert_eq!(with(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "de")]), "en");
        // Not with the C locale (gettext ignores LANGUAGE there).
        assert_eq!(with(&[("LANG", "C.UTF-8"), ("LANGUAGE", "fr")]), "en");
    }
}

/// « Langue » : saved as soon as it is chosen.
pub fn language_row() -> adw::ComboRow {
    let labels: Vec<String> = LANGUAGES.iter().map(|(_, label)| tr(label)).collect();
    let at = LANGUAGES.iter().position(|(code, _)| *code == language()).unwrap_or(0);
    let row = combo(&tr("Langue / Language"), &tr("Le changement de langue s'applique au prochain démarrage de Wallora."), &labels, at);
    row.connect_selected_notify(|row| {
        if let Some((code, _)) = LANGUAGES.get(row.selected() as usize) {
            let mut cfg = load();
            cfg.insert("language".into(), (*code).into());
            save(&cfg);
        }
    });
    row
}

/// « Extension GNOME de Wallora » : under GNOME only (elsewhere the extension carried by the app
/// stays asleep). Its state, Install / Update, the previous version when an update kept one,
/// and, unfolded, the whole procedure, by hand too.
fn extension_row() -> Option<adw::ExpanderRow> {
    use crate::extension::{self, State};
    let state = extension::state();
    if state == State::NotGnome {
        return None;
    }
    let running = extension::running();
    let row = adw::ExpanderRow::builder()
        .title(tr("Extension GNOME de Wallora"))
        .subtitle(match (state, running) {
            (State::Missing, _) => tr("Pas installée : sans elle, Wallora passe par Xwayland (moins fluide, sans pause sous les fenêtres)."),
            (State::Outdated, _) => tr("Une autre version est installée : mets-la à jour."),
            (_, false) => tr("Installée : déconnecte-toi puis reconnecte-toi pour l'activer."),
            _ => tr("Installée, à jour et active."),
        })
        .expanded(state != State::Current || !running)
        .build();
    let install = gtk::Button::builder().label(if state == State::Missing { tr("Installer") } else { tr("Mettre à jour") }).valign(gtk::Align::Center).visible(state != State::Current).css_classes(["suggested-action"]).build();
    let back = gtk::Button::builder().label(tr("Version précédente")).valign(gtk::Align::Center).visible(extension::backup_dir().join("metadata.json").is_file()).build();
    row.add_suffix(&back);
    row.add_suffix(&install);
    let folder = extension::shown_folder().map(|f| f.display().to_string()).unwrap_or_default();
    let steps = gtk::Label::builder()
        .label(trf(
            "1. Clique sur « Installer » : Wallora copie l'extension dans\n{0}\net l'active dans GNOME.\n2. Déconnecte-toi puis reconnecte-toi : GNOME ne charge une extension qu'à l'ouverture de session.\n3. Rouvre Wallora : cette ligne doit dire « active ».\n\nÀ la main : copie le dossier gnome-extension/{1} des sources de Wallora dans le dossier ci-dessus, lance « gnome-extensions enable {1} » (ou active-la dans l'appli Extensions), puis reconnecte-toi.\nUne mise à jour garde l'ancienne version : « Version précédente » la remet.",
            &[&folder, extension::UUID],
        ))
        .wrap(true)
        .xalign(0.0)
        .selectable(true)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .build();
    row.add_row(&steps);
    let after = |row: &adw::ExpanderRow, buttons: [&gtk::Button; 2], res: Result<(), String>, ok: String| {
        let done = res.is_ok();
        row.set_subtitle(&res.map_or_else(|e| trf("Échec : {0}", &[&e]), |_| ok));
        for b in buttons {
            b.set_sensitive(true);
            if done {
                b.set_visible(false);
            }
        }
    };
    {
        let (row, back) = (row.clone(), back.clone());
        install.connect_clicked(move |b| {
            b.set_sensitive(false);
            back.set_sensitive(false);
            let (row, b, back) = (row.clone(), b.clone(), back.clone());
            gtk::glib::spawn_future_local(async move {
                let res = gtk::gio::spawn_blocking(extension::install).await.unwrap_or_else(|_| Err(String::new()));
                after(&row, [&b, &back], res, tr("Installée : déconnecte-toi puis reconnecte-toi pour l'activer."));
            });
        });
    }
    {
        let (row, install) = (row.clone(), install.clone());
        back.connect_clicked(move |b| {
            b.set_sensitive(false);
            install.set_sensitive(false);
            let (row, b, install) = (row.clone(), b.clone(), install.clone());
            gtk::glib::spawn_future_local(async move {
                let res = gtk::gio::spawn_blocking(extension::restore_backup).await.unwrap_or_else(|_| Err(String::new()));
                after(&row, [&b, &install], res, tr("Version précédente remise : déconnecte-toi puis reconnecte-toi pour la charger."));
            });
        });
    }
    Some(row)
}

fn combo(title: &str, subtitle: &str, labels: &[String], selected: usize) -> adw::ComboRow {
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).model(&gtk::StringList::new(&labels)).build();
    row.set_selected(selected as u32);
    row
}

/// Opens the Settings window over `parent`. `on_change` runs once when it closes, if anything
/// changed, with what did.
pub fn open(parent: &impl IsA<gtk::Widget>, on_change: impl Fn(Changed) + 'static) {
    let cfg = Rc::new(RefCell::new(load()));
    let changed = Rc::new(Cell::new(false));
    let content_before = Content::of(&cfg.borrow());
    let dialog = adw::PreferencesDialog::builder().title(tr("Réglages")).build();
    let page = adw::PreferencesPage::builder().title(tr("Lecture")).icon_name("applications-graphics-symbolic").build();

    // --- quality ---
    let quality = adw::PreferencesGroup::builder()
        .title(tr("Qualité"))
.description(tr("Les quatre premiers préréglages sont ceux de Wallpaper Engine. MAX dessine 60 images par seconde. ULTRA suit la fréquence de l'écran le plus rapide (120, 170, 240 Hz ou plus). Le fond est dessiné au plus à la résolution de chaque écran."))
        .build();
    let c = cfg.borrow();
    let preset_now = c.get("preset").and_then(Value::as_str).unwrap_or("medium");
    let preset_i = PRESETS.iter().position(|p| p.0 == preset_now).unwrap_or(1);
    let fps_now = c.get("fps").and_then(Value::as_f64).unwrap_or(preset_rate(PRESETS[preset_i].2) as f64);
    let preset_labels: Vec<String> = PRESETS.iter().map(|p| tr(p.1)).collect();
    let preset = combo(&tr("Préréglage"), &tr("Images par seconde et effets"), &preset_labels, preset_i);
    let fps = adw::SpinRow::builder()
        .title(tr("Images par seconde"))
        .subtitle(tr("Plafonnées à la fréquence de l'écran le plus rapide"))
        .adjustment(&gtk::Adjustment::new(fps_now, 1.0, preset_rate(0).max(240) as f64, 1.0, 10.0, 0.0))
        .build();
    quality.add(&preset);
    quality.add(&fps);
    // Wallora's own: fewer pixels for a slower graphics card (`renderscale`, `resolution`).
    let scale_now = c.get("renderscale").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.5, 1.0);
    let render_scale = adw::SpinRow::builder()
        .title(tr("Résolution du rendu"))
        .subtitle(tr("En pourcentage de celle de l'écran : plus bas, moins de travail pour la carte graphique"))
        .adjustment(&gtk::Adjustment::new((scale_now * 100.0).round(), 50.0, 100.0, 5.0, 10.0, 0.0))
        .build();
    let half = adw::SwitchRow::builder()
        .title(tr("Textures en demi-résolution"))
        .subtitle(tr("Moins de mémoire graphique, images un peu moins nettes"))
        .active(c.get("resolution").and_then(Value::as_str) == Some("half"))
        .build();
    let renderer_now = c.get("renderer").and_then(Value::as_str).unwrap_or("vulkan");
    let renderer_labels: Vec<String> = RENDERERS.iter().map(|r| tr(r.1)).collect();
    let renderer = combo(&tr("Moteur de rendu"), &tr("Vulkan par défaut (repli sur OpenGL s'il manque). OpenGL : pour une carte ou un pilote où Vulkan pose problème."), &renderer_labels, RENDERERS.iter().position(|r| r.0 == renderer_now).unwrap_or(0));
    let convert = adw::SwitchRow::builder()
        .title(tr("Convertir les vidéos trop lourdes"))
        .subtitle(tr("Une seule fois par vidéo, et seulement si ton ffmpeg ne sait pas lire le H.264 avec la carte graphique"))
        .active(c.get("convertvideos").and_then(Value::as_bool).unwrap_or(true))
        .build();
    quality.add(&render_scale);
    quality.add(&half);
    quality.add(&convert);
    quality.add(&renderer);
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        renderer.connect_selected_notify(move |row| {
            let (key, _) = RENDERERS[(row.selected() as usize).min(RENDERERS.len() - 1)];
            cfg.borrow_mut().insert("renderer".into(), key.into());
            changed.set(true);
        });
    }
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        render_scale.connect_value_notify(move |row| {
            cfg.borrow_mut().insert("renderscale".into(), (row.value().round() / 100.0).into());
            changed.set(true);
        });
    }
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        half.connect_active_notify(move |row| {
            cfg.borrow_mut().insert("resolution".into(), if row.is_active() { "half" } else { "full" }.into());
            changed.set(true);
        });
    }
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        convert.connect_active_notify(move |row| {
            cfg.borrow_mut().insert("convertvideos".into(), row.is_active().into());
            changed.set(true);
        });
    }
    page.add(&quality);

    // --- pauses (Wallpaper Engine's "Playback" settings) ---
    let pauses = adw::PreferencesGroup::builder().title(tr("Mise en pause")).description(tr("Quand une autre fenêtre est…")).build();
    let action_labels: Vec<String> = ACTIONS.iter().map(|a| tr(a.1)).collect();
    let mut action_rows = Vec::new();
    let native = wallora_desktop::wayland::Desktop::current().is_some_and(|d| d.checks_work_area());
    let maximized = if native || wallora_desktop::gnome::shell_pid().is_some() { "pause" } else { "run" };
    for (key, title, default) in [("playbackmaximized", "Agrandie", maximized), ("playbackfullscreen", "En plein écran", "pause"), ("playbackfocus", "Au premier plan", "run")] {
        if native && key == "playbackfocus" { continue; }
        let now = c.get(key).and_then(Value::as_str).unwrap_or(default);
        let i = ACTIONS.iter().position(|a| a.0 == now).unwrap_or(0);
        let row = combo(&tr(title), "", &action_labels, i);
        pauses.add(&row);
        action_rows.push((key, row));
    }
    page.add(&pauses);
    // Not about another window: a group of its own.
    let power = adw::PreferencesGroup::builder().title(tr("Énergie")).build();
    {
        let now = c.get("playbackonbattery").and_then(Value::as_str).unwrap_or("run");
        let i = ACTIONS.iter().position(|a| a.0 == now).unwrap_or(0);
        let row = combo(&tr("Sur batterie"), &tr("Quand l'ordinateur n'est plus branché sur le secteur"), &action_labels, i);
        power.add(&row);
        action_rows.push(("playbackonbattery", row));
    }
    page.add(&power);

    // --- the sound the wallpapers carry (Wallora's own keys) ---
    let sound = adw::PreferencesGroup::builder().title(tr("Son des fonds")).description(tr("Le son que certains fonds jouent eux-mêmes (musique, bruitages). Pour un seul fond : « Son du fond » dans ses réglages.")).build();
    let muted = adw::SwitchRow::builder().title(tr("Couper le son de tous les fonds")).active(c.get("soundmuted").and_then(Value::as_bool).unwrap_or(false)).build();
    let volume_now = c.get("soundvolume").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 1.0);
    let volume = adw::SpinRow::builder()
        .title(tr("Volume"))
        .subtitle(tr("En pourcentage du volume prévu par chaque fond"))
        .adjustment(&gtk::Adjustment::new((volume_now * 100.0).round(), 0.0, 100.0, 5.0, 10.0, 0.0))
        .build();
    muted.bind_property("active", &volume, "sensitive").invert_boolean().sync_create().build();
    sound.add(&muted);
    sound.add(&volume);
    page.add(&sound);

    // --- Wallpaper Engine's files: scenes need them; a copy lets Wallpaper Engine go ---
    page.add(&we_files_group());

    // --- the programs Wallora runs: only those this machine does not have ---
    let required = adw::PreferencesGroup::builder().title(tr("Programmes requis")).build();
    let missing: Vec<wallora_desktop::programs::Program> = wallora_desktop::programs::programs().into_iter().filter(|p| !p.found).collect();
    if missing.is_empty() {
        required.add(&adw::ActionRow::builder().title(tr("Tout est installé")).build());
    } else {
        for p in missing {
            // What is lost without it, then the package that holds it.
            let subtitle = format!("{} · {}", tr(p.loses), tr(p.packages));
            required.add(&adw::ActionRow::builder().title(gtk::glib::markup_escape_text(p.name)).subtitle(gtk::glib::markup_escape_text(&subtitle)).build());
        }
    }
    page.add(&required);
    drop(c);
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        muted.connect_active_notify(move |row| {
            cfg.borrow_mut().insert("soundmuted".into(), row.is_active().into());
            changed.set(true);
        });
    }
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        volume.connect_value_notify(move |row| {
            cfg.borrow_mut().insert("soundvolume".into(), (row.value().round() / 100.0).into());
            changed.set(true);
        });
    }

    // A preset sets its own frame rate; a frame rate typed by hand is kept beside the preset.
    let syncing = Rc::new(Cell::new(false));
    {
        let (cfg, changed, fps, syncing) = (cfg.clone(), changed.clone(), fps.clone(), syncing.clone());
        preset.connect_selected_notify(move |row| {
            let (key, _, rate) = PRESETS[(row.selected() as usize).min(PRESETS.len() - 1)];
            let mut c = cfg.borrow_mut();
            c.insert("preset".into(), key.into());
            c.remove("fps");
            changed.set(true);
            syncing.set(true);
            fps.set_value(preset_rate(rate) as f64);
            syncing.set(false);
        });
    }
    {
        let (cfg, changed, syncing) = (cfg.clone(), changed.clone(), syncing.clone());
        fps.connect_value_notify(move |row| {
            if syncing.get() {
                return;
            }
            cfg.borrow_mut().insert("fps".into(), (row.value().round() as u64).into());
            changed.set(true);
        });
    }
    for (key, row) in action_rows {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        row.connect_selected_notify(move |row| {
            let a = ACTIONS[(row.selected() as usize).min(ACTIONS.len() - 1)].0;
            cfg.borrow_mut().insert(key.into(), a.into());
            changed.set(true);
        });
    }

    // --- desktop: what the wallpaper changes outside itself ---
    let desktop = adw::PreferencesGroup::builder().title(tr("Bureau")).build();
    let accent = adw::SwitchRow::builder()
        .title(tr("Couleur d'accent depuis le fond"))
        .subtitle(tr("GNOME, ses dossiers, les applis GTK et Wallora prennent la couleur exacte du fond ; tout revient comme avant à l'arrêt"))
        .active(crate::accent::enabled())
        .build();
    // Saved as soon as it is switched, like the language: nothing to restart.
    accent.connect_active_notify(|row| {
        let mut cfg = load();
        cfg.insert(crate::accent::KEY.into(), row.is_active().into());
        save(&cfg);
        if !row.is_active() {
            gtk::glib::spawn_future_local(async {
                let _ = gtk::gio::spawn_blocking(crate::accent::restore).await;
                crate::accent::paint_app();
            });
        }
    });
    desktop.add(&accent);
    let start = adw::SwitchRow::builder()
        .title(tr("Lancer le fond à l'ouverture de session"))
        .subtitle(tr("Le dernier fond appliqué reprend tout seul quand tu te connectes, sans ouvrir Wallora"))
        .active(crate::autostart::enabled())
        .build();
    // Written at once: it is a file of the desktop, not a value of Wallora's settings.
    start.connect_active_notify(|row| {
        if let Err(e) = crate::autostart::set(row.is_active()) {
            problem!("autostart not changed: {e}");
            row.set_subtitle(&trf("Impossible : {0}", &[&e.to_string()]));
        }
    });
    desktop.add(&start);
    if let Some(row) = extension_row() {
        desktop.add(&row);
    }
    page.add(&desktop);

    dialog.add(&page);

    // --- library: mature content ---
    let library = adw::PreferencesPage::builder().title(tr("Bibliothèque")).icon_name("folder-pictures-symbolic").build();
    let interface = adw::PreferencesGroup::builder().title(tr("Interface")).build();
    interface.add(&language_row());
    let safe = adw::SwitchRow::builder()
        .title(tr("Mode safe"))
        .subtitle(tr("Limiter les choix aux fonds tout public. Le fond en cours reste en place."))
        .active(content_before.safe)
        .build();
    interface.add(&safe);
    library.add(&interface);
    let mature = adw::PreferencesGroup::builder()
        .title(tr("Contenu sensible et mature"))
        .description(tr("Les fonds que leur auteur a classés « Sensible » ou « Mature » sur le Workshop. Les interrupteurs éteints : ces fonds sont listés comme les autres."))
        .build();
    // The switches read "hide" and are on by default, so that everything off means nothing is
    // held back; the file keeps the opposite, `showsensitive` / `showmature`, off by default.
    let hide_sensitive = adw::SwitchRow::builder()
        .title(tr("Masquer le contenu sensible"))
        .subtitle(tr("Les fonds classés « Sensible » ne sont pas listés"))
        .active(!content_before.show_sensitive)
        .build();
    let hide = adw::SwitchRow::builder()
        .title(tr("Masquer le contenu mature"))
        .subtitle(tr("Les fonds classés « Mature » ne sont pas listés"))
        .active(!content_before.show_mature)
        .build();
    let blur = adw::SwitchRow::builder()
        .title(tr("Flouter le contenu sensible ou mature"))
        .subtitle(tr("Ceux qui sont listés ont un aperçu flou"))
        .active(content_before.blur_mature)
        .build();
    // Blurring only means something when one of the two is listed.
    let blur_sensitive = {
        let (a, b, blur) = (hide_sensitive.clone(), hide.clone(), blur.clone());
        move || blur.set_sensitive(!(a.is_active() && b.is_active()))
    };
    blur_sensitive();
    let follow = std::rc::Rc::new(blur_sensitive);
    for row in [&hide_sensitive, &hide] {
        let follow = follow.clone();
        row.connect_active_notify(move |_| follow());
    }
    mature.add(&hide_sensitive);
    mature.add(&hide);
    mature.add(&blur);
    mature.set_visible(!safe.is_active());
    library.add(&mature);
    safe.connect_active_notify(move |row| mature.set_visible(!row.is_active()));
    library.add(&crate::update_ui::settings_group(&dialog));
    dialog.add(&library);

    // --- Steam: the account used to download from the Workshop ---
    let steam = adw::PreferencesPage::builder().title(tr("Steam")).icon_name("folder-download-symbolic").build();
    let account = adw::PreferencesGroup::builder().title(tr("Compte Steam")).description(tr("Pour télécharger des fonds depuis le Workshop.")).build();
    account.add(&crate::account::content());
    steam.add(&account);
    dialog.add(&steam);

    dialog.connect_closed(move |_| {
        // The two switches are read as they stand when the window closes: what is saved is what was on screen.
        let content = Content { excluded: content_before.excluded.clone(), safe: safe.is_active(), show_sensitive: !hide_sensitive.is_active(), show_mature: !hide.is_active(), blur_mature: blur.is_active() };
        let what = Changed { playback: changed.get(), library: content != content_before };
        if what.library {
            let mut c = cfg.borrow_mut();
            c.insert("safemode".into(), content.safe.into());
            c.insert("showmature".into(), content.show_mature.into());
            c.insert("showsensitive".into(), content.show_sensitive.into());
            c.insert("blurmature".into(), content.blur_mature.into());
        }
        if what.playback || what.library {
            if let Some(value) = load().get(crate::update::CHECK_KEY).cloned() {
                cfg.borrow_mut().insert(crate::update::CHECK_KEY.into(), value);
            }
            // The language row saves on its own: keep its choice over the copy read at opening.
            if let Some(language) = load().get("language").cloned() {
                cfg.borrow_mut().insert("language".into(), language);
            }
            if let Some(accent) = load().get(crate::accent::KEY).cloned() {
                cfg.borrow_mut().insert(crate::accent::KEY.into(), accent);
            }
            save(&cfg.borrow());
        }
        // The extension can change without altering config.json.
        on_change(what);
    });
    dialog.present(Some(parent));
}

/// Where Wallpaper Engine's files are found, and a button that copies them into Wallora so
/// that Wallpaper Engine can be uninstalled from Steam (the copy is never made over a folder or
/// a link already there).
fn we_files_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Fichiers de Wallpaper Engine"))
        .description(tr("Les fonds « scène » utilisent ses shaders. Une fois copiés dans Wallora, Wallpaper Engine peut être désinstallé de Steam."))
        .build();
    let row = adw::ActionRow::builder().title(tr("Recherche…")).build();
    let copy = gtk::Button::builder().label(tr("Copier dans Wallora")).valign(gtk::Align::Center).css_classes(["suggested-action"]).visible(false).build();
    row.add_suffix(&copy);
    group.add(&row);
    we_files_refresh(&row, &copy, None);
    let r = row.clone();
    copy.connect_clicked(move |b| {
        let Some(from) = wallora_library::we_assets() else { return };
        b.set_sensitive(false);
        b.set_label(&tr("Copie…"));
        let (row, b) = (r.clone(), b.clone());
        gtk::glib::spawn_future_local(async move {
            let done = gtk::gio::spawn_blocking(move || wallora_library::copy_we_assets(&from, &wallora_library::wallora_assets()).map_err(|e| e.to_string())).await;
            let error = match done {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some(tr("la copie s'est arrêtée")),
            };
            b.set_label(&tr("Copier dans Wallora"));
            b.set_sensitive(true);
            we_files_refresh(&row, &b, error);
        });
    });
    group
}

/// Says where the files are (read off the main thread: the size walks the folder).
fn we_files_refresh(row: &adw::ActionRow, copy: &gtk::Button, error: Option<String>) {
    let (row, copy) = (row.clone(), copy.clone());
    gtk::glib::spawn_future_local(async move {
        let found = gtk::gio::spawn_blocking(|| {
            let from = wallora_library::we_assets_from();
            let size = from.as_ref().map(|f| wallora_library::folder_size(f.path())).unwrap_or(0);
            let copy_there = std::fs::symlink_metadata(wallora_library::wallora_assets()).is_ok();
            (from, size, copy_there)
        })
        .await;
        let Ok((from, size, copy_there)) = found else { return };
        let size = gtk::glib::format_size(size).to_string();
        let esc = |t: &str| gtk::glib::markup_escape_text(t).to_string();
        use wallora_library::AssetsFrom;
        let (title, subtitle, can_copy) = match &from {
            None => (tr("Introuvables"), tr("Installe Wallpaper Engine dans Steam (avec Proton), puis reviens ici pour copier ses fichiers dans Wallora."), false),
            Some(AssetsFrom::Wallora(p)) => {
                let title = match std::fs::read_link(p) {
                    Ok(target) => trf("Lien vers {0}", &[&target.display().to_string()]),
                    Err(_) => tr("Copiés dans Wallora"),
                };
                (title, trf("{0} · Wallpaper Engine peut être désinstallé de Steam.", &[&size]), false)
            }
            Some(AssetsFrom::Steam(p) | AssetsFrom::Env(p)) if copy_there => {
                (trf("Trouvés : {0}", &[&p.display().to_string()]), trf("{0} · Une copie existe déjà dans Wallora : Wallpaper Engine peut être désinstallé de Steam.", &[&size]), false)
            }
            Some(AssetsFrom::Steam(p) | AssetsFrom::Env(p)) => {
                (trf("Trouvés : {0}", &[&p.display().to_string()]), trf("{0} · Copie-les dans Wallora pour pouvoir désinstaller Wallpaper Engine.", &[&size]), true)
            }
        };
        row.set_title(&esc(&title));
        let subtitle = match error {
            Some(e) => trf("Copie impossible : {0}", &[&e]),
            None => subtitle,
        };
        row.set_subtitle(&esc(&subtitle));
        copy.set_visible(can_copy);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_program_the_settings_name_has_an_english_text() {
        // The texts come from `wallora-desktop`: `tr` is given a value, not a literal, so the
        // catalogue is checked here.
        for p in wallora_desktop::programs::programs() {
            assert!(crate::i18n::has_english(p.loses), "no English text for {:?}", p.loses);
        }
    }

    #[test]
    fn safe_text_matches_words_in_both_languages() {
        for word in ["Mature", "Sensible", "d’âge", "masqués", "masqué", "age", "sensitive", "hidden", "Questionable"] {
            assert!(!neutral(&format!(" · {word}.")));
        }
        assert!(neutral("Image · page 1 · paysage"));
    }

    #[test]
    fn mature_content_is_hidden_by_default() {
        let cfg = |v: Value| Content::of(v.as_object().unwrap());
        assert_eq!(cfg(serde_json::json!({})), Content { excluded: Default::default(), safe: false, show_sensitive: false, show_mature: false, blur_mature: false });
        // Saved before « Sensible » had its own switch: `showmature` said it for both.
        assert_eq!(cfg(serde_json::json!({"preset": "max", "showmature": true})), Content { excluded: Default::default(), safe: false, show_sensitive: true, show_mature: true, blur_mature: false });
        assert_eq!(cfg(serde_json::json!({"showmature": true, "blurmature": true})), Content { excluded: Default::default(), safe: false, show_sensitive: true, show_mature: true, blur_mature: true });
        let only_sensitive = cfg(serde_json::json!({"showmature": false, "showsensitive": true}));
        assert_eq!(only_sensitive, Content { excluded: Default::default(), safe: false, show_sensitive: true, show_mature: false, blur_mature: false });
        use wallora_library::Rating;
        assert!(only_sensitive.shows(Rating::Everyone) && only_sensitive.shows(Rating::Questionable) && !only_sensitive.shows(Rating::Mature));
        assert_eq!(only_sensitive.hidden_tags(), ["Mature"]);
        assert_eq!(cfg(serde_json::json!({})).hidden_tags(), ["Questionable", "Mature"]);
        // Anything that is not `true` keeps them hidden.
        assert!(!cfg(serde_json::json!({"showmature": "yes"})).show_mature);
    }
}
