//! Updates. The title bar has one small button that is only for updating: nearly see-through
//! while Wallora is up to date, blue when a new version is out (a click installs it, then
//! restarts). GitHub is asked once an hour, with the tag of its last answer: when nothing
//! changed the answer is empty. The release notes, the hourly search and going back to the
//! previous version are in the settings (`settings_group`).

use crate::i18n::{tr, trf};
use crate::{settings, update};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// How often GitHub is asked.
const EVERY: Duration = Duration::from_secs(3600);
/// The first question, a little after the start (the window opens first).
const FIRST: Duration = Duration::from_secs(8);

/// What the button shows.
#[derive(Clone)]
enum Face {
    /// Up to date, or not asked yet; the text says why (for the tooltip).
    Idle(String),
    Checking,
    Available(update::Release),
    Downloading(u64),
    /// Installed: a click restarts Wallora.
    Installed(String),
}

/// Whether GitHub is asked every hour (on unless turned off).
fn hourly() -> bool {
    settings::load().get(update::CHECK_KEY).and_then(Value::as_bool) != Some(false)
}

struct Button {
    button: gtk::Button,
    content: adw::ButtonContent,
    face: RefCell<Face>,
}

impl Button {
    fn show(&self, face: Face) {
        let b = &self.button;
        let (ready, label, tip, sensitive) = match &face {
            Face::Idle(why) => (false, String::new(), why.clone(), true),
            Face::Checking => (false, String::new(), tr("Recherche d'une mise à jour…"), false),
            Face::Available(r) if update::appimage().is_some() => (true, trf("Mettre à jour {0}", &[&r.version]), trf("Wallora {0} est disponible ({1}). Les nouveautés : Réglages › Mises à jour.", &[&r.version, &glib::format_size(r.size)]), true),
            // Not started from the AppImage (built from the sources, a package): there is no file
            // Wallora could replace, the button says it opens the releases page.
            Face::Available(r) => (true, trf("Wallora {0} sur GitHub", &[&r.version]), trf("Wallora {0} est disponible. Cette copie de Wallora n'est pas l'AppImage : elle ne peut pas se mettre à jour toute seule. Clic : ouvrir la page de téléchargement.", &[&r.version]), true),
            Face::Downloading(pct) => (true, trf("Téléchargement {0} %", &[&pct.to_string()]), tr("Téléchargement de la nouvelle version…"), false),
            Face::Installed(v) => (true, tr("Redémarrer"), trf("{0} est installée : redémarrer Wallora pour l'utiliser.", &[v]), true),
        };
        self.content.set_label(&label);
        b.set_tooltip_text(Some(&tip));
        b.set_sensitive(sensitive);
        if ready {
            b.remove_css_class("wallora-update-idle");
            b.add_css_class("wallora-update-ready");
        } else {
            b.remove_css_class("wallora-update-ready");
            b.add_css_class("wallora-update-idle");
        }
        *self.face.borrow_mut() = face;
    }

    /// Asks GitHub (off the main thread). An update already found or being installed is kept.
    fn check(self: &Rc<Self>) {
        if !matches!(*self.face.borrow(), Face::Idle(_)) {
            return;
        }
        self.show(Face::Checking);
        let me = self.clone();
        glib::spawn_future_local(async move {
            let answer = gtk::gio::spawn_blocking(update::check).await.unwrap_or_else(|_| Err(tr("la recherche s'est arrêtée")));
            me.show(match answer {
                Ok(Some(r)) => Face::Available(r),
                Ok(None) => Face::Idle(trf("Wallora {0} est à jour. Clic : vérifier maintenant.", &[update::VERSION])),
                Err(e) => Face::Idle(trf("GitHub ne répond pas ({0}). Clic : réessayer.", &[&e])),
            });
        });
    }

    fn clicked(self: &Rc<Self>) {
        let face = self.face.borrow().clone();
        match face {
            Face::Idle(_) => self.check(),
            Face::Available(release) => match update::appimage() {
                Some(app) => self.install(release, app),
                // Not an AppImage: the new version is downloaded from the releases page.
                None => gtk::UriLauncher::new(update::RELEASES_PAGE).launch(self.button.root().and_downcast_ref::<gtk::Window>(), gtk::gio::Cancellable::NONE, |_| {}),
            },
            Face::Installed(_) => {
                if let Some(app) = update::appimage()
                    && update::restart(&app).is_ok()
                    && let Some(gapp) = gtk::gio::Application::default()
                {
                    gapp.quit();
                }
            }
            Face::Checking | Face::Downloading(_) => {}
        }
    }

    fn install(self: &Rc<Self>, release: update::Release, app: std::path::PathBuf) {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        self.show(Face::Downloading(0));
        let (me, d, size) = (self.clone(), done.clone(), release.size.max(1));
        let tick = glib::timeout_add_local(Duration::from_millis(500), move || {
            me.show(Face::Downloading(d.load(std::sync::atomic::Ordering::Relaxed) * 100 / size));
            glib::ControlFlow::Continue
        });
        let me = self.clone();
        glib::spawn_future_local(async move {
            let r = release.clone();
            let result = gtk::gio::spawn_blocking(move || {
                let file = update::download(&r, &app, &done)?;
                update::install(&app, &file).map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|_| Err(tr("le téléchargement s'est arrêté")));
            tick.remove();
            match result {
                Ok(()) => me.show(Face::Installed(release.version)),
                Err(e) => {
                    me.show(Face::Available(release));
                    me.button.set_tooltip_text(Some(&trf("Mise à jour impossible : {0}. Clic : réessayer.", &[&e])));
                }
            }
        });
    }
}

/// The title bar's update button.
pub fn button() -> gtk::Button {
    let content = adw::ButtonContent::builder().icon_name("folder-download-symbolic").label("").build();
    let button = gtk::Button::builder().child(&content).css_classes(["wallora-update-idle"]).build();
    let me = Rc::new(Button { button: button.clone(), content, face: RefCell::new(Face::Idle(String::new())) });
    me.show(Face::Idle(trf("Wallora {0}. Clic : chercher une mise à jour.", &[update::VERSION])));
    {
        let me = Rc::downgrade(&me);
        button.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.clicked();
            }
        });
    }
    // A little after the start, then every hour, while the search is on.
    let weak = Rc::downgrade(&me);
    glib::timeout_add_local_once(FIRST, move || {
        let Some(me) = weak.upgrade() else { return };
        if hourly() {
            me.check();
        }
        let weak = Rc::downgrade(&me);
        glib::timeout_add_local(EVERY, move || {
            let Some(me) = weak.upgrade() else { return glib::ControlFlow::Break };
            if hourly() {
                me.check();
            }
            glib::ControlFlow::Continue
        });
    });
    // The button keeps its state as long as it lives.
    let keep = RefCell::new(Some(me));
    button.connect_destroy(move |_| {
        keep.borrow_mut().take();
    });
    button
}

/// The settings' « Mises à jour » group: the version, its release notes (a page of the
/// settings), the hourly search, and going back to the version the last update replaced.
pub fn settings_group(dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(tr("Mises à jour")).build();
    let version = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&trf("Version installée : {0}", &[update::VERSION])))
        .subtitle(tr("Le petit bouton de la barre de titre devient bleu quand une nouvelle version sort."))
        .build();
    let notes = gtk::Button::builder().label(tr("Notes de version")).valign(gtk::Align::Center).css_classes(["flat"]).build();
    {
        let dialog = dialog.downgrade();
        notes.connect_clicked(move |b| {
            let Some(dialog) = dialog.upgrade() else { return };
            b.set_sensitive(false);
            let b = b.clone();
            glib::spawn_future_local(async move {
                let answer = gtk::gio::spawn_blocking(update::notes).await.unwrap_or_else(|_| Err(String::new()));
                b.set_sensitive(true);
                dialog.push_subpage(&notes_page(answer));
            });
        });
    }
    version.add_suffix(&notes);
    group.add(&version);

    let hourly_row = adw::SwitchRow::builder()
        .title(tr("Chercher toutes les heures"))
        .subtitle(tr("Une petite question à GitHub par heure (environ 1 Ko quand rien n'a changé) ; rien sur toi n'est envoyé"))
        .active(hourly())
        .build();
    hourly_row.connect_active_notify(|row| {
        let mut cfg = settings::load();
        cfg.insert(update::CHECK_KEY.into(), row.is_active().into());
        settings::save(&cfg);
    });
    group.add(&hourly_row);

    if let Some(app) = update::appimage()
        && update::previous_of(&app).is_file()
    {
        let back = adw::ActionRow::builder().title(tr("Version précédente")).subtitle(tr("Revenir à celle que la dernière mise à jour a remplacée")).build();
        let button = gtk::Button::builder().label(tr("Revenir")).valign(gtk::Align::Center).build();
        let row = back.clone();
        button.connect_clicked(move |_| match update::roll_back(&app) {
            Ok(()) => row.set_subtitle(&tr("Version précédente remise : redémarre Wallora pour l'utiliser. Un nouveau clic sur « Revenir » remet l'autre.")),
            Err(e) => row.set_subtitle(&glib::markup_escape_text(&trf("Retour impossible : {0}", &[&e.to_string()]))),
        });
        back.add_suffix(&button);
        group.add(&back);
    }
    group
}

/// The release notes, newest first, as a page of the settings.
fn notes_page(answer: Result<Vec<(String, String)>, String>) -> adw::NavigationPage {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).margin_top(18).margin_bottom(18).margin_start(18).margin_end(18).build();
    match answer {
        Ok(list) if !list.is_empty() => {
            for (version, text) in list {
                let title = if version == update::VERSION { trf("{0} (installée)", &[&version]) } else { version };
                column.append(&gtk::Label::builder().label(&title).xalign(0.0).css_classes(["title-4"]).build());
                let text = if text.is_empty() { tr("Pas de notes pour cette version.") } else { text };
                column.append(&gtk::Label::builder().label(markup(&text)).use_markup(true).wrap(true).selectable(true).xalign(0.0).build());
            }
        }
        Ok(_) => column.append(&gtk::Label::builder().label(tr("Pas de notes de version.")).xalign(0.0).build()),
        Err(e) => column.append(&gtk::Label::builder().label(trf("GitHub ne répond pas : {0}", &[&e])).wrap(true).xalign(0.0).build()),
    }
    let scroller = gtk::ScrolledWindow::builder().child(&column).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scroller));
    adw::NavigationPage::builder().title(tr("Notes de version")).child(&toolbar).build()
}

/// The release notes' Markdown as Pango markup: titles in bold, `**bold**`, `code` and code
/// blocks in a fixed font, lists with bullets. Everything else is plain text.
fn markup(md: &str) -> String {
    let mut out = Vec::new();
    let mut code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            out.push(format!("<tt>{}</tt>", glib::markup_escape_text(line)));
        } else if let Some(title) = trimmed.strip_prefix('#') {
            out.push(format!("<b>{}</b>", inline(title.trim_start_matches('#').trim())));
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            out.push(format!("  • {}", inline(item)));
        } else {
            out.push(inline(line));
        }
    }
    out.join("\n")
}

/// `**bold**` and `code` within a line; a mark left open is kept as it is.
fn inline(text: &str) -> String {
    let escaped = glib::markup_escape_text(text).to_string();
    let pairs = |text: &str, mark: &str, open: &str, close: &str| -> String {
        let parts: Vec<&str> = text.split(mark).collect();
        // An even number of parts: one mark has no partner; the last one stays as text.
        let paired = if parts.len() % 2 == 1 { parts.len() } else { parts.len() - 1 };
        let mut out = String::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                out.push_str(if i >= paired { mark } else if i % 2 == 1 { open } else { close });
            }
            out.push_str(part);
        }
        out
    };
    pairs(&pairs(&escaped, "**", "<b>", "</b>"), "`", "<tt>", "</tt>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_read_as_text() {
        let md = "## Changed\n- **Updates** are a `button` <here>\n```sh\nchmod +x a & b\n```\nhalf **open";
        assert_eq!(markup(md), "<b>Changed</b>\n  • <b>Updates</b> are a <tt>button</tt> &lt;here&gt;\n<tt>chmod +x a &amp; b</tt>\nhalf **open");
        // Every result is valid markup.
        for text in [md, "a ` b", "**", "``` only"] {
            assert!(gtk::pango::parse_markup(&markup(text), '\0').is_ok(), "{text}");
        }
    }
}
