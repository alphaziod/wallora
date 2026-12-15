//! Journal page: what Wallora did and why (its own journal), or the log of the wallpaper's
//! player. Rebuilt on entry, newest line at the bottom.
use crate::{i18n::tr, journal, launch};
use adw::prelude::*;
use gtk::{gio, glib};

const LINES: usize = 500;

/// The last lines of the player's log, home written as `~` like the journal.
fn player_tail() -> Vec<String> {
    let text = std::fs::read_to_string(launch::log_path()).unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let lines: Vec<String> = text
        .lines()
        .map(|l| if home.len() > 1 { l.replace(&home, "~") } else { l.to_owned() })
        .collect();
    let skip = lines.len().saturating_sub(LINES);
    lines[skip..].to_vec()
}

fn fill(view: &gtk::TextView, player: bool, problems: bool) {
    let lines = if player { player_tail() } else { journal::tail(LINES) };
    let content = crate::settings::Content::load();
    let mut lines = lines;
    if content.safe {
        let excluded: Vec<_> = wallora_library::scan().into_iter().chain(wallora_library::scan_test())
            .filter(|w| !content.lists(w)).collect();
        lines.retain(|l| crate::settings::neutral(l) && !excluded.iter().any(|w| l.contains(&w.title) || l.contains(&w.id)));
    }
    let shown: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|l| !problems || if player { l.to_lowercase().contains("error") || l.to_lowercase().contains("warn") || l.contains("panick") } else { journal::is_problem(l) })
        .collect();
    let text = if shown.is_empty() { tr("Rien pour l’instant.") } else { shown.join("\n") };
    let buffer = view.buffer();
    buffer.set_text(&text);
    // Newest at the bottom: show it.
    let view = view.clone();
    glib::idle_add_local_once(move || {
        let mut end = view.buffer().end_iter();
        view.scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
    });
}

pub fn build(root: &gtk::Box, say: crate::hotkeys_page::Say) {
    while let Some(child) = root.first_child() {
        root.remove(&child);
    }
    root.append(&gtk::Label::builder().label(tr("Journal")).xalign(0.0).css_classes(["title-2"]).build());
    root.append(
        &gtk::Label::builder()
            .label(tr("Ce que Wallora a fait et pourquoi : fonds lancés et arrêtés, rotation, raccourcis, profils, extension GNOME, mises à jour, erreurs. Le lecteur du fond garde son propre journal."))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    let source = gtk::DropDown::from_strings(&[&tr("Wallora"), &tr("Fond en cours (lecteur)")]);
    let problems = gtk::CheckButton::with_label(&tr("Problèmes seulement"));
    let refresh = gtk::Button::with_label(&tr("Actualiser"));
    let copy = gtk::Button::with_label(&tr("Copier"));
    let open = gtk::Button::with_label(&tr("Ouvrir le dossier"));
    let bar = gtk::Box::builder().spacing(8).build();
    for w in [source.clone().upcast::<gtk::Widget>(), problems.clone().upcast(), refresh.clone().upcast(), copy.clone().upcast(), open.clone().upcast()] {
        bar.append(&w);
    }
    root.append(&bar);
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    root.append(&gtk::ScrolledWindow::builder().vexpand(true).hexpand(true).child(&view).css_classes(["card"]).build());

    let redraw = {
        let (view, source, problems) = (view.clone(), source.clone(), problems.clone());
        move || fill(&view, source.selected() == 1, problems.is_active())
    };
    redraw();
    {
        let redraw = redraw.clone();
        source.connect_selected_notify(move |_| redraw());
    }
    {
        let redraw = redraw.clone();
        problems.connect_toggled(move |_| redraw());
    }
    refresh.connect_clicked(move |_| redraw());
    {
        let (view, say) = (view.clone(), say.clone());
        copy.connect_clicked(move |b| {
            let buffer = view.buffer();
            b.clipboard().set_text(&buffer.text(&buffer.start_iter(), &buffer.end_iter(), false));
            say(tr("Journal copié."));
        });
    }
    open.connect_clicked(move |_| {
        let dir = if source.selected() == 1 { launch::log_path().parent().map(std::path::Path::to_path_buf) } else { Some(journal::dir()) };
        let Some(dir) = dir else { return };
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&dir).uri(), None::<&gio::AppLaunchContext>) {
            say(format!("{}: {e}", dir.display()));
        }
    });
}
