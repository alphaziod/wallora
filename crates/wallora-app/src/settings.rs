//! The Settings window: quality (Wallpaper Engine's presets plus Wallora's MAX and ULTRA), frame rate,
//! sharpness and when the wallpaper pauses. Written to `~/.config/wallora/config.json` with
//! Wallpaper Engine's key names; other keys in the file are kept.
//!
//! A second page holds what the library shows: mature content (keys `showmature`, `blurmature`,
//! Wallora's own).

use adw::prelude::*;
use serde_json::{Map, Value};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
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
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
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
    if let Err(e) = write_atomic(&p, text.as_bytes()) {
        eprintln!("settings not saved ({}): {e}", p.display());
    }
}

/// Writes `path` in one step: a config.json cut short by a crash or a full disk is read as no
/// settings at all, and both sides then fall back to their preset, forgetting what was chosen.
/// The file holds the Steam account name, so it is created for the user only, and its temporary
/// file is created exclusively: a link left there by someone else is never written through.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "settings have no file name"))?;
    std::fs::create_dir_all(parent)?;
    let (temporary, mut file) = loop {
        let mut temporary = std::ffi::OsString::from(".");
        temporary.push(name);
        temporary.push(format!(".{}-{}.tmp", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
        let temporary = parent.join(temporary);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary) {
            Ok(file) => break (temporary, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    // rename replaces a link at `path` instead of writing through it.
    let done = written.and_then(|_| std::fs::rename(&temporary, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    done
}

/// What the library shows of the wallpapers rated questionable or mature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Content {
    /// Listed at all (off by default).
    pub show_mature: bool,
    /// Listed with a blurred preview.
    pub blur_mature: bool,
}

impl Content {
    fn of(cfg: &Map<String, Value>) -> Self {
        let on = |k: &str| cfg.get(k).and_then(Value::as_bool).unwrap_or(false);
        Content { show_mature: on("showmature"), blur_mature: on("blurmature") }
    }

    /// As saved in the settings file.
    pub fn load() -> Self {
        Self::of(&load())
    }
}

/// What a visit to the Settings window changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changed {
    /// Quality or pauses: the wallpaper playing must be restarted.
    pub playback: bool,
    /// What the library shows: the grid must be rebuilt.
    pub library: bool,
}

/// Interface languages offered. Placeholder for now: the interface is still French only, the choice
/// is kept in `config.json` (`language`) for when the translations arrive.
pub const LANGUAGES: [(&str, &str); 2] = [("fr", "Français"), ("en", "English")];

/// The language saved, else the system's (French when `LANG` starts with `fr`, English otherwise).
pub fn language() -> &'static str {
    let saved = load().get("language").and_then(|v| v.as_str()).and_then(|l| LANGUAGES.iter().find(|(code, _)| *code == l)).map(|(code, _)| *code);
    saved.unwrap_or_else(|| if std::env::var("LANG").unwrap_or_default().starts_with("fr") { "fr" } else { "en" })
}

/// « Langue » : saved as soon as it is chosen.
pub fn language_row() -> adw::ComboRow {
    let labels: Vec<&str> = LANGUAGES.iter().map(|(_, label)| *label).collect();
    let at = LANGUAGES.iter().position(|(code, _)| *code == language()).unwrap_or(0);
    let row = combo("Langue / Language", "L'interface est encore en français seulement : l'anglais arrive bientôt.", &labels, at);
    row.connect_selected_notify(|row| {
        if let Some((code, _)) = LANGUAGES.get(row.selected() as usize) {
            let mut cfg = load();
            cfg.insert("language".into(), (*code).into());
            save(&cfg);
        }
    });
    row
}

fn combo(title: &str, subtitle: &str, labels: &[&str], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).model(&gtk::StringList::new(labels)).build();
    row.set_selected(selected as u32);
    row
}

/// Opens the Settings window over `parent`. `on_change` runs once when it closes, if anything
/// changed, with what did.
pub fn open(parent: &impl IsA<gtk::Widget>, on_change: impl Fn(Changed) + 'static) {
    let cfg = Rc::new(RefCell::new(load()));
    let changed = Rc::new(Cell::new(false));
    let content_before = Content::of(&cfg.borrow());
    let dialog = adw::PreferencesDialog::builder().title("Réglages").build();
    let page = adw::PreferencesPage::builder().title("Lecture").icon_name("applications-graphics-symbolic").build();

    // --- quality ---
    let quality = adw::PreferencesGroup::builder()
        .title("Qualité")
.description("Les quatre premiers préréglages sont ceux de Wallpaper Engine. MAX dessine 60 images par seconde. ULTRA suit la fréquence de l'écran le plus rapide (120, 170, 240 Hz ou plus). Le fond est toujours dessiné à la résolution de chaque écran, jamais au-dessus.")
        .build();
    let c = cfg.borrow();
    let preset_now = c.get("preset").and_then(Value::as_str).unwrap_or("medium");
    let preset_i = PRESETS.iter().position(|p| p.0 == preset_now).unwrap_or(1);
    let fps_now = c.get("fps").and_then(Value::as_f64).unwrap_or(preset_rate(PRESETS[preset_i].2) as f64);
    let preset = combo("Préréglage", "Images par seconde et effets", &PRESETS.map(|p| p.1), preset_i);
    let fps = adw::SpinRow::builder()
        .title("Images par seconde")
        .subtitle("Plafonnées à la fréquence de l'écran le plus rapide")
        .adjustment(&gtk::Adjustment::new(fps_now, 1.0, preset_rate(0).max(240) as f64, 1.0, 10.0, 0.0))
        .build();
    quality.add(&preset);
    quality.add(&fps);
    page.add(&quality);

    // --- pauses (Wallpaper Engine's "Playback" settings) ---
    let pauses = adw::PreferencesGroup::builder().title("Mise en pause").description("Quand une autre fenêtre est…").build();
    let mut action_rows = Vec::new();
    for (key, title, default) in [("playbackmaximized", "Agrandie", "run"), ("playbackfullscreen", "En plein écran", "pause"), ("playbackfocus", "Au premier plan", "run")] {
        let now = c.get(key).and_then(Value::as_str).unwrap_or(default);
        let i = ACTIONS.iter().position(|a| a.0 == now).unwrap_or(0);
        let row = combo(title, "", &ACTIONS.map(|a| a.1), i);
        pauses.add(&row);
        action_rows.push((key, row));
    }
    page.add(&pauses);
    drop(c);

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

    dialog.add(&page);

    // --- library: mature content ---
    let library = adw::PreferencesPage::builder().title("Bibliothèque").icon_name("folder-pictures-symbolic").build();
    let interface = adw::PreferencesGroup::builder().title("Interface").build();
    interface.add(&language_row());
    library.add(&interface);
    let mature = adw::PreferencesGroup::builder()
        .title("Contenu mature")
        .description("Les fonds que leur auteur a classés « Sensible » ou « Mature » sur le Workshop. Les deux interrupteurs éteints : ces fonds sont listés comme les autres.")
        .build();
    // The switch reads "hide" and is on by default, so that everything off means nothing is held
    // back; the file keeps the opposite, `showmature`, off by default.
    let hide = adw::SwitchRow::builder()
        .title("Masquer le contenu mature")
        .subtitle("Ces fonds ne sont pas listés dans la bibliothèque")
        .active(!content_before.show_mature)
        .build();
    let blur = adw::SwitchRow::builder()
        .title("Flouter le contenu mature")
        .subtitle("Ces fonds sont listés, avec un aperçu flou")
        .active(content_before.blur_mature)
        .build();
    // Blurring only means something for wallpapers that are listed.
    hide.bind_property("active", &blur, "sensitive").invert_boolean().sync_create().build();
    mature.add(&hide);
    mature.add(&blur);
    library.add(&mature);
    dialog.add(&library);

    // --- Steam: the account used to download from the Workshop ---
    let steam = adw::PreferencesPage::builder().title("Steam").icon_name("folder-download-symbolic").build();
    let account = adw::PreferencesGroup::builder().title("Compte Steam").description("Pour télécharger des fonds depuis le Workshop.").build();
    account.add(&crate::account::content());
    steam.add(&account);
    dialog.add(&steam);

    dialog.connect_closed(move |_| {
        // The two switches are read as they stand when the window closes: what is saved is what was on screen.
        let content = Content { show_mature: !hide.is_active(), blur_mature: blur.is_active() };
        let what = Changed { playback: changed.get(), library: content != content_before };
        if what.library {
            let mut c = cfg.borrow_mut();
            c.insert("showmature".into(), content.show_mature.into());
            c.insert("blurmature".into(), content.blur_mature.into());
        }
        if what.playback || what.library {
            // The language row saves on its own: keep its choice over the copy read at opening.
            if let Some(language) = load().get("language").cloned() {
                cfg.borrow_mut().insert("language".into(), language);
            }
            save(&cfg.borrow());
            on_change(what);
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_written_in_one_step_and_for_the_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wallora-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        write_atomic(&path, b"{\"a\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
        // The file holds the Steam account name: nobody else needs to read it.
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        // Overwriting keeps one file, and leaves no temporary behind.
        write_atomic(&path, b"{}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.ends_with(".tmp")).count(), 0, "{names:?}");
        // A link where the settings file is must not be written through.
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "the file a link pointed at is untouched");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mature_content_is_hidden_by_default() {
        let cfg = |v: Value| Content::of(v.as_object().unwrap());
        assert_eq!(cfg(serde_json::json!({})), Content { show_mature: false, blur_mature: false });
        assert_eq!(cfg(serde_json::json!({"preset": "max", "showmature": true})), Content { show_mature: true, blur_mature: false });
        assert_eq!(cfg(serde_json::json!({"showmature": true, "blurmature": true})), Content { show_mature: true, blur_mature: true });
        // Anything that is not `true` keeps them hidden.
        assert!(!cfg(serde_json::json!({"showmature": "yes"})).show_mature);
    }
}
