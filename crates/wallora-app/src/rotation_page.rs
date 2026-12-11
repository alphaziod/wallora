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
    let all = Rc::new(collections::load());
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
    columns.append(&controls);
    let mut names = vec![tr("Fond unique")];
    names.extend(all.iter().map(collections::label));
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
    let hint = if all.is_empty() {
        tr("Crée une collection dans la bibliothèque pour commencer.")
    } else {
        tr("L’ordre et la durée sont communs aux écrans de cette collection. Activer la rotation active aussi le démarrage avec la session.")
    };
    controls.append(&gtk::Label::builder().label(hint).max_width_chars(32).wrap(true).xalign(0.0).css_classes(["dim-label"]).build());
    let apply = gtk::Button::builder().label(tr("Appliquer")).css_classes(["suggested-action", "pill"]).build();
    controls.append(&apply);
    let library = wallora_library::scan();
    let show = {
        let (all, order, minutes) = (all.clone(), order.clone(), minutes.clone());
        move |choice: &gtk::DropDown| {
            tracks.remove_all();
            let item = (choice.selected() as usize).checked_sub(1).and_then(|i| all.get(i));
            order.set_sensitive(item.is_some());
            minutes.set_sensitive(item.is_some());
            let Some(selected) = item else { return };
            let list = collections::load();
            let Some(c) = list.iter().find(|c| c.name == selected.name) else { return };
            minutes.set_value(c.rotation.minutes.into());
            order.set_selected(match c.rotation.order { Order::Random => 0, Order::Forward => 1, Order::Reverse => 2 });
            let mature = crate::settings::Content::load().show_mature;
            for (index, w) in collections::members(c, library.clone()).iter().filter(|w| mature || !w.is_mature()).enumerate() {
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
            let list = collections::load();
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
