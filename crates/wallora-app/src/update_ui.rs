//! The update button of the title bar: version, search, notes, install, restart, going back.
//! New versions come from Wallora's releases on GitHub (see `update`).

use crate::i18n::{tr, trf};
use crate::{settings, update};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

pub fn button() -> gtk::MenuButton {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Mises à jour"))
        .description(tr("Les nouvelles versions viennent des releases de Wallora sur GitHub. La version remplacée est gardée : un clic y revient."))
        .build();
    let status = adw::ActionRow::builder().title(glib::markup_escape_text(&trf("Version installée : {0}", &[update::VERSION]))).build();
    let look = gtk::Button::builder().label(tr("Rechercher")).valign(gtk::Align::Center).build();
    status.add_suffix(&look);
    group.add(&status);
    let notes_row = adw::ExpanderRow::builder().visible(false).build();
    let notes = gtk::Label::builder().wrap(true).selectable(true).xalign(0.0).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
    notes_row.add_row(&notes);
    group.add(&notes_row);
    let install = gtk::Button::builder().label(tr("Installer")).valign(gtk::Align::Center).css_classes(["suggested-action"]).visible(false).build();
    let restart = gtk::Button::builder().label(tr("Redémarrer Wallora")).valign(gtk::Align::Center).css_classes(["suggested-action"]).visible(false).build();
    notes_row.add_suffix(&install);
    status.add_suffix(&restart);
    let back = adw::ActionRow::builder().title(tr("Version précédente")).subtitle(tr("Revenir à celle que la dernière mise à jour a remplacée")).build();
    let back_button = gtk::Button::builder().label(tr("Revenir")).valign(gtk::Align::Center).build();
    back.add_suffix(&back_button);
    let appimage = update::appimage();
    back.set_visible(appimage.as_ref().is_some_and(|a| update::previous_of(a).is_file()));
    group.add(&back);
    let at_start = adw::SwitchRow::builder()
        .title(tr("Chercher au démarrage"))
        .subtitle(tr("Une question à GitHub au lancement de Wallora ; rien sur toi n'est envoyé"))
        .active(settings::load().get(update::CHECK_KEY).and_then(Value::as_bool) != Some(false))
        .build();
    at_start.connect_active_notify(|row| {
        let mut cfg = settings::load();
        cfg.insert(update::CHECK_KEY.into(), row.is_active().into());
        settings::save(&cfg);
    });
    group.add(&at_start);
    if appimage.is_none() {
        status.set_subtitle(&glib::markup_escape_text(&tr("Les mises à jour s'installent seules avec l'AppImage. Ici, la nouvelle version se télécharge sur la page des versions.")));
        let link = gtk::LinkButton::with_label(update::RELEASES_PAGE, &tr("Page des versions"));
        link.set_valign(gtk::Align::Center);
        status.add_suffix(&link);
    }
    // An arrow (not a cog, which is Settings); a word next to it when a new version is out.
    let face = adw::ButtonContent::builder().icon_name("folder-download-symbolic").label("").build();
    let menu = gtk::MenuButton::builder()
        .child(&face)
        .tooltip_text(tr("Mises à jour de Wallora"))
        .popover(&gtk::Popover::builder().child(&group).width_request(460).build())
        .build();

    let found: Rc<RefCell<Option<update::Release>>> = Rc::default();
    {
        let (status, notes_row, notes, install, found) = (status.clone(), notes_row.clone(), notes.clone(), install.clone(), found.clone());
        let can_install = appimage.is_some();
        let (menu_found, face_found) = (menu.clone(), face.clone());
        look.connect_clicked(move |b| {
            b.set_sensitive(false);
            status.set_subtitle(&tr("Recherche…"));
            let (b, status, notes_row, notes, install, found, menu) = (b.clone(), status.clone(), notes_row.clone(), notes.clone(), install.clone(), found.clone(), menu_found.clone());
            let face = face_found.clone();
            glib::spawn_future_local(async move {
                let answer = gtk::gio::spawn_blocking(update::check).await.unwrap_or_else(|_| Err(tr("la recherche s'est arrêtée")));
                b.set_sensitive(true);
                match answer {
                    Err(e) => status.set_subtitle(&glib::markup_escape_text(&trf("GitHub ne répond pas : {0}", &[&e]))),
                    Ok(None) => {
                        status.set_subtitle(&tr("C'est la dernière version."));
                        menu.remove_css_class("suggested-action");
                        face.set_label("");
                        menu.set_tooltip_text(Some(&tr("Mises à jour de Wallora")));
                    }
                    Ok(Some(r)) => {
                        status.set_subtitle(&glib::markup_escape_text(&trf("Nouvelle version : {0} ({1})", &[&r.version, &glib::format_size(r.size)])));
                        notes_row.set_title(&glib::markup_escape_text(&trf("Nouveautés de la version {0}", &[&r.version])));
                        notes.set_label(&r.notes);
                        notes_row.set_visible(true);
                        notes_row.set_expanded(true);
                        install.set_label(&trf("Installer {0}", &[&r.version]));
                        install.set_visible(can_install);
                        // Seen from the title bar: the button lights up and says what is out.
                        menu.add_css_class("suggested-action");
                        face.set_label(&tr("Mise à jour"));
                        menu.set_tooltip_text(Some(&trf("Wallora {0} est disponible", &[&r.version])));
                        *found.borrow_mut() = Some(r);
                    }
                }
            });
        });
    }
    if let Some(app) = appimage.clone() {
        {
        let (status, restart, back, found, look, app) = (status.clone(), restart.clone(), back.clone(), found.clone(), look.clone(), app.clone());
        install.connect_clicked(move |b| {
            let Some(release) = found.borrow().clone() else { return };
            b.set_sensitive(false);
            look.set_sensitive(false);
            let done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            // The share downloaded, read twice a second.
            let (s, d, size) = (status.clone(), done.clone(), release.size.max(1));
            let tick = glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
                let pct = d.load(std::sync::atomic::Ordering::Relaxed) * 100 / size;
                s.set_subtitle(&trf("Téléchargement… {0} %", &[&pct.to_string()]));
                glib::ControlFlow::Continue
            });
            let (b, status, restart, back, app, look) = (b.clone(), status.clone(), restart.clone(), back.clone(), app.clone(), look.clone());
            glib::spawn_future_local(async move {
                let a = app.clone();
                let result = gtk::gio::spawn_blocking(move || {
                    let file = update::download(&release, &a, &done)?;
                    update::install(&a, &file).map_err(|e| e.to_string()).map(|()| release.version)
                })
                .await
                .unwrap_or_else(|_| Err(tr("le téléchargement s'est arrêté")));
                tick.remove();
                look.set_sensitive(true);
                match result {
                    Ok(version) => {
                        status.set_subtitle(&glib::markup_escape_text(&trf("{0} est installée : redémarre Wallora pour l'utiliser. Le fond en cours la prend à son prochain lancement.", &[&version])));
                        b.set_visible(false);
                        restart.set_visible(true);
                        back.set_visible(true);
                    }
                    Err(e) => {
                        b.set_sensitive(true);
                        status.set_subtitle(&glib::markup_escape_text(&trf("Mise à jour impossible : {0}", &[&e])));
                    }
                }
            });
        });
        }
        let a = app.clone();
        restart.connect_clicked(move |_| {
            if update::restart(&a).is_ok()
                && let Some(app) = gtk::gio::Application::default()
            {
                app.quit();
            }
        });
        let (status, restart) = (status.clone(), restart.clone());
        back_button.connect_clicked(move |_| match update::roll_back(&app) {
            Ok(()) => {
                status.set_subtitle(&tr("Version précédente remise : redémarre Wallora pour l'utiliser. Un nouveau clic sur « Revenir » remet l'autre."));
                restart.set_visible(true);
            }
            Err(e) => status.set_subtitle(&glib::markup_escape_text(&trf("Retour impossible : {0}", &[&e.to_string()]))),
        });
    }
    // Looked for once at start (unless turned off), and each time the menu opens with nothing found yet.
    if at_start.is_active() {
        look.emit_clicked();
    }
    {
        let (look, found) = (look.clone(), found.clone());
        menu.connect_active_notify(move |m| {
            if m.is_active() && found.borrow().is_none() && look.is_sensitive() {
                look.emit_clicked();
            }
        });
    }
    menu
}
