//! The Settings window: quality (Wallpaper Engine's presets plus Wallora's MAX), frame rate,
//! sharpness and when the wallpaper pauses. Written to `~/.config/wallora/config.json` with
//! Wallpaper Engine's key names; other keys in the file are kept.

use adw::prelude::*;
use serde_json::{Map, Value};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// Presets as the engine knows them: key, label, frames per second.
const PRESETS: [(&str, &str, u32); 5] = [
    ("low", "Basse — 10 i/s", 10),
    ("medium", "Moyenne — 15 i/s", 15),
    ("high", "Haute — 25 i/s", 25),
    ("ultra", "Ultra — 30 i/s", 30),
    ("max", "MAX — jusqu'à 240 i/s (Hz de l'écran)", 240),
];

/// Sharpness: the scene drawn at this many times the screen's size, then scaled down.
const SCALES: [(f64, &str); 3] = [(1.0, "Normale (×1)"), (1.5, "Fine (×1,5)"), (2.0, "Très fine (×2)")];

/// Playback actions for "another window is maximized / fullscreen / focused".
const ACTIONS: [(&str, &str); 3] = [("run", "Continuer"), ("pause", "Pause sur cet écran"), ("pauseall", "Pause sur tous les écrans")];

pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("wallora/config.json"))
}

fn load() -> Map<String, Value> {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save(m: &Map<String, Value>) {
    let Some(p) = path() else { return };
    let text = serde_json::to_string_pretty(&Value::Object(m.clone())).unwrap_or_default();
    if let Err(e) = std::fs::create_dir_all(p.parent().unwrap_or(&p)).and_then(|_| std::fs::write(&p, text)) {
        eprintln!("settings not saved ({}): {e}", p.display());
    }
}

fn combo(title: &str, subtitle: &str, labels: &[&str], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).model(&gtk::StringList::new(labels)).build();
    row.set_selected(selected as u32);
    row
}

/// Opens the Settings window over `parent`. `on_change` runs once when it closes, if anything
/// changed (the wallpaper playing is restarted with the new settings).
pub fn open(parent: &impl IsA<gtk::Widget>, on_change: impl Fn() + 'static) {
    let cfg = Rc::new(RefCell::new(load()));
    let changed = Rc::new(Cell::new(false));
    let dialog = adw::PreferencesDialog::builder().title("Réglages").build();
    let page = adw::PreferencesPage::builder().title("Lecture").icon_name("applications-graphics-symbolic").build();

    // --- quality ---
    let quality = adw::PreferencesGroup::builder()
        .title("Qualité")
        .description("Les quatre premiers préréglages sont ceux de Wallpaper Engine. MAX suit la fréquence de l'écran le plus rapide (240 Hz au plus) : très fluide, mais la carte graphique travaille beaucoup plus.")
        .build();
    let c = cfg.borrow();
    let preset_now = c.get("preset").and_then(Value::as_str).unwrap_or("medium");
    let preset_i = PRESETS.iter().position(|p| p.0 == preset_now).unwrap_or(1);
    let fps_now = c.get("fps").and_then(Value::as_f64).unwrap_or(PRESETS[preset_i].2 as f64);
    let scale_now = c.get("renderscale").and_then(Value::as_f64).unwrap_or(1.0);
    let preset = combo("Préréglage", "Images par seconde et effets", &PRESETS.map(|p| p.1), preset_i);
    let fps = adw::SpinRow::builder()
        .title("Images par seconde")
        .subtitle("Plafonnées à la fréquence de l'écran le plus rapide")
        .adjustment(&gtk::Adjustment::new(fps_now, 1.0, 240.0, 1.0, 10.0, 0.0))
        .build();
    let scale_i = SCALES.iter().position(|s| (s.0 - scale_now).abs() < 0.01).unwrap_or(0);
    let scale = combo("Netteté", "Dessine plus grand puis réduit : bords plus nets, plus de travail pour la carte graphique", &SCALES.map(|s| s.1), scale_i);
    quality.add(&preset);
    quality.add(&fps);
    quality.add(&scale);
    page.add(&quality);

    // --- pauses (Wallpaper Engine's "Playback" settings) ---
    let pauses = adw::PreferencesGroup::builder().title("Mise en pause").description("Quand une autre fenêtre est…").build();
    let mut action_rows = Vec::new();
    for (key, title, default) in [("playbackmaximized", "Agrandie", "pause"), ("playbackfullscreen", "En plein écran", "pause"), ("playbackfocus", "Au premier plan", "run")] {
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
            fps.set_value(rate as f64);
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
    {
        let (cfg, changed) = (cfg.clone(), changed.clone());
        scale.connect_selected_notify(move |row| {
            let s = SCALES[(row.selected() as usize).min(SCALES.len() - 1)].0;
            let mut c = cfg.borrow_mut();
            if s == 1.0 {
                c.remove("renderscale");
            } else {
                c.insert("renderscale".into(), s.into());
            }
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
    dialog.connect_closed(move |_| {
        if changed.get() {
            save(&cfg.borrow());
            on_change();
        }
    });
    dialog.present(Some(parent));
}
