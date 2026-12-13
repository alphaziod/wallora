//! Rotation page. Rebuilt on entry so newly connected screens and collections appear.
use crate::{collections, hotkeys::{self, Action}, i18n::tr, rotation::{self, Order}};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

pub fn build(root: &gtk::Box, say: crate::hotkeys_page::Say) {
    while let Some(child) = root.first_child() {
        root.remove(&child);
    }
    let screens = hotkeys::screen_order(&crate::screens::now());
    let all = Rc::new(collections::for_rotation());
    let title = gtk::Label::builder().label(tr("Liste de lecture")).xalign(0.0).css_classes(["title-2"]).build();
    root.append(&title);
    if screens.is_empty() {
        root.append(&gtk::Label::new(Some(&tr("Aucun écran trouvé."))));
        return;
    }
    let targets = gtk::DropDown::from_strings(&screens.iter().map(String::as_str).collect::<Vec<_>>());
    let bar = gtk::Box::builder().spacing(8).build();
    bar.append(&gtk::Label::new(Some(&tr("Écran"))));
    bar.append(&targets);
    for action in [Action::Previous, Action::Next, Action::Pause] {
        let button = gtk::Button::with_label(&action.label());
        let (targets, say) = (targets.clone(), say.clone());
        button.connect_clicked(move |b| {
            let Some(screen) = selected(&targets) else { return };
            let (say, b) = (say.clone(), b.clone());
            b.set_sensitive(false);
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || hotkeys::run(action, Some(&screen), None)).await;
                if let Ok(Ok(text) | Err(text)) = result { say(text); }
                b.set_sensitive(true);
            });
        });
        bar.append(&button);
    }
    root.append(&bar);
    let columns = gtk::Box::builder().spacing(16).vexpand(true).build();
    root.append(&columns);
    let tracks = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    columns.append(&gtk::ScrolledWindow::builder().hexpand(true).child(&tracks).build());
    let controls = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).width_request(305).css_classes(["wallora-panel"]).build();
    columns.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).min_content_width(310).child(&controls).build());
    let mut names = vec![tr("Fond unique")];
    // Counted as listed: the wallpapers the settings hide (sensible, mature) left out.
    let (content, on_disk) = (crate::settings::Content::load(), wallora_library::scan());
    names.extend(all.iter().map(|c| format!("{} ({})", collections::display_name(&c.name), collections::members(c, on_disk.clone()).iter().filter(|w| content.shows(w.rating)).count())));
    let choices = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let order = gtk::DropDown::from_strings(&[&tr("Aléatoire"), &tr("Liste · de haut en bas"), &tr("Liste · de bas en haut")]);
    let minutes = gtk::SpinButton::with_range(1.0, 1440.0, 1.0);
    for (text, control) in [
        (tr("Collection"), choices.clone().upcast::<gtk::Widget>()),
        (tr("Ordre de lecture"), order.clone().upcast()),
        (tr("Intervalle en minutes (1 à 1 440)"), minutes.clone().upcast()),
    ] {
        controls.append(&gtk::Label::builder().label(text).xalign(0.0).css_classes(["heading"]).build());
        controls.append(&control);
    }
    let hint = if all.iter().all(|c| c.ids.is_empty()) {
        tr("Mets une étoile sur des fonds, ou crée une collection dans la bibliothèque, pour commencer.")
    } else {
        tr("L’ordre et la durée sont communs aux écrans de cette collection. Activer la rotation active aussi le démarrage avec la session.")
    };
    controls.append(&gtk::Label::builder().label(hint).max_width_chars(32).wrap(true).xalign(0.0).css_classes(["dim-label"]).build());
    let apply = gtk::Button::builder().label(tr("Appliquer")).css_classes(["suggested-action", "pill"]).build();
    controls.append(&apply);
    let library = wallora_library::scan();
    rules_panel(&controls, &targets, &library, say.clone());
    let show = {
        let (all, order, minutes) = (all.clone(), order.clone(), minutes.clone());
        move |choice: &gtk::DropDown| {
            tracks.remove_all();
            let item = (choice.selected() as usize).checked_sub(1).and_then(|i| all.get(i));
            order.set_sensitive(item.is_some());
            minutes.set_sensitive(item.is_some());
            let Some(selected) = item else { return };
            let list = collections::for_rotation();
            let Some(c) = list.iter().find(|c| c.name == selected.name) else { return };
            minutes.set_value(c.rotation.minutes.into());
            order.set_selected(match c.rotation.order { Order::Random => 0, Order::Forward => 1, Order::Reverse => 2 });
            let content = crate::settings::Content::load();
            for (index, w) in collections::members(c, library.clone()).iter().filter(|w| content.shows(w.rating)).enumerate() {
                let row = adw::ActionRow::builder().title(&w.title).use_markup(false).subtitle(tr(w.kind.label())).build();
                row.add_prefix(&gtk::Label::new(Some(&(index + 1).to_string())));
                tracks.append(&row);
            }
            if tracks.first_child().is_none() {
                tracks.append(&adw::ActionRow::builder().title(tr("Liste vide")).build());
            }
        }
    };
    choices.connect_selected_notify(show);
    let select_screen = {
        let choices = choices.clone();
        move |target: &gtk::DropDown| {
            let Some(screen) = selected(target) else { return };
            let list = collections::for_rotation();
            let index = list.iter().position(|c| c.rotation.screens.contains(&screen)).map_or(0, |i| i as u32 + 1);
            if choices.selected() == index { choices.notify("selected"); } else { choices.set_selected(index); }
        }
    };
    select_screen(&targets);
    targets.connect_selected_notify(select_screen);
    apply.connect_clicked(move |button| {
        let Some(screen) = selected(&targets) else { return };
        let name = (choices.selected() as usize).checked_sub(1).and_then(|i| all.get(i)).map(|c| c.name.clone());
        let order = match order.selected() { 1 => Order::Forward, 2 => Order::Reverse, _ => Order::Random };
        let minutes = minutes.value_as_int() as u32;
        let (button, say) = (button.clone(), say.clone());
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || rotation::configure(&screen, name.as_deref(), minutes, order)).await;
            if let Ok(Ok(text) | Err(text)) = result { say(text); }
            button.set_sensitive(true);
        });
    });
}

fn selected(dropdown: &gtk::DropDown) -> Option<String> {
    Some(dropdown.selected_item()?.downcast::<gtk::StringObject>().ok()?.string().to_string())
}

/// A rule temporarily takes precedence over the collection on this output.
fn rules_panel(controls: &gtk::Box, targets: &gtk::DropDown, library: &[wallora_library::Wallpaper], say: crate::hotkeys_page::Say) {
    use crate::switching::{self, Rule, Trigger};
    let form = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let expander = gtk::Expander::builder().label(tr("Heure ou application")).child(&form).build();
    controls.append(&expander);
    let mode = gtk::DropDown::from_strings(&[&tr("Sans règle"), &tr("Plage horaire"), &tr("Application au premier plan")]);
    form.append(&mode);
    let hours = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let start = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
    let end = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
    hours.append(&gtk::Label::new(Some(&tr("De"))));
    hours.append(&start);
    hours.append(&gtk::Label::new(Some(&tr("à"))));
    hours.append(&end);
    form.append(&hours);
    let app = gtk::Entry::builder().placeholder_text(tr("Nom de l’application ou exécutable")).build();
    form.append(&app);
    let content = crate::settings::Content::load();
    let items: Vec<_> = library.iter().filter(|w| w.kind.supported() && content.shows(w.rating)).map(|w| (w.title.clone(), w.dir.clone())).collect();
    let names = items.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
    let first = gtk::DropDown::from_strings(&names);
    let other = gtk::DropDown::from_strings(&names);
    let pair = gtk::Box::new(gtk::Orientation::Vertical, 5);
    for (text, list) in [(tr("Fond quand la règle s’applique"), &first), (tr("Sinon"), &other)] {
        list.set_enable_search(true);
        pair.append(&gtk::Label::builder().label(text).xalign(0.0).build());
        pair.append(list);
    }
    form.append(&pair);
    pair.append(&gtk::Label::builder().label(tr("Cette règle suspend la rotation de cet écran et active le démarrage avec la session.")).wrap(true).max_width_chars(32).xalign(0.0).build());
    let save = gtk::Button::with_label(&tr("Enregistrer la règle"));
    form.append(&save);
    let field = app.clone();
    mode.connect_selected_notify(move |m| {
        hours.set_visible(m.selected() == 1);
        field.set_visible(m.selected() == 2);
        pair.set_visible(m.selected() != 0);
    });
    let items = Rc::new(items);
    let refresh = {
        let (mode, first, other, start, end, app, items) = (mode.clone(), first.clone(), other.clone(), start.clone(), end.clone(), app.clone(), items.clone());
        move |target: &gtk::DropDown| {
            let rule = selected(target).and_then(|s| switching::load().ok()?.remove(&s));
            let (index, from, until, name) = match rule.as_ref().map(|r| &r.when) {
                Some(Trigger::Hours { start, end }) => (1, *start, *end, ""),
                Some(Trigger::App(name)) => (2, 7, 20, name.as_str()),
                None => (0, 7, 20, ""),
            };
            mode.set_selected(index);
            mode.notify("selected");
            app.set_text(name);
            start.set_value(from.into());
            end.set_value(until.into());
            for (list, path) in [(&first, rule.as_ref().map(|r| &r.first)), (&other, rule.as_ref().map(|r| &r.second))] {
                list.set_selected(items.iter().position(|(_, p)| Some(p) == path).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            }
        }
    };
    refresh(targets);
    targets.connect_selected_notify(refresh);
    let targets = targets.clone();
    save.connect_clicked(move |b| {
        let Some(screen) = selected(&targets) else { return };
        let rule = if mode.selected() == 0 { None } else {
            let (Some((_, a)), Some((_, z))) = (items.get(first.selected() as usize), items.get(other.selected() as usize)) else {
                say(tr("Choisis deux fonds disponibles et différents."));
                return;
            };
            let when = if mode.selected() == 1 {
                Trigger::Hours { start: start.value_as_int() as u8, end: end.value_as_int() as u8 }
            } else { Trigger::App(app.text().trim().to_owned()) };
            Some(Rule { first: a.clone(), second: z.clone(), when })
        };
        let (b, say) = (b.clone(), say.clone());
        b.set_sensitive(false);
        glib::spawn_future_local(async move {
            if let Ok(Ok(text) | Err(text)) = gio::spawn_blocking(move || switching::configure(screen, rule)).await {
                say(text);
            }
            b.set_sensitive(true);
        });
    });
}
