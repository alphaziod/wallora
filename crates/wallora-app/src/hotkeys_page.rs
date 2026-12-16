//! The « Raccourcis » page of the main window: a key for each of Wallora's actions, for every
//! screen at once and for each screen. A key is set in place: the row listens, the next keys
//! pressed become its shortcut (Échap cancels, Retour arrière clears). No shortcut is set by
//! default.
//!
//! Under GNOME the shortcuts become GNOME's own custom shortcuts at once; elsewhere the page
//! gives the lines to put in the desktop's configuration.

use crate::hotkeys::{self, Action, Binding, Config};
use crate::i18n::{tr, trf};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// What the page asks of the main window: say a line in the bottom bar.
pub type Say = Rc<dyn Fn(String)>;

struct Page {
    root: gtk::Box,
    config: RefCell<Config>,
    say: Say,
    /// The row listening for keys, to stop it when another one starts.
    listening: RefCell<Option<gtk::Button>>,
}

/// The page, and the function that builds it again (the screens may have changed).
pub fn page(say: Say) -> (gtk::Widget, Rc<dyn Fn()>) {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let page = Rc::new(Page { root: root.clone(), config: RefCell::new(Config::load()), say, listening: RefCell::new(None) });
    let rebuild: Rc<dyn Fn()> = {
        let page = Rc::downgrade(&page);
        Rc::new(move || {
            if let Some(page) = page.upgrade() {
                *page.config.borrow_mut() = Config::load();
                page.build();
            }
        })
    };
    page.build();
    // The page lives as long as its widget.
    let keep = RefCell::new(Some(page));
    root.connect_destroy(move |_| {
        keep.borrow_mut().take();
    });
    (root.upcast(), rebuild)
}

impl Page {
    fn build(self: &Rc<Self>) {
        while let Some(c) = self.root.first_child() {
            self.root.remove(&c);
        }
        *self.listening.borrow_mut() = None;
        let prefs = adw::PreferencesPage::new();

        let intro = adw::PreferencesGroup::builder()
            .title(tr("Raccourcis clavier"))
            .description(tr("Clique sur une touche puis appuie sur la combinaison voulue. Échap annule, Retour arrière efface. Aucun raccourci n'est mis par défaut."))
            .build();
        prefs.add(&intro);

        let global = adw::PreferencesGroup::builder().title(tr("Tous les écrans")).build();
        for action in hotkeys::GLOBAL {
            global.add(&self.row(action, None));
        }
        global.add(&self.presentable_row());
        prefs.add(&global);
        let profiles = adw::PreferencesGroup::builder().title(tr("Profils"))
            .description(tr("Mémoriser remplace ce profil par les fonds, modes d’affichage, rotations, règles et réglages de lecture actuels.")).build();
        for action in hotkeys::PROFILES {
            let row = self.row(action, None);
            for (save, label) in [(true, tr("Mémoriser")), (false, tr("Appliquer"))] {
                let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
                let say = self.say.clone();
                b.connect_clicked(move |b| {
                    let (b, say) = (b.clone(), say.clone());
                    b.set_sensitive(false);
                    glib::spawn_future_local(async move {
                        let result = gio::spawn_blocking(move || {
                            if save { crate::profiles::save(action) } else { hotkeys::run(action, None, None) }
                        }).await;
                        if let Ok(Ok(text) | Err(text)) = result { say(text); }
                        b.set_sensitive(true);
                    });
                });
                row.add_suffix(&b);
            }
            profiles.add(&row);
        }
        prefs.add(&profiles);

        let screens = hotkeys::screen_order(&crate::screens::now());
        let mut selectors = Vec::new();
        for (i, connector) in screens.iter().enumerate() {
            let group = adw::PreferencesGroup::builder().title(trf("Écran {0} — {1}", &[&(i + 1).to_string(), connector])).build();
            for action in hotkeys::PER_SCREEN {
                group.add(&self.row(action, Some(connector)));
            }
            let choice = adw::ComboRow::builder().title(tr("Fond tout public")).enable_search(true).sensitive(false).build();
            group.add(&choice);
            selectors.push((connector.clone(), choice));
            prefs.add(&group);
        }
        self.load_choices(selectors);
        // Shortcuts kept for a screen that is not plugged in now: listed, to clear them.
        let away: Vec<Binding> = self.config.borrow().bindings.iter().filter(|b| b.screen.as_ref().is_some_and(|s| !screens.contains(s))).cloned().collect();
        if !away.is_empty() {
            let group = adw::PreferencesGroup::builder().title(tr("Écrans débranchés")).description(tr("Ces raccourcis reviennent quand l'écran est rebranché.")).build();
            for b in away {
                group.add(&self.row(b.action, b.screen.as_deref()));
            }
            prefs.add(&group);
        }

        prefs.add(&self.desktop_group());
        prefs.set_vexpand(true);
        self.root.append(&prefs);
    }

    fn load_choices(self: &Rc<Self>, selectors: Vec<(String, adw::ComboRow)>) {
        if selectors.is_empty() {
            return;
        }
        let page = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(entries) = gio::spawn_blocking(|| {
                let content = crate::settings::Content::load();
                wallora_library::scan().into_iter()
                    .filter(|w| !w.is_mature() && content.lists(w) && wallora_library::unsupported_reason(w).is_none())
                    .map(|w| (w.title, w.dir)).collect::<Vec<_>>()
            }).await else { return };
            let Some(page) = page.upgrade() else { return };
            let model = gtk::StringList::new(&[&tr("Choix automatique dans la collection")]);
            for (name, _) in &entries {
                model.append(name);
            }
            let entries = Rc::new(entries);
            for (connector, row) in selectors {
                let current = page.config.borrow().safe.get(&connector).cloned();
                let index = current.as_ref().and_then(|path| entries.iter().position(|(_, p)| p == path));
                row.set_model(Some(&model));
                if current.is_some() && index.is_none() {
                    row.set_selected(gtk::INVALID_LIST_POSITION);
                    row.set_subtitle(&tr("Fond indisponible. Choisis un autre fond."));
                } else {
                    row.set_selected(index.map_or(0, |i| i as u32 + 1));
                }
                row.set_sensitive(true);
                let (page, entries) = (page.clone(), entries.clone());
                row.connect_selected_notify(move |r| {
                    let mut config = page.config.borrow_mut();
                    if let Some((_, dir)) = (r.selected() as usize).checked_sub(1).and_then(|i| entries.get(i)) {
                        config.safe.insert(connector.clone(), dir.clone());
                    } else {
                        config.safe.remove(&connector);
                    }
                    r.set_subtitle("");
                    if let Err(error) = config.save() {
                        (page.say)(error);
                    }
                });
            }
        });
    }

    /// The row of one action: its name, its keys (a button that listens when clicked), and for
    /// the collection action the collection it picks in.
    fn row(self: &Rc<Self>, action: Action, screen: Option<&str>) -> adw::ActionRow {
        let current = self.config.borrow().get(action, screen).cloned();
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&action.label())).build();
        if matches!(action, Action::Presentable | Action::PresentableScreen) {
            let toggle = gtk::Button::builder().label(tr("Basculer")).valign(gtk::Align::Center).build();
            let (say, screen) = (self.say.clone(), screen.map(str::to_owned));
            toggle.connect_clicked(move |b| {
                let (say, screen, b) = (say.clone(), screen.clone(), b.clone());
                let screens = hotkeys::screen_order(&crate::screens::now());
                b.set_sensitive(false);
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || match screen {
                        Some(s) => hotkeys::run(action, Some(&s), None),
                        None => hotkeys::toggle_all(&screens),
                    }).await;
                    if let Ok(Ok(text) | Err(text)) = result {
                        say(text);
                    }
                    b.set_sensitive(true);
                });
            });
            row.add_suffix(&toggle);
        }
        if action == Action::RandomCollection {
            let names: Vec<String> = crate::collections::for_rotation().into_iter().map(|c| c.name).collect();
            let mut shown = vec![tr("Choisir une collection")];
            shown.extend(names.iter().map(|n| crate::collections::display_name(n)));
            let list = gtk::DropDown::from_strings(&shown.iter().map(String::as_str).collect::<Vec<_>>());
            list.set_valign(gtk::Align::Center);
            let chosen = current.as_ref().and_then(|b| b.collection.as_ref()).and_then(|c| names.iter().position(|n| n == c));
            list.set_selected(chosen.map_or(0, |i| i as u32 + 1));
            let (page, screen) = (self.clone(), screen.map(str::to_owned));
            list.connect_selected_notify(move |l| {
                let collection = (l.selected() as usize).checked_sub(1).and_then(|i| names.get(i).cloned());
                let accel = page.config.borrow().get(action, screen.as_deref()).map(|b| b.accel.clone()).unwrap_or_default();
                page.change(Binding { action, screen: screen.clone(), collection, accel });
            });
            row.add_suffix(&list);
        }
        let keys = gtk::Label::builder().label(shown(current.as_ref().map(|b| b.accel.as_str()).unwrap_or(""))).build();
        let button = gtk::Button::builder().child(&keys).valign(gtk::Align::Center).tooltip_text(tr("Cliquer, puis appuyer sur les touches")).build();
        let clear = gtk::Button::builder().icon_name("edit-clear-symbolic").valign(gtk::Align::Center).css_classes(["flat"]).tooltip_text(tr("Retirer ce raccourci")).sensitive(current.as_ref().is_some_and(|b| !b.accel.is_empty())).build();
        {
            let (page, screen) = (self.clone(), screen.map(str::to_owned));
            clear.connect_clicked(move |_| page.set_keys(action, screen.as_deref(), String::new()));
        }
        self.listen(&button, &keys, action, screen);
        row.add_suffix(&button);
        row.add_suffix(&clear);
        row
    }

    /// The button listens for keys once clicked: the next valid combination is the action's.
    fn listen(self: &Rc<Self>, button: &gtk::Button, keys: &gtk::Label, action: Action, screen: Option<&str>) {
        let waiting = Rc::new(std::cell::Cell::new(false));
        {
            let (page, keys, waiting) = (self.clone(), keys.clone(), waiting.clone());
            button.connect_clicked(move |b| {
                // Another row listening stops when this one takes the focus (see below).
                page.listening.borrow_mut().replace(b.clone());
                waiting.set(true);
                keys.set_label(&tr("Appuie sur les touches…"));
                b.add_css_class("suggested-action");
                b.grab_focus();
            });
        }
        let controller = gtk::EventControllerKey::new();
        {
            let (page, keys, button, screen, waiting) = (self.clone(), keys.clone(), button.clone(), screen.map(str::to_owned), waiting.clone());
            controller.connect_key_pressed(move |_, key, _, state| {
                if !waiting.get() {
                    return glib::Propagation::Proceed;
                }
                let mods = state & gtk::accelerator_get_default_mod_mask();
                let stop = |page: &Rc<Page>| {
                    waiting.set(false);
                    button.remove_css_class("suggested-action");
                    page.listening.borrow_mut().take();
                };
                match capture(key, mods) {
                    Capture::Wait => glib::Propagation::Stop,
                    Capture::Cancel => {
                        stop(&page);
                        keys.set_label(&shown(page.config.borrow().get(action, screen.as_deref()).map(|b| b.accel.as_str()).unwrap_or("")));
                        glib::Propagation::Stop
                    }
                    Capture::Clear => {
                        stop(&page);
                        page.set_keys(action, screen.as_deref(), String::new());
                        glib::Propagation::Stop
                    }
                    Capture::Keys(accel) => {
                        stop(&page);
                        page.set_keys(action, screen.as_deref(), accel);
                        glib::Propagation::Stop
                    }
                    Capture::Refused => {
                        (page.say)(tr("Il faut au moins une touche Super, Ctrl ou Alt (ou une touche F1 à F12) : une touche seule gênerait la frappe partout."));
                        glib::Propagation::Stop
                    }
                }
            });
        }
        button.add_controller(controller);
        // Clicked away while listening: the row stops listening.
        let focus = gtk::EventControllerFocus::new();
        {
            let (page, keys) = (self.clone(), keys.clone());
            let screen = screen.map(str::to_owned);
            focus.connect_leave(move |c| {
                let Some(b) = c.widget().and_downcast::<gtk::Button>() else { return };
                if waiting.replace(false) {
                    b.remove_css_class("suggested-action");
                    keys.set_label(&shown(page.config.borrow().get(action, screen.as_deref()).map(|b| b.accel.as_str()).unwrap_or("")));
                }
            });
        }
        button.add_controller(focus);
    }

    /// The presentable mode's own choice: where its wallpapers come from.
    fn presentable_row(self: &Rc<Self>) -> adw::ComboRow {
        let names: Vec<String> = crate::collections::for_rotation().into_iter().map(|c| c.name).collect();
        let mut shown = vec![tr("Toute la bibliothèque (tout public)")];
        shown.extend(names.iter().map(|n| crate::collections::display_name(n)));
        let model = gtk::StringList::new(&shown.iter().map(String::as_str).collect::<Vec<_>>());
        let row = adw::ComboRow::builder()
            .title(tr("Fonds du mode présentable"))
            .subtitle(if hotkeys::presentable_on() { tr("En cours : le raccourci ramène les fonds d'avant") } else { tr("Uniquement des fonds tout public") })
            .model(&model)
            .build();
        let chosen = self.config.borrow().presentable.as_ref().and_then(|p| names.iter().position(|n| n == p));
        row.set_selected(chosen.map_or(0, |i| i as u32 + 1));
        let page = self.clone();
        row.connect_selected_notify(move |r| {
            let presentable = (r.selected() as usize).checked_sub(1).and_then(|i| names.get(i).cloned());
            page.config.borrow_mut().presentable = presentable;
            page.save();
        });
        row
    }

    /// Where the shortcuts go on this desktop.
    fn desktop_group(&self) -> adw::PreferencesGroup {
        let gnome = wallora_desktop::gnome::shell_pid().is_some();
        let group = adw::PreferencesGroup::builder().title(tr("Bureau")).build();
        if gnome {
            group.set_description(Some(&tr("Sous GNOME, Wallora ajoute ces raccourcis à ceux de GNOME (Paramètres › Clavier › Raccourcis personnalisés) : ils marchent tout de suite. Tes propres raccourcis ne sont pas touchés.")));
            return group;
        }
        if crate::x11_hotkeys::available() {
            group.set_description(Some(&tr("Sous X11, Wallora prend les raccourcis directement, même quand sa fenêtre est fermée.")));
            return group;
        }
        use wallora_desktop::wayland::Desktop;
        let config = self.config.borrow();
        let bindings = || config.bindings.iter().filter(|b| !b.accel.is_empty());
        let lines = |line: fn(&Binding) -> Option<String>| bindings().filter_map(line).collect::<Vec<_>>().join("\n");
        match Desktop::current() {
            Some(Desktop::Niri) => {
                group.set_description(Some(&tr("niri ne laisse pas une appli prendre des touches : copie ces lignes dans le bloc binds { } de ~/.config/niri/config.kdl.")));
                Self::copy_lines(&group, lines(hotkeys::niri_line));
            }
            Some(Desktop::Sway) => {
                group.set_description(Some(&tr("Sway : copie ces lignes dans ~/.config/sway/config puis recharge la configuration.")));
                Self::copy_lines(&group, lines(hotkeys::sway_line));
            }
            Some(Desktop::Hyprland) => {
                group.set_description(Some(&tr("Hyprland : copie le bloc qui correspond à ton fichier de configuration.")));
                for (file, text) in [("hyprland.lua", lines(hotkeys::hyprland_lua)), ("hyprland.conf", lines(hotkeys::hyprland_line))] {
                    if !text.is_empty() {
                        group.add(&gtk::Label::builder().label(file).xalign(0.0).margin_top(8).build());
                        Self::copy_lines(&group, text);
                    }
                }
            }
            desktop => {
                let description = if desktop == Some(Desktop::Plasma) {
                    tr("KDE Plasma : dans Configuration du système › Clavier › Raccourcis, ajoute chaque commande et associe les touches indiquées.")
                } else {
                    tr("Ce bureau ne prend pas les raccourcis de Wallora tout seul : associe ces commandes aux touches dans ses réglages.")
                };
                group.set_description(Some(&description));
                for b in bindings() {
                    if let Some(cmd) = hotkeys::command(b) {
                        let title = format!("{} · {}", shown(&b.accel), b.action.label());
                        group.add(&gtk::Label::builder().label(title).xalign(0.0).margin_top(8).build());
                        Self::copy_lines(&group, cmd);
                    }
                }
            }
        }
        group
    }

    fn copy_lines(group: &adw::PreferencesGroup, lines: String) {
        if lines.is_empty() { return }
        let label = gtk::Label::builder().label(&lines).selectable(true).wrap(true).xalign(0.0).css_classes(["monospace", "caption"]).margin_top(6).build();
        let copy = gtk::Button::builder().label(tr("Copier")).halign(gtk::Align::Start).margin_top(6).build();
        copy.connect_clicked(move |b| b.clipboard().set_text(&lines));
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        column.append(&label);
        column.append(&copy);
        group.add(&column);
    }

    fn set_keys(self: &Rc<Self>, action: Action, screen: Option<&str>, accel: String) {
        let collection = self.config.borrow().get(action, screen).and_then(|b| b.collection.clone());
        self.change(Binding { action, screen: screen.map(str::to_owned), collection, accel });
    }

    /// A shortcut changed: kept, given to the desktop, and the page shows it.
    fn change(self: &Rc<Self>, binding: Binding) {
        let lost = self.config.borrow_mut().set(binding);
        if let Some(lost) = lost {
            let place = lost.screen.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
            (self.say)(trf("Ces touches étaient celles de « {0} »{1} : elles lui sont retirées.", &[&lost.action.label(), &place]));
        }
        self.save();
        self.build();
    }

    /// Writes the file, then gives the desktop the shortcuts (off the main thread).
    fn save(self: &Rc<Self>) {
        let config = self.config.borrow().clone();
        if let Err(e) = config.save() {
            (self.say)(e);
            return;
        }
        let say = self.say.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || hotkeys::desktop_sync(&config)).await {
                Ok(Ok(true)) => say(tr("Raccourcis enregistrés.")),
                Ok(Ok(false)) => say(tr("Raccourcis enregistrés : ajoute les lignes de la page à la configuration du bureau.")),
                Ok(Err(e)) => say(trf("Raccourcis enregistrés, mais le bureau ne les a pas pris : {0}", &[&e])),
                Err(_) => {}
            }
        });
    }
}

/// Keys as the page shows them (`<Super><Alt>r` → « Super+Alt+R »); none: « Aucun ».
fn shown(accel: &str) -> String {
    match gtk::accelerator_parse(accel) {
        Some((key, mods)) if !accel.is_empty() => gtk::accelerator_get_label(key, mods).to_string(),
        _ => tr("Aucun"),
    }
}

/// What a key press means while a row listens.
#[derive(Debug, PartialEq)]
enum Capture {
    /// A modifier alone: the rest is coming.
    Wait,
    Cancel,
    Clear,
    /// Keys that would get in the way of typing (no Super, Ctrl or Alt, not a function key).
    Refused,
    Keys(String),
}

pub fn allowed(key: gdk::Key, mods: gdk::ModifierType) -> bool {
    matches!(capture(key, mods), Capture::Keys(_))
}

fn capture(key: gdk::Key, mods: gdk::ModifierType) -> Capture {
    let key = key.to_lower();
    if !gtk::accelerator_valid(key, gdk::ModifierType::empty()) && !gtk::accelerator_valid(key, gdk::ModifierType::CONTROL_MASK) {
        return Capture::Wait;
    }
    let held = gdk::ModifierType::SUPER_MASK | gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::META_MASK;
    if mods.is_empty() && key == gdk::Key::Escape {
        return Capture::Cancel;
    }
    if mods.is_empty() && key == gdk::Key::BackSpace {
        return Capture::Clear;
    }
    let function = (gdk::Key::F1..=gdk::Key::F12).contains(&key);
    if !mods.intersects(held) && !function {
        return Capture::Refused;
    }
    if !gtk::accelerator_valid(key, mods) {
        return Capture::Wait;
    }
    Capture::Keys(gtk::accelerator_name(key, mods).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_taken_only_when_they_will_not_get_in_the_way() {
        if gtk::init().is_err() {
            return;
        }
        let none = gdk::ModifierType::empty();
        assert_eq!(capture(gdk::Key::Super_L, gdk::ModifierType::SUPER_MASK), Capture::Wait);
        assert_eq!(capture(gdk::Key::Escape, none), Capture::Cancel);
        assert_eq!(capture(gdk::Key::BackSpace, none), Capture::Clear);
        assert_eq!(capture(gdk::Key::r, none), Capture::Refused);
        assert_eq!(capture(gdk::Key::r, gdk::ModifierType::SHIFT_MASK), Capture::Refused);
        assert_eq!(capture(gdk::Key::R, gdk::ModifierType::SUPER_MASK | gdk::ModifierType::ALT_MASK), Capture::Keys("<Alt><Super>r".into()));
        assert_eq!(capture(gdk::Key::F9, none), Capture::Keys("F9".into()));
    }
}
