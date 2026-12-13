//! The panel of a wallpaper's own settings (`project.json` → `general.properties`).
//!
//! Each change is saved (only the values that differ from the wallpaper's defaults) to
//! `~/.config/wallora/proprietes/<id>.json`; the engine rereads that file while it plays, so the
//! change shows on the desktop within half a second.

use adw::prelude::*;
use crate::i18n::tr;
use gtk::{gdk, gio, glib};
use serde_json::{Map, Value as Json};
use std::cell::RefCell;
use std::rc::Rc;
use wallora_library::Wallpaper;
use wallora_scene::{Project, Property};

struct State {
    id: String,
    /// The wallpaper's folder.
    dir: std::path::PathBuf,
    /// Its own still picture, and whether its previews are blurred (for the colour picker).
    preview: Option<std::path::PathBuf>,
    blur: bool,
    /// The theme colour GNOME's accent last followed (`schemecolor`).
    scheme_sent: Option<Json>,
    defaults: Map<String, Json>,
    values: Map<String, Json>,
    /// (condition, row) for showing/hiding rows as values change.
    conditional: Vec<(String, gtk::Widget)>,
    save: Option<glib::SourceId>,
}

/// Fills `container` with the settings of `w` (anything already there is removed); `blur`: its
/// previews are blurred (a mature wallpaper), and so is the colour picker's picture.
pub fn fill(container: &gtk::Box, w: &Wallpaper, blur: bool) {
    while let Some(c) = container.first_child() {
        container.remove(&c);
    }
    let project: Option<Project> = std::fs::read(w.dir.join("project.json")).ok().and_then(|b| wallora_scene::from_slice(&b).ok());
    let Some(project) = project else { return };
    let ordered = project.ordered_properties();
    let editable = ordered.iter().filter(|(_, p)| !matches!(p.kind.as_str(), "group" | "text")).count();
    // Wallora's own switch for the wallpaper's sound, first, when it has one.
    let has_sound = wallora_scene::sound::has_sounds(&w.dir);
    // And its own X-ray radius, when the wallpaper has the X-ray effect.
    let has_xray = wallora_scene::xray::has_xray(&w.dir);
    if editable == 0 && !has_sound && !has_xray {
        container.append(&gtk::Label::builder().label(tr("Ce fond n'a pas de réglages.")).xalign(0.0).css_classes(["dim-label", "caption"]).build());
        return;
    }

    let mut defaults: Map<String, Json> = project.default_values().into_iter().collect();
    if has_sound {
        defaults.insert(wallora_scene::sound::SOUND_KEY.to_owned(), Json::Bool(true));
    }
    if has_xray {
        defaults.insert(wallora_scene::xray::XRAY_SIZE_KEY.to_owned(), Json::from(1.0));
    }
    let mut values = defaults.clone();
    for (k, v) in wallora_library::load_user_values(&w.id) {
        if values.contains_key(&k) {
            values.insert(k, v);
        }
    }
    let scheme_sent = values.get("schemecolor").cloned();
    let state = Rc::new(RefCell::new(State { id: w.id.clone(), dir: w.dir.clone(), preview: w.preview.clone(), blur, scheme_sent, defaults, values, conditional: Vec::new(), save: None }));

    // Header: title + reset.
    let head = gtk::Box::builder().spacing(8).margin_top(8).build();
    head.append(&gtk::Label::builder().label(tr("Réglages du fond")).xalign(0.0).hexpand(true).css_classes(["heading"]).build());
    let reset = gtk::Button::builder().label(tr("Réinitialiser")).css_classes(["flat"]).tooltip_text(tr("Remettre les valeurs du fond")).build();
    head.append(&reset);
    container.append(&head);
    {
        let container = container.clone();
        let w = w.clone();
        let state = state.clone();
        reset.connect_clicked(move |_| {
            if let Some(s) = state.borrow_mut().save.take() {
                s.remove();
            }
            let _ = wallora_library::save_user_values(&w.id, &Map::new());
            fill(&container, &w, blur);
        });
    }

    let mut group = adw::PreferencesGroup::new();
    container.append(&group);
    if has_sound {
        let switch: Option<Property> = serde_json::from_value(serde_json::json!({"type": "bool", "text": tr("Son du fond"), "value": true})).ok();
        if let Some(row) = switch.and_then(|switch| row(wallora_scene::sound::SOUND_KEY, &switch, &state)) {
            row.set_tooltip_text(Some(&tr("La musique et les sons de ce fond (le volume général est dans les réglages)")));
            group.add(&row);
        }
    }
    if has_xray {
        let slider: Option<Property> = serde_json::from_value(serde_json::json!({
            "type": "slider", "text": tr("Rayon de l'X-ray"),
            "min": wallora_scene::xray::XRAY_SIZE_MIN, "max": wallora_scene::xray::XRAY_SIZE_MAX, "step": 0.05, "value": 1.0
        }))
        .ok();
        if let Some(row) = slider.and_then(|slider| row(wallora_scene::xray::XRAY_SIZE_KEY, &slider, &state)) {
            row.set_tooltip_text(Some(&tr("La taille du cercle qui montre l'autre image sous la souris (1 = celle choisie par l'auteur)")));
            group.add(&row);
        }
    }
    for (key, p) in ordered {
        if p.kind == "group" {
            group = adw::PreferencesGroup::builder().title(glib::markup_escape_text(&clean_text(&p.text))).build();
            container.append(&group);
            continue;
        }
        let Some(row) = row(key, p, &state) else { continue };
        group.add(&row);
        if p.condition.as_deref().is_some_and(|c| !c.trim().is_empty()) {
            state.borrow_mut().conditional.push((p.condition.clone().unwrap_or_default(), row.clone()));
        }
    }
    update_visibility(&state.borrow());
}

fn update_visibility(s: &State) {
    for (cond, row) in &s.conditional {
        row.set_visible(wallora_library::condition_shows(cond, &s.values));
    }
}

/// Records a new value: shows/hides dependent rows, and saves shortly after (several quick
/// changes, e.g. a slider being dragged, make one write).
fn set(state: &Rc<RefCell<State>>, key: &str, value: Json) {
    let mut s = state.borrow_mut();
    s.values.insert(key.to_owned(), value);
    update_visibility(&s);
    if let Some(old) = s.save.take() {
        old.remove();
    }
    let st = state.clone();
    s.save = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
        let mut s = st.borrow_mut();
        s.save = None;
        let changed: Map<String, Json> = s.values.iter().filter(|(k, v)| s.defaults.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Err(e) = wallora_library::save_user_values(&s.id, &changed) {
            problem!("settings of {} not saved: {e}", s.id);
        }
        // The theme colour of the wallpaper playing now: GNOME's accent follows it.
        let scheme = s.values.get("schemecolor").cloned();
        if scheme.is_some() && scheme != s.scheme_sent {
            s.scheme_sent = scheme;
            if crate::launch::playing().is_some_and(|p| p == s.dir) {
                let (dir, id) = (s.dir.clone(), s.id.clone());
                glib::spawn_future_local(async move {
                    let _ = gio::spawn_blocking(move || crate::accent::follow(&dir, &id)).await;
                    crate::accent::paint_app();
                });
            }
        }
    }));
}

/// One row for one property; `None` for what is not shown (empty text).
fn row(key: &str, p: &Property, state: &Rc<RefCell<State>>) -> Option<gtk::Widget> {
    let title = clean_text(&p.text);
    let title_or_key = if title.is_empty() { key.to_owned() } else { title.clone() };
    let current = state.borrow().values.get(key).cloned().unwrap_or(Json::Null);
    let key = key.to_owned();
    let st = state.clone();
    let widget: gtk::Widget = match p.kind.as_str() {
        "bool" => {
            let r = adw::SwitchRow::builder().title(glib::markup_escape_text(&title_or_key)).active(truthy(&current)).build();
            r.connect_active_notify(move |r| set(&st, &key, Json::Bool(r.is_active())));
            r.upcast()
        }
        "slider" => {
            let (min, max) = (p.min.unwrap_or(0.0), p.max.unwrap_or(1.0));
            let step = p.step.filter(|s| *s > 0.0).unwrap_or(if max - min > 10.0 { 1.0 } else { 0.01 });
            let integer = step.fract() == 0.0 && min.fract() == 0.0;
            let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
            scale.set_value(as_f64(&current).unwrap_or(min));
            scale.set_digits(if integer { 0 } else { 2 });
            scale.set_draw_value(true);
            scale.set_value_pos(gtk::PositionType::Left);
            scale.set_width_request(150);
            scale.set_valign(gtk::Align::Center);
            no_wheel(&scale);
            scale.connect_value_changed(move |s| {
                let v = s.value();
                set(&st, &key, if integer { Json::from(v.round() as i64) } else { Json::from((v * 1000.0).round() / 1000.0) });
            });
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&title_or_key)).build();
            r.add_suffix(&scale);
            r.upcast()
        }
        "color" => {
            let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
            let button = gtk::ColorDialogButton::new(Some(dialog));
            // The theme colour left at the wallpaper's own value: the desktop gets the colour
            // `accent` reads (from the preview when the author left it black), and the button
            // shows that one, not the black of `project.json`. Set before the signal: nothing
            // is saved until the user chooses.
            let shown = {
                let s = state.borrow();
                (key == "schemecolor" && s.defaults.get(&key) == Some(&current))
                    .then(|| crate::accent::scheme_color(&s.dir, &s.id))
                    .flatten()
            };
            match shown {
                Some([r, g, b]) => {
                    button.set_rgba(&gdk::RGBA::new(r, g, b, 1.0));
                    button.set_tooltip_text(Some(&tr("La couleur que le bureau prend de ce fond")));
                }
                None => button.set_rgba(&parse_color(&current)),
            }
            button.set_valign(gtk::Align::Center);
            button.connect_rgba_notify(move |b| {
                let c = b.rgba();
                set(&st, &key, Json::String(format!("{:.5} {:.5} {:.5}", c.red(), c.green(), c.blue())));
            });
            // The picker: a colour taken from the wallpaper's own picture.
            let pick = gtk::Button::builder().icon_name("color-select-symbolic").valign(gtk::Align::Center).css_classes(["flat"]).tooltip_text(tr("Pipette : prendre la couleur dans l'image du fond")).build();
            let (b, s) = (button.clone(), state.clone());
            pick.connect_clicked(move |p| {
                let (dir, preview, blur) = {
                    let s = s.borrow();
                    (s.dir.clone(), s.preview.clone(), s.blur)
                };
                let parent = p.root().and_downcast::<gtk::Window>();
                let b = b.clone();
                crate::pipette::open(parent, &dir, preview, blur, move |c| b.set_rgba(&c));
            });
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&title_or_key)).build();
            r.add_suffix(&pick);
            r.add_suffix(&button);
            r.set_activatable_widget(Some(&button));
            r.upcast()
        }
        "combo" => {
            let labels: Vec<String> = p.options.iter().map(|o| clean_text(&o.label)).collect();
            let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
            let r = adw::ComboRow::builder().title(glib::markup_escape_text(&title_or_key)).model(&model).build();
            if let Some(i) = p.options.iter().position(|o| same(&o.value, &current)) {
                r.set_selected(i as u32);
            }
            let options: Vec<Json> = p.options.iter().map(|o| o.value.clone()).collect();
            r.connect_selected_notify(move |r| {
                if let Some(v) = options.get(r.selected() as usize) {
                    set(&st, &key, v.clone());
                }
            });
            r.upcast()
        }
        "scenetexture" => {
            // A picture the wallpaper shows (day/night backgrounds…): its path, chosen with the file dialog.
            let r = adw::ActionRow::builder().title(glib::markup_escape_text(&title_or_key)).build();
            let shown = |r: &adw::ActionRow, path: &str| {
                let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned());
                r.set_subtitle(&glib::markup_escape_text(name.as_deref().filter(|_| !path.is_empty()).unwrap_or(&tr("Aucune image choisie"))));
            };
            let path = current.as_str().unwrap_or_default().to_owned();
            shown(&r, &path);
            let clear = gtk::Button::builder().icon_name("edit-clear-symbolic").tooltip_text(tr("Retirer l'image")).valign(gtk::Align::Center).css_classes(["flat"]).visible(!path.is_empty()).build();
            let choose = gtk::Button::builder().label(tr("Choisir…")).valign(gtk::Align::Center).build();
            {
                let (st, key, r, clear) = (st.clone(), key.clone(), r.clone(), clear.clone());
                choose.connect_clicked(move |b| {
                    let filter = gtk::FileFilter::new();
                    filter.set_name(Some(&tr("Images")));
                    filter.add_mime_type("image/png");
                    filter.add_mime_type("image/jpeg");
                    filter.add_mime_type("image/gif");
                    let filters = gio::ListStore::new::<gtk::FileFilter>();
                    filters.append(&filter);
                    let dialog = gtk::FileDialog::builder().title(tr("Choisir une image")).modal(true).filters(&filters).default_filter(&filter).build();
                    let window = b.root().and_downcast::<gtk::Window>();
                    let (st, key, r, clear) = (st.clone(), key.clone(), r.clone(), clear.clone());
                    dialog.open(window.as_ref(), gio::Cancellable::NONE, move |file| {
                        let Some(path) = file.ok().and_then(|f| f.path()) else { return };
                        let path = path.display().to_string();
                        shown(&r, &path);
                        clear.set_visible(true);
                        set(&st, &key, Json::String(path));
                    });
                });
            }
            {
                let (st, key, r) = (st.clone(), key.clone(), r.clone());
                clear.connect_clicked(move |b| {
                    shown(&r, "");
                    b.set_visible(false);
                    set(&st, &key, Json::String(String::new()));
                });
            }
            r.add_suffix(&clear);
            r.add_suffix(&choose);
            r.upcast()
        }
        "textinput" => {
            let r = adw::EntryRow::builder().title(glib::markup_escape_text(&title_or_key)).text(current.as_str().unwrap_or_default()).build();
            r.connect_changed(move |e| set(&st, &key, Json::String(e.text().to_string())));
            r.upcast()
        }
        "text" => {
            if title.is_empty() {
                return None;
            }
            let l = gtk::Label::builder().label(&title).xalign(0.0).wrap(true).margin_top(6).margin_bottom(6).margin_start(12).margin_end(12).css_classes(["caption"]).build();
            l.upcast()
        }
        _ => return None,
    };
    Some(widget)
}

/// The mouse wheel never changes a slider: it scrolls the panel, as over any other row.
/// Only a click or a drag on the slider changes the value.
fn no_wheel(scale: &gtk::Scale) {
    let c = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    c.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s = scale.clone();
    c.connect_scroll(move |_, dx, dy| {
        if let Some(sw) = s.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            for (adj, d) in [(sw.vadjustment(), dy), (sw.hadjustment(), dx)] {
                if d != 0.0 {
                    let step = (adj.page_size() / 8.0).max(24.0);
                    adj.set_value((adj.value() + d * step).clamp(adj.lower(), (adj.upper() - adj.page_size()).max(adj.lower())));
                }
            }
        }
        glib::Propagation::Stop
    });
    scale.add_controller(c);
}

fn truthy(v: &Json) -> bool {
    match v {
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Json::String(s) => s == "true" || s == "1",
        _ => false,
    }
}

fn as_f64(v: &Json) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn same(a: &Json, b: &Json) -> bool {
    a == b || as_f64(a).zip(as_f64(b)).is_some_and(|(x, y)| (x - y).abs() < 1e-9) || a.as_str().is_some_and(|s| Some(s) == b.as_str())
}

/// Wallpaper Engine colors: "r g b" with values from 0 to 1 (0 to 255 in some old wallpapers).
fn parse_color(v: &Json) -> gdk::RGBA {
    let n: Vec<f32> = v.as_str().unwrap_or("1 1 1").split_whitespace().filter_map(|x| x.parse().ok()).collect();
    let k = if n.iter().any(|x| *x > 1.0) { 255.0 } else { 1.0 };
    let c = |i: usize| n.get(i).copied().unwrap_or(1.0) / k;
    gdk::RGBA::new(c(0), c(1), c(2), 1.0)
}

/// A property's label as plain text: Wallpaper Engine's own keys translated, HTML removed.
fn clean_text(t: &str) -> String {
    let known: Option<String> = match t {
        "ui_browse_properties_scheme_color" => Some(tr("Couleur du thème")),
        "ui_browse_properties_alignment" => Some(tr("Alignement")),
        "ui_browse_properties_volume" => Some(tr("Volume")),
        "ui_browse_properties_playback_rate" => Some(tr("Vitesse de lecture")),
        // Editor words the wallpaper authors reuse as titles (seen in the library and the corpus).
        "ui_browse_properties_background_color" => Some(tr("Couleur de fond")),
        "ui_browse_properties_accent_color" => Some(tr("Couleur d'accent")),
        "ui_browse_properties_clouds" => Some(tr("Nuages")),
        "ui_browse_context_menu_default" => Some(tr("Par défaut")),
        "ui_workshop_tags_background" => Some(tr("Fond")),
        "ui_editor_importer_type_image" => Some(tr("Image")),
        "ui_editor_user_properties_type_color" => Some(tr("Couleur")),
        "ui_editor_properties_pivot_offset_x" => Some(tr("Décalage X")),
        "ui_editor_properties_pivot_offset_y" => Some(tr("Décalage Y")),
        "ui_editor_properties_alpha" => Some(tr("Opacité")),
        "ui_editor_properties_date" => Some(tr("Date")),
        "ui_editor_preset_clock_title" => Some(tr("Horloge")),
        "ui_editor_properties_particle" => Some(tr("Particules")),
        "ui_editor_effect_spin_title" => Some(tr("Rotation")),
        "ui_editor_gizmo_rotate" => Some(tr("Rotation")),
        "ui_editor_character_separation_blur" => Some(tr("Flou")),
        "ui_editor_character_separation_view_background" => Some(tr("Fond")),
        "ui_editor_welcome_modal_resize_toggle_label" => Some(tr("Taille")),
        "ui_settings_audio" => Some(tr("Audio")),
        "ui_editor_script_insert_property_text" => Some(tr("Texte")),
        "ui_editor_script_insert_property_color" => Some(tr("Couleur")),
        _ => None,
    };
    if let Some(k) = known {
        return k;
    }
    if let Some(rest) = t.strip_prefix("ui_browse_properties_") {
        return rest.replace('_', " ");
    }
    let mut out = String::new();
    let mut tag = String::new();
    let mut in_tag = false;
    for ch in t.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                if matches!(name.as_str(), "br" | "br/" | "p" | "div" | "h1" | "h2" | "h3" | "h4" | "li") {
                    out.push('\n');
                }
            }
            _ if in_tag => tag.push(ch),
            _ => out.push(ch),
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
    out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(clean_text("ui_browse_properties_scheme_color"), "Couleur du thème");
        assert_eq!(clean_text("ui_editor_importer_type_image"), "Image");
        assert_eq!(clean_text("条纹颜色 A<br>Bar color A<br><br>"), "条纹颜色 A\nBar color A");
        assert_eq!(clean_text("<img src='x'>"), "");
        assert_eq!(clean_text("<br><h4>&nbsp;&nbsp;Hello</h4>"), "Hello");
    }

    #[test]
    fn colors() {
        let c = parse_color(&Json::String("1 0.5 0".into()));
        assert_eq!((c.red(), c.green(), c.blue()), (1.0, 0.5, 0.0));
        let c = parse_color(&Json::String("255 0 0".into()));
        assert_eq!(c.red(), 1.0);
    }
}
