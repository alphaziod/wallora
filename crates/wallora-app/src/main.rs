//! Wallora — the application: the wallpaper library, a wallpaper's details, applying it.
//!
//! Step 1 (2026-12-04): library grid with previews and search, details panel, apply / stop.
//! Step 2: the wallpaper's own settings, applied live (see `props`).
//! Applying goes through the `wallora-gnome` launcher for now (GNOME extension or X11 fallback).
//! Mature content: wallpapers rated questionable or mature are left out of the grid unless Settings
//! says otherwise, and can be listed with a blurred preview.

/// Says a problem on stderr and writes it to Wallora's journal.
macro_rules! problem {
    ($($t:tt)*) => {{
        let message = format!($($t)*);
        eprintln!("{message}");
        $crate::journal::error(&message);
    }};
}

mod journal;
mod journal_page;
mod account;
mod thumbs;
mod update;
mod update_install;
mod update_ui;
mod atomic;
mod autostart;
mod bugs;
mod browse;
mod collections;
mod downloads;
mod filters;
mod folders;
mod framing;
mod hotkeys;
mod x11_hotkeys;
mod hotkeys_page;
mod i18n;
mod launch;
mod props;
mod profiles;
mod rotation;
mod switching;
mod rotation_page;
mod report;
mod screens;
mod accent;
mod extension;
mod favorites;
mod onboarding;
mod pipette;
mod screens_page;
mod settings;
mod steam;
mod steamcmd_guide;
mod workshop;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use crate::i18n::{tr, trf};
use wallora_library::{Shape, Source, Wallpaper};

const APP_ID: &str = "io.github.wallora.Wallora";
const CARD_W: i32 = 228;
const CARD_H: i32 = 128;
/// Longest side, in pixels, of the picture a blurred preview is made from (see `blurred`).
const BLUR_SIZE: u32 = 40;


/// Same palette as Saya Studio (studio/src/style.css): dark only, blue accent taken from the icon,
/// warm orange for the name and the active item.
const CSS: &str = "
:root {
  --window-bg-color: #0c0d10; --window-fg-color: #ebecef;
  --view-bg-color: #0c0d10; --view-fg-color: #ebecef;
  --headerbar-bg-color: #0c0d10; --headerbar-fg-color: #ebecef; --headerbar-border-color: #1f2126;
  --headerbar-shade-color: #1f2126;
  --sidebar-bg-color: #131418; --sidebar-fg-color: #ebecef; --sidebar-border-color: #1f2126;
  --secondary-sidebar-bg-color: #131418; --secondary-sidebar-fg-color: #ebecef;
  --card-bg-color: #131418; --card-fg-color: #ebecef;
  --popover-bg-color: #1b1d22; --popover-fg-color: #ebecef;
  --dialog-bg-color: #131418; --dialog-fg-color: #ebecef;
  --thumbnail-bg-color: #1b1d22;
  --accent-bg-color: #5ab0f2; --accent-fg-color: #06122a; --accent-color: #7cbcf0;
  --success-color: #7fcaa6; --warning-color: #f2a271; --error-color: #ee8a93;
  --destructive-bg-color: #5a2433; --destructive-fg-color: #ee8a93; --destructive-color: #ee8a93;
  --border-color: #2e3138;
}
.dim-label { color: #999ba3; opacity: 1; }
.wallora-brand { color: #f2a271; font-weight: 650; font-size: 15px; }
.wallora-logo { border-radius: 8px; }
.wallora-card { padding: 6px; border-radius: 8px; }
.wallora-card:hover { background: #23252b; }
flowboxchild:selected .wallora-card { background: #1b1d22; box-shadow: inset 0 0 0 1px var(--accent-bg-color); }
flowboxchild:selected, flowboxchild:hover { background: none; }
.wallora-thumb { border-radius: 6px; background: #08090b; }
.wallora-download { margin: 6px; padding: 6px 8px; border-radius: 6px; background: alpha(#000000, 0.72); color: #ffffff; }
.wallora-card-title { font-weight: 600; }
.wallora-bar { padding: 8px 14px; background: #0c0d10; border-top: 1px solid #1f2126; }
.wallora-inspector-thumb { border-radius: 6px; background: #08090b; }
.wallora-panel { padding: 22px; border-radius: 12px; background: #131418; border: 1px solid #1f2126; }
.wallora-monitor { border: 2px solid currentColor; border-radius: 3px; font-size: 9px; font-weight: 700; padding: 0; min-width: 0; min-height: 0; }
.wallora-screens { padding-bottom: 8px; border-bottom: 1px solid #1f2126; }
.wallora-screens togglebutton { padding: 2px 10px; min-height: 28px; }
/* A flat menu next to text lines: its label starts where theirs do. */
menubutton.wallora-inline > button { padding-left: 0; }
.wallora-tabs { font-weight: 600; }
.wallora-filters { background: #0f1013; border-right: 1px solid #1f2126; }
.wallora-filter-title { font-weight: 650; }
.wallora-filter-group { padding: 4px 0; border-bottom: 1px solid #1a1c20; }
.wallora-filters checkbutton { padding: 2px 0; min-height: 22px; }
.wallora-filters checkbutton label { font-size: 0.93em; }
.wallora-filters button.caption { padding: 2px 8px; min-height: 22px; }
/* The update button: nearly see-through while up to date, blue when a version is out. */
button.wallora-update-idle { opacity: 0.3; }
button.wallora-update-idle:hover { opacity: 0.85; }
button.wallora-update-ready { background-color: #3584e4; color: #ffffff; font-weight: bold; }
button.wallora-update-ready:hover { background-color: #4a94ec; }
";

/// The desktop and Wallora take the theme colour of the wallpaper just applied (off the main
/// thread: it contacts GNOME), and the bottom bar says so.
fn follow_accent(bar: &Bar, w: &Wallpaper) {
    let (dir, id, bar) = (w.dir.clone(), w.id.clone(), bar.clone());
    glib::spawn_future_local(async move {
        let said = gio::spawn_blocking(move || accent::follow(&dir, &id)).await;
        accent::paint_app();
        if let Ok(Some(said)) = said {
            let now = bar.label.label();
            bar.label.set_label(&format!("{now} · {said}"));
        }
    });
}

/// The label of the apply button, for the screen the library applies to.
fn apply_label(target: Option<&str>) -> String {
    match target {
        Some(connector) => trf("Appliquer sur {0}", &[connector]),
        None => tr("Appliquer"),
    }
}

fn main() -> glib::ExitCode {
    wallora_desktop::gnome::settings_worker();
    // Every folder Wallora keeps (settings, library, cache) is under the home folder: without
    // an absolute one they would land in whatever folder the app was started from.
    if !std::env::var_os("HOME").is_some_and(|h| std::path::Path::new(&h).is_absolute()) {
        eprintln!("{}", tr("Wallora ne peut pas démarrer : la variable HOME ne donne pas un dossier personnel (chemin absolu)."));
        return glib::ExitCode::FAILURE;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--supervise")) {
        return match launch::detached::supervise(std::env::args_os().skip(2)) {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                problem!("supervisor: {e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    // A GTK_THEME from the desktop (e.g. a gruvbox theme) replaces libadwaita's stylesheet and its
    // colour variables, which Wallora's own palette is built on: the app then looks grey and washed out.
    if std::env::var_os("GTK_THEME").is_some() {
        // SAFETY: first thing in main, before GTK or any other thread starts.
        unsafe { std::env::remove_var("GTK_THEME") };
    }
    // Every folder of the app is under HOME: without an absolute one, the settings would be
    // written next to wherever the app was started from and lost at the next start.
    if !std::env::var_os("HOME").map(std::path::PathBuf::from).is_some_and(|h| h.is_absolute()) {
        eprintln!("Wallora: HOME is not set to an absolute folder; it is needed for the settings and the library.");
        return glib::ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    journal::set_source(match args.first().map(String::as_str) {
        Some("--x11-hotkeys") => "x11-keys",
        Some("--rotation") => "rotation",
        Some("--action") => "shortcut",
        Some("--apply" | "--stop") => "command",
        _ => "app",
    });
    journal::catch_panics();
    if args.first().is_some_and(|s| s == "--x11-hotkeys") {
        journal::info("X11 shortcuts: listening");
        return match x11_hotkeys::listen() {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(error) => {
                problem!("X11 shortcuts stopped: {error}");
                glib::ExitCode::FAILURE
            }
        };
    }
    if args.first().is_some_and(|s| s == "--rotation") {
        journal::info("timer started (rotation, time and app rules)");
        return match rotation::worker() {
            Ok(()) => {
                journal::info("timer stopped: no screen rotates and no rule is left");
                glib::ExitCode::SUCCESS
            }
            Err(error) => {
                problem!("timer stopped: {error}");
                glib::ExitCode::FAILURE
            }
        };
    }
    if let Some(code) = launch::command_line(&args).or_else(|| hotkeys::command_line(&args)) {
        return glib::ExitCode::from(code as u8);
    }
    // WALLORA_NON_UNIQUE=1 (development): a second, separate instance next to the one already
    // open, instead of a window in it. For trying a build without touching the user's session.
    let flags = if std::env::var_os("WALLORA_NON_UNIQUE").is_some() { gio::ApplicationFlags::NON_UNIQUE } else { gio::ApplicationFlags::empty() };
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    app.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        let display = gdk::Display::default().expect("display");
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        accent::install_app(&display);
    });
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name("io.github.wallora.Wallora");
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        // An entry written by an older version starts the wallpaper with the wrong folders. A
        // second instance (development, its own folders) leaves the desktop's entry alone.
        if std::env::var_os("WALLORA_NON_UNIQUE").is_none() {
            autostart::refresh();
            update_install::ensure_icon();
            if x11_hotkeys::available() && wallora_desktop::gnome::shell_pid().is_none() {
                let config = hotkeys::Config::load();
                if config.bindings.iter().any(|b| !b.accel.is_empty()) && let Err(e) = x11_hotkeys::sync(&config) {
                    problem!("{e}");
                }
            }
        }
    });
    app.connect_startup(|_| {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "?".into());
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "?".into());
        journal::info(format!("Wallora {} opened on {desktop} ({session})", update::VERSION));
    });
    app.connect_shutdown(|_| journal::info("window closed"));
    app.connect_activate(build);
    app.run()
}

/// A one-line failure for the bottom bar: what failed, the first line of why, and where the log is.
fn failed(what: &str, why: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let log = launch::log_path().display().to_string().replacen(&home, "~", 1);
    trf("{0} : {1} (journal : {2})", &[what, why.lines().next().unwrap_or(""), &log])
}

struct Ui {
    /// The wallpapers listed (without the mature ones when they are hidden).
    library: Vec<Wallpaper>,
    /// Every wallpaper the settings hide (library and test base), by id: the menu's counts
    /// leave them out.
    hidden_ids: HashSet<String>,
    undo_exclusion: Option<String>,
    /// The wallpapers of the test base the settings let be listed.
    test_shown: usize,
    /// Mature wallpapers are listed with a blurred preview.
    blur: bool,
    /// Workshop ids the Steam account is subscribed to (Steam's list on disk, then `changes`).
    subscribed: HashSet<String>,
    /// Subscriptions changed from this window (id → subscribed now): Steam's list on disk follows
    /// a moment later, and a reload in between must not undo what the user just did.
    changes: HashMap<String, bool>,
    selected: Option<usize>,
    search: String,
    orientation: OrientationFilter,
    /// What the grid lists: the library, the test base, or one of the user's collections.
    view: View,
    /// The entries of the library menu, in its order.
    menu: Vec<View>,
}

/// An entry of the library menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum View {
    Library,
    /// The wallpapers starred by the user (favorites.json), listed as « Favoris ».
    Favorites,
    /// The test base (temporary: shown when `testlibrary` names one in config.json).
    Test,
    /// The wallpapers ticked « Il y a un souci » (bugs.json), listed as « À signaler ».
    Bugs,
    /// One of the user's collections, by name.
    Collection(String),
    /// "Nouvelle collection…": an action rather than a place.
    New,
}

/// The library menu: the library, the test base when there is one, the user's collections, then
/// the entry that creates one.
/// The counts leave out the wallpapers the settings hide (`hidden`, by id): a collection of 20
/// holding 5 mature ones reads 15 when mature ones are hidden. `test_count`: none when there is
/// no test base.
fn menu_entries(test_count: Option<usize>, fav_count: usize, bug_count: usize, shelves: &[collections::Collection], hidden: &HashSet<String>) -> Vec<(View, String)> {
    let mut entries = vec![(View::Library, tr("Ma bibliothèque")), (View::Favorites, trf("Favoris ({0})", &[&fav_count.to_string()]))];
    if let Some(n) = test_count {
        entries.push((View::Test, trf("Base de test ({0})", &[&n.to_string()])));
    }
    entries.push((View::Bugs, trf("À signaler ({0})", &[&bug_count.to_string()])));
    entries.extend(shelves.iter().map(|c| {
        let listed = c.ids.iter().filter(|id| !hidden.contains(*id)).count();
        (View::Collection(c.name.clone()), format!("{} ({listed})", collections::display_name(&c.name)))
    }));
    entries.push((View::New, tr("Nouvelle collection…")));
    entries
}

/// What the grid's helpers need to change the user's collections.
#[derive(Clone)]
struct Shelf {
    ui: Rc<RefCell<Ui>>,
    bar: Bar,
    window: adw::ApplicationWindow,
    /// Rebuilds the library menu (names and counts).
    update_menu: Rc<dyn Fn()>,
    reload: Rc<dyn Fn()>,
    /// The details panel (its Steam line follows a change made from a card's menu).
    inspector: Inspector,
}

/// Creates a collection holding `ids` and saves it; gives back the name it is kept under.
fn new_collection(name: &str, ids: Vec<String>) -> Result<String, collections::NameError> {
    let mut all = collections::load();
    let name = collections::create(&mut all, name, ids)?;
    collections::save(&all);
    Ok(name)
}

/// Asks for a collection's name; `on_ok` gets what was typed.
fn ask_name(parent: &impl IsA<gtk::Widget>, heading: &str, initial: &str, on_ok: impl Fn(String) + 'static) {
    let dialog = adw::AlertDialog::new(Some(heading), None);
    let entry = gtk::Entry::builder().text(initial).placeholder_text(tr("Nom de la collection")).activates_default(true).build();
    dialog.set_extra_child(Some(&entry));
    let (cancel, ok) = (tr("Annuler"), tr("Valider"));
    dialog.add_responses(&[("cancel", cancel.as_str()), ("ok", ok.as_str())]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, response| {
        if response == "ok" {
            on_ok(entry.text().to_string());
        }
    });
    dialog.present(Some(parent));
}

fn empty(boxed: &gtk::Box) {
    while let Some(c) = boxed.first_child() {
        boxed.remove(&c);
    }
}

/// A line of a menu: a flat button with its text on the left.
fn menu_line(text: &str) -> gtk::Button {
    gtk::Button::builder().child(&gtk::Label::builder().label(text).xalign(0.0).build()).css_classes(["flat"]).build()
}

/// The folder Wallora may delete for `w`: only one it downloaded itself, a real folder (not a
/// link) named by its Workshop number, directly inside `root` (Wallora's download folder).
fn deletable_in(root: &Path, w: &Wallpaper) -> Option<PathBuf> {
    let named_by_number = !w.id.is_empty() && w.id.bytes().all(|b| b.is_ascii_digit()) && w.dir.file_name().is_some_and(|n| n == w.id.as_str());
    let inside = w.dir.parent().is_some_and(|parent| same_dir(parent, root));
    let real_folder = w.dir.symlink_metadata().is_ok_and(|m| m.is_dir());
    (w.source == Source::Wallora && named_by_number && inside && real_folder).then(|| w.dir.clone())
}

/// The folder of `w` that « Supprimer du disque » may delete, whatever library it is in: a real
/// folder (not a link: deleting would follow it elsewhere) holding the wallpaper's
/// `project.json`, never a library's own folder nor the home folder. In Wallora's download
/// folder, only one named by its Workshop number (see `deletable_in`).
fn deletable(w: &Wallpaper) -> Option<PathBuf> {
    if w.source == Source::Wallora {
        return deletable_in(&wallora_library::wallora_workshop_dir(), w);
    }
    let real_folder = w.dir.symlink_metadata().is_ok_and(|m| m.is_dir());
    let a_wallpaper = w.dir.join("project.json").is_file();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let deep = w.dir.components().count() >= 4 && home.as_deref().is_none_or(|h| !same_dir(&w.dir, h));
    let steam_named = w.source != Source::Steam || (!w.id.is_empty() && w.id.bytes().all(|b| b.is_ascii_digit()) && w.dir.file_name().is_some_and(|n| n == w.id.as_str()));
    (real_folder && a_wallpaper && deep && steam_named).then(|| w.dir.clone())
}

/// Asks, then deletes the folder of `w` from the disk.
fn delete_from_disk(w: &Wallpaper, dir: PathBuf, shelf: &Shelf) {
    if launch::playing().is_some_and(|p| same_dir(&p, &dir)) {
        shelf.bar.label.set_label(&trf("« {0} » est le fond en cours : arrête-le ou applique-en un autre avant de le supprimer.", &[&w.title]));
        return;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let shown = dir.display().to_string().replacen(&home, "~", 1);
    let mut body = trf("Le dossier {0} sera effacé du disque.", &[&shown]);
    // Subscribed in Steam's own folder: Steam would download it again at once, so Wallora
    // unsubscribes first (Steam then deletes it itself).
    let unsubscribe = w.source == Source::Steam && shelf.ui.borrow().subscribed.contains(&w.id);
    if unsubscribe {
        body.push_str(&tr(" Tu y es abonné sur Steam : Wallora te désabonne d'abord, sinon Steam le remettrait."));
    } else if shelf.ui.borrow().subscribed.contains(&w.id) {
        body.push_str(&tr(" Tu y es encore abonné sur Steam : il reviendra au prochain téléchargement de tes abonnements."));
    }
    let dialog = adw::AlertDialog::new(Some(&trf("Supprimer « {0} » ?", &[&w.title])), Some(&body));
    let (cancel, delete) = (tr("Annuler"), tr("Supprimer"));
    dialog.add_responses(&[("cancel", cancel.as_str()), ("delete", delete.as_str())]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (title, id, shelf2) = (w.title.clone(), w.id.clone(), shelf.clone());
    dialog.connect_response(None, move |_, response| {
        if response == "delete" {
            erase(title.clone(), id.clone(), dir.clone(), unsubscribe, shelf2.clone());
        }
    });
    dialog.present(Some(&shelf.window));
}

/// Deletes `dir` (the folder of the wallpaper `title`, `id`) without asking; unsubscribes first
/// when `unsubscribe`, and keeps the folder if Steam refuses.
fn erase(title: String, id: String, dir: PathBuf, unsubscribe: bool, shelf: Shelf) {
    glib::spawn_future_local(async move {
            if unsubscribe {
                shelf.bar.label.set_label(&tr("Désabonnement sur Steam…"));
                let args = vec!["unsubscribe".to_owned(), id.clone()];
                let result = gio::spawn_blocking(move || steam::helper(&args)).await.unwrap_or_else(|_| Err(steam::Failure::Other(tr("arrêt inattendu"))));
                let (changed, text) = subscription_outcome(&title, false, &result);
                if !changed {
                    // Still subscribed: deleting would only make Steam download it again.
                    shelf.bar.label.set_label(&text);
                    return;
                }
                let mut ui = shelf.ui.borrow_mut();
                ui.changes.insert(id.clone(), false);
                ui.subscribed.remove(&id);
            }
            // Steam may have deleted it already.
            match std::fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => shelf.bar.label.set_label(&trf("« {0} » n'a pas pu être supprimé : {1}", &[&title, &e.to_string()])),
                _ => shelf.bar.label.set_label(&trf("« {0} » supprimé du disque.", &[&title])),
            }
            (shelf.reload)();
    });
}

/// The wallpapers asked with « Télécharger et essayer » that have come: tried one at a time, the
/// next one waits until the question about the one on the desktop is answered.
#[derive(Default)]
struct Trials {
    waiting: VecDeque<String>,
    /// One is on the desktop with its question open, or the wallpaper of before is coming back.
    busy: bool,
}

/// Puts the next wallpaper that has come on every screen and asks whether to keep it. Kept: it
/// stays. Not kept: the wallpaper of before comes back (the screens' own ones too), and this
/// one is deleted from the disk.
fn try_next(trials: Rc<RefCell<Trials>>, shelf: Shelf, screen_bar: Rc<screens_page::ScreenBar>) {
    let id = {
        let mut t = trials.borrow_mut();
        if t.busy {
            return;
        }
        let Some(id) = t.waiting.pop_front() else { return };
        t.busy = true;
        id
    };
    let done: Rc<dyn Fn()> = {
        let (trials, shelf, screen_bar) = (trials.clone(), shelf.clone(), screen_bar.clone());
        Rc::new(move || {
            trials.borrow_mut().busy = false;
            try_next(trials.clone(), shelf.clone(), screen_bar.clone());
        })
    };
    // Wallora's own copy first: the Steam client leaves one in Steam's folder too, which Steam
    // may take away since the account is not subscribed.
    let mut found = copies(&id);
    found.sort_by_key(|w| w.source != Source::Wallora);
    let Some(w) = found.into_iter().find(|w| w.kind.supported()) else {
        crate::journal::warn(format!("trial: {id} came but cannot be shown"));
        shelf.bar.label.set_label(&trf("Le fond {0} est téléchargé, mais Wallora ne sait pas l'afficher : il n'est pas essayé.", &[&id]));
        done();
        return;
    };
    if !settings::Content::load().lists(&w) {
        done();
        return;
    }
    // What comes back if it is not kept.
    let before = launch::playing();
    let own = screen_bar.own_wallpapers();
    if let Err(e) = screen_bar.apply_everywhere() {
        shelf.bar.label.set_label(&e);
    }
    crate::journal::info(format!("trial: {} ({id})", w.title));
    shelf.bar.label.set_label(&trf("Essai de « {0} » sur ton bureau…", &[&w.title]));
    glib::spawn_future_local(async move {
        let dir = w.dir.clone();
        let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err(tr("le lanceur a planté")));
        screen_bar.refresh();
        if let Err(e) = res {
            put_back(before, own, &shelf, &screen_bar).await;
            shelf.bar.label.set_label(&failed(&trf("« {0} » n'a pas pu démarrer", &[&w.title]), &e));
            done();
            return;
        }
        set_playing(&shelf.bar, Some(&w.title));
        follow_accent(&shelf.bar, &w);
        let mut body = tr("Il est sur ton bureau. Oui : il reste. Non : le fond d'avant revient et celui-ci est supprimé du disque.");
        let left = trials.borrow().waiting.len();
        if left > 0 {
            body.push(' ');
            body.push_str(&trf("Ensuite : {0} déjà téléchargé(s) à essayer.", &[&left.to_string()]));
        }
        let dialog = adw::AlertDialog::new(Some(&trf("Garder « {0} » ?", &[&w.title])), Some(&body));
        let (no, yes) = (tr("Non"), tr("Oui"));
        dialog.add_responses(&[("no", no.as_str()), ("yes", yes.as_str())]);
        dialog.set_response_appearance("no", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("yes"));
        // Closed without an answer: kept (nothing is deleted without a « Non »).
        dialog.set_close_response("yes");
        let window = shelf.window.clone();
        dialog.connect_response(None, move |_, response| {
            let (w, shelf, screen_bar, done) = (w.clone(), shelf.clone(), screen_bar.clone(), done.clone());
            if response != "no" {
                crate::journal::info(format!("trial kept: {}", w.id));
                ask_framing_later(&screen_bar, None, w);
                done();
                return;
            }
            crate::journal::info(format!("trial not kept: {}", w.id));
            let (before, own) = (before.clone(), own.clone());
            glib::spawn_future_local(async move {
                put_back(before, own, &shelf, &screen_bar).await;
                // Every copy: Wallora's and the one the Steam client left in Steam's folder.
                for copy in copies(&w.id) {
                    match deletable(&copy) {
                        // The wallpaper of before did not come back: this one still plays.
                        Some(dir) if launch::playing().is_some_and(|p| same_dir(&p, &dir)) => shelf.bar.label.set_label(&trf("« {0} » est encore le fond en cours : il reste sur le disque.", &[&w.title])),
                        Some(dir) => {
                            let unsubscribe = copy.source == Source::Steam && shelf.ui.borrow().subscribed.contains(&copy.id);
                            crate::journal::info(format!("trial: deleting {}", dir.display()));
                            erase(w.title.clone(), w.id.clone(), dir, unsubscribe, shelf.clone());
                        }
                        None => {
                            crate::journal::warn(format!("trial: {} cannot be deleted", copy.dir.display()));
                            shelf.bar.label.set_label(&trf("« {0} » reste sur le disque : Wallora ne peut pas supprimer son dossier ({1}).", &[&w.title, &copy.dir.display().to_string()]));
                        }
                    }
                }
                done();
            });
        });
        window.present();
        dialog.present(Some(&window));
    });
}

/// Every copy of the wallpaper `id` on the disk, one per library folder (the library itself
/// lists only the first one found).
fn copies(id: &str) -> Vec<Wallpaper> {
    wallora_library::folders()
        .into_iter()
        .filter(|(root, _)| root.join(id).is_dir())
        .filter_map(|(root, source)| wallora_library::scan_folders(&[(root, source)]).into_iter().find(|w| w.id == id))
        .collect()
}

/// Gives back what played before a trial: the screens' own wallpapers, then the wallpaper (or
/// nothing, if none played).
async fn put_back(before: Option<PathBuf>, own: Vec<(String, PathBuf)>, shelf: &Shelf, screen_bar: &Rc<screens_page::ScreenBar>) {
    if let Err(e) = screen_bar.give_back(&own) {
        shelf.bar.label.set_label(&e);
    }
    match before {
        Some(dir) => {
            shelf.bar.label.set_label(&tr("Retour au fond d'avant…"));
            let content = settings::Content::load();
            let w = wallora_library::scan().into_iter().find(|w| same_dir(&w.dir, &dir) && content.lists(w));
            let d = dir.clone();
            match gio::spawn_blocking(move || launch::apply(&d)).await.unwrap_or_else(|_| Err(tr("le lanceur a planté"))) {
                Ok(_) => {
                    let title = w.as_ref().map(|w| w.title.clone()).unwrap_or_else(|| tr("Fond en cours"));
                    set_playing(&shelf.bar, Some(&title));
                    if let Some(w) = &w {
                        follow_accent(&shelf.bar, w);
                    }
                }
                Err(e) => shelf.bar.label.set_label(&failed(&tr("Le fond d'avant n'a pas pu revenir"), &e)),
            }
        }
        None => {
            let _ = gio::spawn_blocking(launch::stop).await;
            accent::paint_app();
            set_playing(&shelf.bar, None);
        }
    }
    screen_bar.refresh();
}

/// Fills the right-click menu of the card of `w`: apply, the collections, then the folder, the
/// Workshop page and deleting.
fn fill_card_menu(boxed: &gtk::Box, popover: &gtk::Popover, w: &Wallpaper, shelf: &Shelf, apply: &gtk::Button) {
    empty(boxed);
    if w.kind.supported() {
        let line = menu_line(&tr("Appliquer"));
        let (popover, apply) = (popover.clone(), apply.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            apply.emit_clicked();
        });
        boxed.append(&line);
    }
    if settings::Content::load().safe {
        let line = menu_line(&tr("Écarter du mode safe"));
        let (id, shelf, popover) = (w.id.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            if let Err(e) = settings::set_excluded(&id, true) {
                problem!("safe mode preference not saved: {e}");
                shelf.bar.label.set_label(&tr("Impossible d’enregistrer ce choix."));
                return;
            }
            shelf.ui.borrow_mut().undo_exclusion = Some(id.clone());
            let reload = shelf.reload.clone();
            glib::idle_add_local_once(move || {
                reload();
                downloads::content_changed();
            });
        });
        boxed.append(&line);
    }
    let view = shelf.ui.borrow().view.clone();
    if let View::Collection(name) = view {
        let line = menu_line(&tr("Retirer de cette collection"));
        let (id, shelf, popover) = (w.id.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            let mut all = collections::load();
            if collections::set_member(&mut all, &name, &id, false) {
                collections::save(&all);
            }
            (shelf.reload)();
        });
        boxed.append(&line);
    }
    boxed.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    shelf_rows(boxed, popover, w, shelf);
    boxed.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    {
        let line = menu_line(&tr("Ouvrir le dossier"));
        let (dir, shelf, popover) = (w.dir.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            gtk::FileLauncher::new(Some(&gio::File::for_path(&dir))).launch(Some(&shelf.window), gio::Cancellable::NONE, |_| {});
        });
        boxed.append(&line);
    }
    if !w.id.is_empty() && w.id.bytes().all(|b| b.is_ascii_digit()) {
        let line = menu_line(&tr("Voir la page du Workshop"));
        let (id, shelf, popover) = (w.id.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            gtk::UriLauncher::new(&format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}")).launch(Some(&shelf.window), gio::Cancellable::NONE, |_| {});
        });
        boxed.append(&line);
    }
    let subscribed = subscription(&shelf.ui.borrow(), w);
    if let Some(subscribed) = subscribed {
        let line = menu_line(&if subscribed { tr("Se désabonner…") } else { tr("S'abonner") });
        let (w, shelf, popover) = (w.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            let (ui, bar, inspector) = (shelf.ui.clone(), shelf.bar.clone(), shelf.inspector.clone());
            if subscribed {
                ask_unsubscribe(ui, bar, inspector, w.clone(), &shelf.window);
            } else {
                change_subscription(ui, bar, inspector, w.clone(), true);
            }
        });
        boxed.append(&line);
    }
    if let Some(dir) = deletable(w) {
        let line = menu_line(&tr("Supprimer du disque…"));
        line.add_css_class("destructive-action");
        let (w, shelf, popover) = (w.clone(), shelf.clone(), popover.clone());
        line.connect_clicked(move |_| {
            popover.popdown();
            delete_from_disk(&w, dir.clone(), &shelf);
        });
        boxed.append(&line);
    }
}

/// Fills `boxed` (the content of `popover`) with the collections of `w`.
fn fill_shelves(boxed: &gtk::Box, popover: &gtk::Popover, w: Option<&Wallpaper>, shelf: &Shelf) {
    empty(boxed);
    if let Some(w) = w {
        shelf_rows(boxed, popover, w, shelf);
    }
}

/// Adds to `boxed` (the content of `popover`) one check box per collection for `w`, and the
/// button that creates a collection holding it.
fn shelf_rows(boxed: &gtk::Box, popover: &gtk::Popover, w: &Wallpaper, shelf: &Shelf) {
    let all = collections::load();
    let heading = if all.is_empty() { tr("Aucune collection pour l'instant") } else { tr("Ranger dans une collection") };
    boxed.append(&gtk::Label::builder().label(&heading).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    for c in &all {
        let check = gtk::CheckButton::builder().label(collections::display_name(&c.name)).active(c.ids.contains(&w.id)).build();
        let (name, id, shelf, popover) = (c.name.clone(), w.id.clone(), shelf.clone(), popover.clone());
        check.connect_toggled(move |b| {
            let mut all = collections::load();
            if collections::set_member(&mut all, &name, &id, b.is_active()) {
                collections::save(&all);
            }
            // Taken out of the collection on screen: the grid has to lose it.
            let leaves_the_view = !b.is_active() && shelf.ui.borrow().view == View::Collection(name.clone());
            if leaves_the_view {
                popover.popdown();
                (shelf.reload)();
            } else {
                (shelf.update_menu)();
            }
        });
        boxed.append(&check);
    }
    let new = gtk::Button::builder().label(tr("Nouvelle collection…")).css_classes(["flat"]).build();
    let (id, title, shelf, popover) = (w.id.clone(), w.title.clone(), shelf.clone(), popover.clone());
    new.connect_clicked(move |_| {
        popover.popdown();
        let (id, title, shelf) = (id.clone(), title.clone(), shelf.clone());
        ask_name(&shelf.window.clone(), &tr("Nouvelle collection"), "", move |name| match new_collection(&name, vec![id.clone()]) {
            Ok(name) => {
                shelf.bar.label.set_label(&trf("« {0} » rangé dans la nouvelle collection « {1} ».", &[&title, &collections::display_name(&name)]));
                (shelf.update_menu)();
            }
            Err(e) => shelf.bar.label.set_label(&e.message()),
        });
    });
    boxed.append(&new);
}

/// The wallpapers to list and how many were left out: the questionable and mature ones stay out
/// unless the user asked to see them.
fn visible(all: Vec<Wallpaper>, content: &settings::Content) -> (Vec<Wallpaper>, usize) {
    let total = all.len();
    let shown: Vec<Wallpaper> = all.into_iter().filter(|w| content.lists(w)).collect();
    let hidden = if content.safe { 0 } else { total - shown.len() };
    (shown, hidden)
}

/// Shared by the label and its tooltip. Both arguments count only listed wallpapers.
fn library_count(shown: usize, total: usize) -> String {
    let noun = tr(if total == 1 { "fond" } else { "fonds" });
    if shown == total { trf("{0} {1}", &[&total.to_string(), &noun]) } else { trf("{0} / {1} {2}", &[&shown.to_string(), &total.to_string(), &noun]) }
}

/// Whether `w` answers the search `q` (lower case; empty: everything does).
fn matches(w: &Wallpaper, q: &str) -> bool {
    q.is_empty() || w.title.to_lowercase().contains(q) || w.tags.iter().any(|t| t.to_lowercase().contains(q)) || w.id.contains(q)
}

#[derive(Default)]
struct OrientationFilter {
    selected: Option<Shape>,
    cache: HashMap<PathBuf, Option<Shape>>,
    revision: usize,
    scanning: bool,
}

impl OrientationFilter {
    fn accepts(&self, w: &Wallpaper, query: &str) -> bool {
        matches(w, query) && self.selected.is_none_or(|shape| self.cache.get(&w.dir) == Some(&Some(shape)))
    }
}

/// After an apply: the portrait crop question, unless the wallpaper is portrait itself (its
/// real size is read off the UI thread).
fn ask_framing_later(screen_bar: &Rc<screens_page::ScreenBar>, target: Option<String>, w: Wallpaper) {
    let screen_bar = screen_bar.clone();
    glib::spawn_future_local(async move {
        let measured = w.clone();
        let shape = gio::spawn_blocking(move || orientation(&measured)).await.ok().flatten();
        screen_bar.ask_framing(target.as_deref(), &w.dir, shape == Some(Shape::Portrait));
    });
}

fn orientation(w: &Wallpaper) -> Option<Shape> {
    wallora_library::inspect_shape(w).1.or_else(|| {
        let (width, height) = image::image_dimensions(w.preview.as_ref()?).ok()?;
        Shape::from_size(width.into(), height.into())
    })
}

const EMPTY_TITLE: &str = "Aucun fond trouvé";
const EMPTY_TEXT: &str = "Wallora lit les fonds Wallpaper Engine téléchargés par Steam et ceux qu'il télécharge lui-même. \
                          Abonne-toi à des fonds sur le Workshop, ou ajoute-les ici bientôt.";
const HIDDEN_HINT: &str = "Contenu sensible ou mature masqué. Pour le voir : Réglages → Bibliothèque, éteindre « Masquer le contenu sensible » ou « Masquer le contenu mature ».";

#[derive(Clone)]
struct Inspector {
    picture: gtk::Picture,
    title: gtk::Label,
    copy: gtk::Button,
    meta: gtk::Label,
    tags: gtk::Label,
    folder: gtk::Label,
    apply: gtk::Button,
    vertical: gtk::Button,
    note: gtk::Label,
    /// "Steam : abonné" and the subscribe / unsubscribe button (Workshop wallpapers only).
    steam: gtk::Box,
    steam_state: gtk::Label,
    steam_button: gtk::Button,
    /// « Il y a un souci » ; `bug_busy`: the box is being set for the wallpaper shown, not by the user.
    bug: gtk::CheckButton,
    bug_busy: Rc<Cell<bool>>,
    /// The star: the wallpaper shown is one of the favourites; `fav_busy` as `bug_busy`.
    fav: gtk::ToggleButton,
    fav_busy: Rc<Cell<bool>>,
    /// "Collections": the user's collections this wallpaper is in.
    shelf: gtk::MenuButton,
    shelf_box: gtk::Box,
    props: gtk::Box,
}

#[derive(Clone)]
struct Bar {
    label: gtk::Label,
    restart: gtk::Button,
    stop: gtk::Button,
}

fn build(app: &adw::Application) {
    // Started a second time, the application shows the window it already has: two windows would
    // not follow each other's library and settings.
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    let ui = Rc::new(RefCell::new(Ui { library: Vec::new(), hidden_ids: HashSet::new(), undo_exclusion: None, test_shown: 0, blur: false, subscribed: HashSet::new(), changes: HashMap::new(), selected: None, search: String::new(), orientation: OrientationFilter::default(), view: View::Library, menu: Vec::new() }));

    // --- grid ---
    let flow = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(12)
        .row_spacing(6)
        .column_spacing(6)
        .selection_mode(gtk::SelectionMode::Single)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    // Wallpapers being downloaded from the Workshop: in the library from the click on, their
    // card filling up, as in Wallpaper Engine (see `downloads`).
    let coming = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(12)
        .row_spacing(6)
        .column_spacing(6)
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .margin_start(12)
        .margin_end(12)
        .visible(false)
        .build();
    let grid_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    grid_box.append(&coming);
    grid_box.append(&flow);
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&grid_box).build();

    let empty = adw::StatusPage::builder().icon_name(APP_ID).title(tr(EMPTY_TITLE)).description(tr(EMPTY_TEXT)).vexpand(true).build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroller, Some("grid"));
    stack.add_named(&empty, Some("empty"));

    // --- search ---
    // In a narrow window the count gives up its room before the search does (cut with "…").
    let search = gtk::SearchEntry::builder().placeholder_text(tr("Rechercher un fond ou un tag")).hexpand(true).width_request(200).build();
    let count = gtk::Label::builder().css_classes(["dim-label", "caption"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
    count.bind_property("label", &count, "tooltip-text").build();
    let search_row = gtk::Box::builder()
        .spacing(12)
        .margin_top(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    let title = gtk::Label::builder().label(tr("Bibliothèque")).css_classes(["title-2"]).build();
    search_row.append(&title);
    // The library, the user's collections, and (temporary) the test base when `testlibrary`
    // names one in config.json. Filled by `update_menu`.
    let test_count = wallora_library::scan_test().len();
    let first_entry = tr("Ma bibliothèque");
    let which = gtk::DropDown::from_strings(&[first_entry.as_str()]);
    which.set_tooltip_text(Some(&tr("Ma bibliothèque ou une de tes collections")));
    search_row.append(&which);
    let rename = gtk::Button::builder().icon_name("document-edit-symbolic").tooltip_text(tr("Renommer cette collection")).css_classes(["flat"]).visible(false).build();
    let delete = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text(tr("Supprimer cette collection (les fonds restent sur le disque)")).css_classes(["flat"]).visible(false).build();
    search_row.append(&rename);
    search_row.append(&delete);
    // « À signaler » only: one report for every wallpaper of the list (the machine written once).
    let report_all = gtk::Button::builder()
        .label(tr("Créer le rapport"))
        .tooltip_text(tr("Un seul rapport pour tous les fonds de cette liste, à relire puis copier dans ton signalement"))
        .css_classes(["suggested-action", "pill"])
        .visible(false)
        .build();
    search_row.append(&report_all);
    // The wallpapers shown in « À signaler » (folder, title), for « Créer le rapport ».
    let listed: Rc<RefCell<Vec<(PathBuf, String)>>> = Rc::default();
    let shape = gtk::DropDown::from_strings(&[&tr("Toutes les orientations"), &tr("Portrait"), &tr("Paysage")]);
    search_row.append(&shape);
    search_row.append(&search);
    search_row.append(&count);
    let undo = gtk::Button::builder().label(tr("Annuler l’exclusion")).visible(false).build();
    search_row.append(&undo);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&search_row);
    content.append(&stack);

    // --- inspector ---
    let inspector = inspector();
    let side = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&inspector_box(&inspector))
        .build();

    let split = adw::OverlaySplitView::builder()
        .sidebar_position(gtk::PackType::End)
        .content(&content)
        .sidebar(&side)
        .min_sidebar_width(320.0)
        .max_sidebar_width(400.0)
        .build();

    // --- playback bar ---
    let bar = Bar {
        label: gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build(),
        restart: gtk::Button::builder().label(tr("Relancer")).tooltip_text(tr("Redémarre le fond en cours (pour voir les derniers changements du moteur ou des réglages)")).build(),
        stop: gtk::Button::builder().label(tr("Arrêter")).build(),
    };
    let bar_box = gtk::Box::builder().spacing(12).css_classes(["wallora-bar"]).build();
    bar_box.append(&bar.label);
    bar_box.append(&bar.restart);
    bar_box.append(&bar.stop);

    // Brand, as in Saya Studio: the icon, then the name in warm orange.
    let brand = gtk::Box::builder().spacing(8).build();
    let logo = gtk::Image::builder().icon_name(APP_ID).pixel_size(26).css_classes(["wallora-logo"]).build();
    brand.append(&logo);
    brand.append(&gtk::Label::builder().label(tr("Wallora")).css_classes(["wallora-brand"]).build());
    // The two pages of the window, as tabs in the middle of the title bar.
    let tabs = adw::ToggleGroup::builder().css_classes(["wallora-tabs", "round"]).valign(gtk::Align::Center).build();
    tabs.add(adw::Toggle::builder().name("library").label(tr("Bibliothèque")).build());
    tabs.add(adw::Toggle::builder().name("workshop").label(tr("Workshop")).build());
    tabs.add(adw::Toggle::builder().name("rotation").label(tr("Rotation")).build());
    tabs.add(adw::Toggle::builder().name("hotkeys").label(tr("Raccourcis")).build());
    tabs.add(adw::Toggle::builder().name("journal").label(tr("Journal")).build());
    let header = adw::HeaderBar::builder().title_widget(&tabs).build();
    header.pack_start(&brand);
    let toggle = gtk::ToggleButton::builder()
        .icon_name("view-dual-symbolic")
        .tooltip_text(tr("Détails du fond"))
        .active(true)
        .build();
    toggle.bind_property("active", &split, "show-sidebar").sync_create().bidirectional().build();
    header.pack_end(&toggle);
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text(tr("Relire la bibliothèque")).build();
    header.pack_start(&refresh);
    header.pack_start(&update_ui::button());
    let prefs = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text(tr("Réglages (qualité, images par seconde, pauses)")).build();
    header.pack_end(&prefs);

    let pages = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    pages.add_named(&split, Some("library"));
    {
        // The library's own buttons are of no use on the Workshop page.
        let (pages, toggle, refresh) = (pages.clone(), toggle.clone(), refresh.clone());
        tabs.connect_active_name_notify(move |tabs| {
            let name = tabs.active_name().map_or_else(|| "library".to_owned(), |n| n.to_string());
            if pages.child_by_name(&name).is_some() {
                pages.set_visible_child_name(&name);
            }
            toggle.set_visible(name == "library");
            refresh.set_visible(name == "library");
        });
    }

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    let warning = adw::Banner::builder().button_label(tr("Réglages")).build();
    let refresh_warning = |banner: &adw::Banner| {
        let message = extension::warning(extension::state());
        banner.set_title(message.as_deref().unwrap_or_default());
        banner.set_revealed(message.is_some());
    };
    refresh_warning(&warning);
    let settings_button = prefs.downgrade();
    warning.connect_button_clicked(move |_| {
        if let Some(button) = settings_button.upgrade() {
            button.emit_clicked();
        }
    });
    toolbar.add_top_bar(&warning);
    // Wallora's « pause » shortcut holds across sessions: said here, with the way back.
    let paused = adw::Banner::builder().title(tr("Les fonds sont en pause (raccourci Pause).")).button_label(tr("Reprendre")).build();
    paused.set_revealed(wallora_desktop::user_paused());
    paused.connect_button_clicked(|banner| {
        launch::resume();
        banner.set_revealed(wallora_desktop::user_paused());
    });
    toolbar.add_top_bar(&paused);
    toolbar.set_content(Some(&pages));
    toolbar.add_bottom_bar(&bar_box);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(tr("Wallora"))
        .default_width(1280)
        .default_height(800)
        .content(&toolbar)
        .build();
    // The shortcut works with the window closed or behind: looked at again when it comes back.
    window.connect_is_active_notify(move |w| {
        if w.is_active() {
            paused.set_revealed(wallora_desktop::user_paused());
        }
    });

    // The screens, above the grid: which screen a wallpaper is applied to. Built after the
    // window, which the framing is shown over.
    let screen_bar = Rc::new(screens_page::bar(screens_page::Hooks {
        window: window.clone(),
        say: {
            let bar = bar.clone();
            Rc::new(move |text: String| bar.label.set_label(&text))
        },
        library: {
            let ui = ui.clone();
            Rc::new(move || ui.borrow().library.iter().map(|w| (w.title.clone(), w.dir.clone())).collect())
        },
        target_changed: {
            let apply = inspector.apply.clone();
            Rc::new(move |target: Option<String>| apply.set_label(&apply_label(target.as_deref())))
        },
        selected: {
            let ui = ui.clone();
            Rc::new(move || {
                let ui = ui.borrow();
                ui.selected.and_then(|i| ui.library.get(i)).map(|w| w.dir.clone())
            })
        },
    }));
    content.insert_child_after(&screen_bar.widget, Some(&search_row));
    {
        let screen_bar = screen_bar.clone();
        inspector.vertical.connect_clicked(move |_| {
            screen_bar.frame_selected_vertical();
        });
    }

    // --- behaviour ---
    // "12 fonds", "3 / 12 fonds" while searching: the wallpapers listed only.
    let update_count = {
        let ui = ui.clone();
        let count = count.clone();
        move || {
            let ui = ui.borrow();
            let total = ui.library.len();
            let shown = ui.library.iter().filter(|w| ui.orientation.accepts(w, &ui.search)).count();
            let text = library_count(shown, total);
            count.set_label(&text);
            count.set_tooltip_text(Some(&text));
        }
    };

    {
        let ui = ui.clone();
        flow.set_filter_func(move |child| {
            let ui = ui.borrow();
            ui.library.get(child.index() as usize).is_none_or(|w| ui.orientation.accepts(w, &ui.search))
        });
    }
    {
        let ui = ui.clone();
        let inspector = inspector.clone();
        flow.connect_selected_children_changed(move |f| {
            let Some(child) = f.selected_children().into_iter().next() else { return };
            let i = child.index() as usize;
            ui.borrow_mut().selected = Some(i);
            let ui = ui.borrow();
            if let Some(w) = ui.library.get(i) {
                show(&inspector, w, ui.blur && w.is_mature());
                show_steam(&inspector, subscription(&ui, w));
            }
        });
    }

    // Only probe the media on demand. Share one scan between both orientations and
    // discard results from a previous library if the user reloads mid-scan.
    let filter_grid: Rc<dyn Fn()> = {
        let (ui, flow, update_count, inspector) = (ui.clone(), flow.clone(), update_count.clone(), inspector.clone());
        Rc::new(move || {
            flow.invalidate_filter();
            update_count();
            let next = {
                let ui = ui.borrow();
                let visible = |w: &Wallpaper| ui.orientation.accepts(w, &ui.search);
                if ui.selected.and_then(|i| ui.library.get(i)).is_some_and(visible) {
                    return;
                }
                ui.library.iter().position(visible)
            };
            if let Some(child) = next.and_then(|i| flow.child_at_index(i as i32)) {
                flow.select_child(&child);
            } else {
                flow.unselect_all();
                ui.borrow_mut().selected = None;
                clear(&inspector);
            }
        })
    };
    {
        let (ui, filter_grid) = (ui.clone(), filter_grid.clone());
        search.connect_search_changed(move |s| {
            ui.borrow_mut().search = s.text().to_lowercase();
            filter_grid();
        });
    }
    let scan_shapes: Rc<dyn Fn()> = {
        let (ui, filter_grid) = (ui.clone(), filter_grid.clone());
        Rc::new(move || {
            filter_grid();
            let mut state = ui.borrow_mut();
            if state.orientation.selected.is_none() || state.orientation.scanning {
                return;
            }
            let missing: Vec<_> = state.library.iter().filter(|w| !state.orientation.cache.contains_key(&w.dir)).cloned().collect();
            if missing.is_empty() {
                return;
            }
            state.orientation.scanning = true;
            let revision = state.orientation.revision;
            let (ui, filter_grid) = (ui.clone(), filter_grid.clone());
            glib::spawn_future_local(async move {
                let mut pending = missing.into_iter();
                loop {
                    let batch: Vec<_> = pending.by_ref().take(16).collect();
                    if batch.is_empty() || ui.borrow().orientation.selected.is_none() {
                        break;
                    }
                    let result = gio::spawn_blocking(move || batch.into_iter().map(|w| {
                        let shape = orientation(&w);
                        (w.dir, shape)
                    }).collect::<Vec<_>>()).await;
                    if ui.borrow().orientation.revision != revision {
                        return;
                    }
                    let Ok(entries) = result else { break };
                    ui.borrow_mut().orientation.cache.extend(entries);
                    filter_grid();
                }
                if ui.borrow().orientation.revision == revision {
                    ui.borrow_mut().orientation.scanning = false;
                }
            });
        })
    };
    {
        let (ui, scan_shapes) = (ui.clone(), scan_shapes.clone());
        shape.connect_selected_notify(move |s| {
            ui.borrow_mut().orientation.selected = match s.selected() {
                1 => Some(Shape::Portrait),
                2 => Some(Shape::Landscape),
                _ => None,
            };
            scan_shapes();
        });
    }

    // Rebuilds the library menu from the collections on disk and puts it back on what the grid
    // lists. `menu_busy`: the menu is being rebuilt, its selection is not a choice of the user's.
    let menu_busy = Rc::new(Cell::new(false));
    let update_menu: Rc<dyn Fn()> = {
        let (ui, which, busy, rename, delete) = (ui.clone(), which.clone(), menu_busy.clone(), rename.clone(), delete.clone());
        Rc::new(move || {
            let (test_shown, hidden) = {
                let ui = ui.borrow();
                (ui.test_shown, ui.hidden_ids.clone())
            };
            let listed = |ids: std::collections::BTreeSet<String>| ids.iter().filter(|id| !hidden.contains(*id)).count();
            let entries = menu_entries((test_count > 0).then_some(test_shown), listed(favorites::load()), listed(bugs::load()), &collections::load(), &hidden);
            let view = ui.borrow().view.clone();
            let labels: Vec<&str> = entries.iter().map(|(_, label)| label.as_str()).collect();
            let at = entries.iter().position(|(v, _)| *v == view).unwrap_or(0) as u32;
            busy.set(true);
            // The list is replaced only when it reads differently: most calls only move it.
            let shown = which.model().and_downcast::<gtk::StringList>();
            let same = shown.is_some_and(|m| m.n_items() as usize == labels.len() && labels.iter().enumerate().all(|(i, l)| m.string(i as u32).is_some_and(|s| s == *l)));
            if !same {
                which.set_model(Some(&gtk::StringList::new(&labels)));
            }
            if which.selected() != at {
                which.set_selected(at);
            }
            busy.set(false);
            ui.borrow_mut().menu = entries.into_iter().map(|(v, _)| v).collect();
            let in_collection = matches!(view, View::Collection(_));
            rename.set_visible(in_collection);
            delete.set_visible(in_collection);
        })
    };

    // Reads the library again and rebuilds the grid: at startup, on "refresh", when the menu picks
    // something else and when Settings changed what is shown. The wallpaper playing is selected,
    // else the first.
    // The stars of the cards listed (by wallpaper id), and what a star does: set once the
    // grid's helpers exist, below. `fav_busy`: a star is being set to follow the other one.
    let stars: Rc<RefCell<HashMap<String, Vec<gtk::ToggleButton>>>> = Rc::default();
    let on_star: Rc<RefCell<Option<StarFn>>> = Rc::default();
    let fav_busy = inspector.fav_busy.clone();
    let reload: Rc<dyn Fn()> = {
        let (stars, on_star, fav_busy) = (stars.clone(), on_star.clone(), fav_busy.clone());
        let (ui, flow, stack, empty, inspector, update_count, update_menu) = (ui.clone(), flow.clone(), stack.clone(), empty.clone(), inspector.clone(), update_count.clone(), update_menu.clone());
        let (report_all, listed) = (report_all.clone(), listed.clone());
        let undo = undo.clone();
        let (bar, screen_bar) = (bar.clone(), screen_bar.clone());
        Rc::new(move || {
            let content = settings::Content::load();
            if content.safe {
                screen_bar.refresh();
                if launch::playing().is_some_and(|p| !content.allows_path(&p)) {
                    set_playing(&bar, Some(&tr("Fond en cours")));
                }
            }
            let shelves = collections::load();
            let view = {
                let mut ui = ui.borrow_mut();
                // The collection on screen was deleted (here or in the file): back to the library.
                if matches!(&ui.view, View::Collection(name) if !shelves.iter().any(|c| &c.name == name)) {
                    ui.view = View::Library;
                }
                ui.view.clone()
            };
            // A wallpaper ticked « Il y a un souci » is shown only in « À signaler » until it is
            // unticked: then it is back where it was (its collections are never changed).
            let marked = bugs::load();
            let all = match &view {
                View::Test => wallora_library::scan_test(),
                View::Collection(name) => {
                    let mut available = wallora_library::scan();
                    available.extend(wallora_library::scan_test());
                    shelves.iter().find(|c| &c.name == name).map(|c| collections::members(c, available)).unwrap_or_default()
                }
                View::Favorites => {
                    let starred = favorites::load();
                    let mut all = wallora_library::scan();
                    all.extend(wallora_library::scan_test());
                    let mut seen = HashSet::new();
                    all.into_iter().filter(|w| starred.contains(&w.id) && seen.insert(w.id.clone())).collect()
                }
                View::Bugs => {
                    let mut all = wallora_library::scan();
                    all.extend(wallora_library::scan_test());
                    let mut seen = HashSet::new();
                    all.into_iter().filter(|w| marked.contains(&w.id) && seen.insert(w.id.clone())).collect()
                }
                View::Library | View::New => wallora_library::scan(),
            };
            let all: Vec<_> = if view == View::Bugs { all } else { all.into_iter().filter(|w| !marked.contains(&w.id)).collect() };
            let (library, hidden) = visible(all, &content);
            // What the settings hide anywhere, for the menu's counts.
            let test_base = wallora_library::scan_test();
            let test_shown = test_base.iter().filter(|w| content.lists(w)).count();
            let mut hidden_ids: HashSet<String> = wallora_library::scan().into_iter().chain(test_base).filter(|w| !content.lists(w)).map(|w| w.id).collect();
            if content.safe { hidden_ids.extend(content.excluded.iter().cloned()); }
            let blur = content.blurs();
            flow.remove_all();
            let starred = favorites::load();
            stars.borrow_mut().clear();
            for w in &library {
                let (widget, star) = card(w, blur && w.is_mature(), starred.contains(&w.id));
                let (id, busy, on_star) = (w.id.clone(), fav_busy.clone(), on_star.clone());
                star.connect_toggled(move |b| {
                    star_icon(b);
                    if busy.get() {
                        return;
                    }
                    let f = on_star.borrow().clone();
                    if let Some(f) = f {
                        f(&id, b.is_active());
                    }
                });
                stars.borrow_mut().entry(w.id.clone()).or_default().push(star);
                flow.append(&widget);
            }
            // Reports are made from « À signaler » only.
            let bugs_view = view == View::Bugs;
            *listed.borrow_mut() = if bugs_view { library.iter().map(|w| (w.dir.clone(), w.title.clone())).collect() } else { Vec::new() };
            report_all.set_visible(bugs_view && !library.is_empty());
            inspector.copy.set_visible(bugs_view);
            if library.is_empty() && hidden > 0 {
                empty.set_title(&tr("Aucun fond à afficher"));
                empty.set_description(Some(&tr(HIDDEN_HINT)));
            } else if view == View::Bugs {
                empty.set_title(&tr("Rien à signaler"));
                empty.set_description(Some(&tr("Coche « Il y a un souci » dans le panneau de détails d'un fond qui s'affiche mal : il est rangé ici, prêt à être signalé. Décoche-le quand il est réparé.")));
            } else if view == View::Favorites {
                empty.set_title(&tr("Aucun favori"));
                empty.set_description(Some(&tr("Clique sur l'étoile d'un fond pour le retrouver ici.")));
            } else if matches!(view, View::Collection(_)) {
                empty.set_title(&tr("Collection vide"));
                empty.set_description(Some(&tr("Dans « Ma bibliothèque », fais un clic droit sur un fond (ou le bouton « Collections » du panneau de détails) pour le ranger ici.")));
            } else {
                empty.set_title(&tr(EMPTY_TITLE));
                empty.set_description(Some(&tr(EMPTY_TEXT)));
            }
            let downloading = matches!(view, View::Library | View::New) && !downloads::items().is_empty();
            stack.set_visible_child_name(if library.is_empty() && !downloading { "empty" } else { "grid" });
            let start = launch::playing().and_then(|p| library.iter().position(|w| same_dir(&w.dir, &p))).unwrap_or(0);
            let mut subscribed = wallora_library::steam::subscriptions();
            {
                let mut ui = ui.borrow_mut();
                for (id, now) in &ui.changes {
                    if *now {
                        subscribed.insert(id.clone());
                    } else {
                        subscribed.remove(id);
                    }
                }
                ui.subscribed = subscribed;
                ui.library = library;
                ui.orientation.cache.clear();
                ui.orientation.revision += 1;
                ui.orientation.scanning = false;
                ui.hidden_ids = hidden_ids;
                if !content.safe { ui.undo_exclusion = None; }
                undo.set_visible(ui.undo_exclusion.is_some());
                ui.test_shown = test_shown;
                ui.blur = blur;
                ui.selected = None;
            }
            update_count();
            update_menu();
            match flow.child_at_index(start as i32) {
                Some(child) => flow.select_child(&child),
                None => clear(&inspector),
            }
            scan_shapes();
        })
    };
    {
        let (ui, reload, bar) = (ui.clone(), reload.clone(), bar.clone());
        undo.connect_clicked(move |_| {
            let Some(id) = ui.borrow().undo_exclusion.clone() else { return };
            if let Err(e) = settings::set_excluded(&id, false) {
                problem!("safe mode preference not saved: {e}");
                bar.label.set_label(&tr("Impossible d’enregistrer ce choix."));
                return;
            }
            ui.borrow_mut().undo_exclusion = None;
            reload();
            downloads::content_changed();
        });
    }
    let shelf = Shelf { ui: ui.clone(), bar: bar.clone(), window: window.clone(), update_menu: update_menu.clone(), reload: reload.clone(), inspector: inspector.clone() };
    {
        // Back on the library: read again (wallpapers deleted or downloaded meanwhile, the
        // settings), and the wallpaper playing selected, its settings in the details panel.
        let reload = reload.clone();
        tabs.connect_active_name_notify(move |tabs| {
            if tabs.active_name().is_none_or(|n| n == "library") {
                reload();
            }
        });
    }
    {
        let ui = ui.clone();
        let bar = bar.clone();
        let screen_bar = screen_bar.clone();
        inspector.apply.connect_clicked(move |b| {
            let Some(w) = ui.borrow().selected.and_then(|i| ui.borrow().library.get(i).cloned()) else { return };
            let target = screen_bar.target();
            // One screen while a wallpaper plays: the player takes it from the file, live.
            if let Some(connector) = &target
                && launch::playing().is_some()
            {
                match screen_bar.apply_here(connector, &w.dir) {
                    Ok(()) => {
                        bar.label.set_label(&trf("{0} : « {1} » appliqué.", &[connector, &w.title]));
                        ask_framing_later(&screen_bar, Some(connector.clone()), w.clone());
                        follow_accent(&bar, &w);
                    }
                    Err(e) => bar.label.set_label(&failed(&trf("« {0} » n'a pas pu être appliqué sur {1}", &[&w.title, connector]), &e)),
                }
                return;
            }
            // Every screen (or nothing plays yet: the player starts with it everywhere, and the
            // chosen screen keeps it as its own).
            let written = match &target {
                Some(connector) => screen_bar.apply_here(connector, &w.dir),
                None => screen_bar.apply_everywhere(),
            };
            if let Err(e) = written {
                bar.label.set_label(&e);
            }
            b.set_sensitive(false);
            bar.label.set_label(&trf("Lancement de « {0} »…", &[&w.title]));
            let b = b.clone();
            let bar = bar.clone();
            let screen_bar = screen_bar.clone();
            glib::spawn_future_local(async move {
                let dir = w.dir.clone();
                let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err(tr("le lanceur a planté")));
                b.set_sensitive(true);
                screen_bar.refresh();
                match res {
                    Ok(_) => {
                        set_playing(&bar, Some(&w.title));
                        ask_framing_later(&screen_bar, target.clone(), w.clone());
                        follow_accent(&bar, &w);
                    }
                    Err(e) => bar.label.set_label(&failed(&trf("« {0} » n'a pas pu démarrer", &[&w.title]), &e)),
                }
            });
        });
    }
    {
        let bar = bar.clone();
        bar.restart.clone().connect_clicked(move |b| {
            let Some(dir) = launch::playing() else { return };
            b.set_sensitive(false);
            let (b, bar) = (b.clone(), bar.clone());
            bar.label.set_label(&tr("Relance du fond…"));
            glib::spawn_future_local(async move {
                let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err(tr("le lanceur a planté")));
                b.set_sensitive(true);
                bar.label.set_label(&res.map_or_else(|e| failed(&tr("Le fond n'a pas pu redémarrer"), &e), |_| tr("Fond relancé.")));
            });
        });
    }
    {
        let bar = bar.clone();
        bar.stop.clone().connect_clicked(move |b| {
            b.set_sensitive(false);
            let bar = bar.clone();
            glib::spawn_future_local(async move {
                let _ = gio::spawn_blocking(launch::stop).await;
                accent::paint_app();
                set_playing(&bar, None);
            });
        });
    }
    {
        let reload = reload.clone();
        refresh.connect_clicked(move |_| reload());
    }
    {
        // The cards of the wallpapers on their way: added at the click, updated as they come,
        // replaced by the real card (the library is read again) once on the disk.
        let cards: Rc<RefCell<Vec<ComingCard>>> = Rc::default();
        let sync = {
            let (coming, cards, ui, stack) = (coming.clone(), cards.clone(), ui.clone(), stack.clone());
            move || {
                let items = downloads::items();
                // Setting the stack below calls this again (its notify): that call has nothing
                // to add and must not borrow the cards a second time.
                let Ok(mut cards) = cards.try_borrow_mut() else { return };
                cards.retain(|(id, child, _, _)| {
                    let keep = items.iter().any(|it| &it.id == id);
                    if !keep {
                        coming.remove(child);
                    }
                    keep
                });
                for it in &items {
                    if !cards.iter().any(|(id, ..)| id == &it.id) {
                        let (widget, badge, retry) = coming_card(it);
                        coming.append(&widget);
                        let Some(child) = widget.parent().and_downcast::<gtk::FlowBoxChild>() else { continue };
                        cards.push((it.id.clone(), child, badge, retry));
                    }
                }
                for (id, _, badge, retry) in cards.iter() {
                    let p = items.iter().find(|it| &it.id == id).map(|it| it.progress.clone());
                    badge.show(p.as_ref());
                    retry.set_visible(matches!(p, Some(downloads::Progress::Failed(_))));
                }
                drop(cards);
                let library_view = matches!(ui.borrow().view, View::Library | View::New);
                coming.set_visible(library_view && !items.is_empty());
                if library_view && !items.is_empty() {
                    stack.set_visible_child_name("grid");
                }
            }
        };
        let sync = Rc::new(sync);
        let s2 = sync.clone();
        downloads::watch(move || s2());
        // A wallpaper that has come: the library is read again, its real card appears.
        let reload = reload.clone();
        downloads::on_arrival(move |_| reload());
        // One asked with « Télécharger et essayer »: put on the desktop, then the question.
        let trials: Rc<RefCell<Trials>> = Rc::default();
        let (shelf, screen_bar) = (shelf.clone(), screen_bar.clone());
        downloads::on_arrival(move |id| {
            if downloads::take_trial(id) {
                trials.borrow_mut().waiting.push_back(id.to_owned());
                try_next(trials.clone(), shelf.clone(), screen_bar.clone());
            }
        });
        // The view changed (a collection, the test base): the row follows.
        let s3 = sync.clone();
        stack.connect_visible_child_name_notify(move |_| s3());
    }
    let refresh_workshop = {
        // The Workshop page: what is picked there is downloaded by the subscriptions window.
        let changed: browse::Changed = {
            let (ui, reload) = (ui.clone(), reload.clone());
            Rc::new(move |subscribed_now| {
                ui.borrow_mut().changes.extend(subscribed_now.iter().map(|id| (id.clone(), true)));
                reload();
            })
        };
        let manage: browse::Manage = {
            let changed = changed.clone();
            Rc::new(move |over, ids| {
                let changed = changed.clone();
                workshop::open(over, ids, move |subscribed_now| changed(subscribed_now));
            })
        };
        let (workshop, refresh) = browse::page(browse::Hooks { changed, manage });
        pages.add_named(&workshop, Some("workshop"));
        refresh
    };
    {
        // The shortcuts: built again each time the tab is shown (screens plugged in meanwhile,
        // collections made in the library).
        let say: hotkeys_page::Say = {
            let bar = bar.clone();
            Rc::new(move |text: String| bar.label.set_label(&text))
        };
        let rotation = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14)
            .margin_top(16).margin_bottom(16).margin_start(16).margin_end(16).build();
        pages.add_named(&rotation, Some("rotation"));
        let (page, rebuild) = hotkeys_page::page(say.clone());
        pages.add_named(&page, Some("hotkeys"));
        let journal = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
            .margin_top(16).margin_bottom(16).margin_start(16).margin_end(16).build();
        pages.add_named(&journal, Some("journal"));
        tabs.connect_active_name_notify(move |tabs| {
            if tabs.active_name().as_deref() == Some("rotation") {
                rotation_page::build(&rotation, say.clone());
            }
            if tabs.active_name().as_deref() == Some("journal") {
                journal_page::build(&journal, say.clone());
            }
            if tabs.active_name().as_deref() == Some("hotkeys") {
                rebuild();
            }
        });
    }
    {
        let bar = bar.clone();
        let reload = reload.clone();
        let (tabs, screen_bar) = (tabs.clone(), screen_bar.clone());
        prefs.connect_clicked(move |b| {
            let bar = bar.clone();
            let reload = reload.clone();
            let warning = warning.clone();
            let (tabs, screen_bar, refresh_workshop) = (tabs.clone(), screen_bar.clone(), refresh_workshop.clone());
            settings::open(b, move |what| {
                refresh_warning(&warning);
                if what.library {
                    reload();
                    downloads::content_changed();
                    refresh_workshop();
                    screen_bar.refresh();
                    if matches!(tabs.active_name().as_deref(), Some("rotation" | "hotkeys" | "journal")) {
                        tabs.notify("active-name");
                    }
                    if settings::Content::load().safe {
                        let playing = launch::playing();
                        set_playing(&bar, playing.as_ref().map(|_| tr("Fond en cours")).as_deref());
                    }
                }
                if !what.playback {
                    return;
                }
                // New playback settings take effect by restarting the wallpaper playing now (with no gap).
                let Some(dir) = launch::playing() else { return };
                bar.label.set_label(&tr("Réglages appliqués : relance du fond…"));
                let bar = bar.clone();
                glib::spawn_future_local(async move {
                    let res = gio::spawn_blocking(move || launch::relaunch(&dir)).await.unwrap_or_else(|_| Err(tr("le lanceur a planté")));
                    bar.label.set_label(&res.map_or_else(|e| failed(&tr("Le fond n'a pas pu redémarrer"), &e), |_| tr("Réglages appliqués.")));
                });
            });
        });
    }
    {
        // Shown once, the first time Wallora is started: what is ready on this system and what is
        // left, most important first. Afterwards each step is in the settings.
        let mut cfg = settings::load();
        let seen = cfg.get("steamsetupseen").and_then(|v| v.as_bool()).unwrap_or(false);
        if !seen {
            cfg.insert("steamsetupseen".into(), true.into());
            settings::save(&cfg);
        }
        if !seen {
            let (pages2, tabs2) = (pages.clone(), tabs.clone());
            let leave = move || {
                pages2.set_visible_child_name("library");
                tabs2.set_visible(true);
            };
            pages.add_named(&onboarding::page(leave), Some("welcome"));
            pages.set_visible_child_name("welcome");
            tabs.set_visible(false);
            toggle.set_visible(false);
            refresh.set_visible(false);
            let (toggle, refresh) = (toggle.clone(), refresh.clone());
            pages.connect_visible_child_name_notify(move |pages| {
                let library = pages.visible_child_name().is_some_and(|n| n == "library");
                toggle.set_visible(library);
                refresh.set_visible(library);
            });
        }
    }
    {
        // The star of a card and the one of the details panel: saved, the other one follows, and
        // a wallpaper unstarred in « Favoris » leaves it.
        let (ui2, stars, busy, fav, update_menu, reload) = (ui.clone(), stars.clone(), fav_busy.clone(), inspector.fav.clone(), update_menu.clone(), reload.clone());
        let set_star: StarFn = Rc::new(move |id: &str, on: bool| {
            let ui = &ui2;
            favorites::set(id, on);
            busy.set(true);
            for b in stars.borrow().get(id).into_iter().flatten() {
                b.set_active(on);
            }
            let shown = { let ui = ui.borrow(); ui.selected.and_then(|i| ui.library.get(i)).map(|w| w.id.clone()) };
            if shown.as_deref() == Some(id) {
                fav.set_active(on);
            }
            busy.set(false);
            if !on && ui.borrow().view == View::Favorites {
                let reload = reload.clone();
                glib::idle_add_local_once(move || reload());
            } else {
                update_menu();
            }
        });
        *on_star.borrow_mut() = Some(set_star.clone());
        let (ui, busy) = (ui.clone(), fav_busy.clone());
        inspector.fav.connect_toggled(move |b| {
            star_icon(b);
            if busy.get() {
                return;
            }
            let shown = { let ui = ui.borrow(); ui.selected.and_then(|i| ui.library.get(i)).map(|w| w.id.clone()) };
            if let Some(id) = shown {
                set_star(&id, b.is_active());
            }
        });
    }
    {
        // « Il y a un souci » : ticked or unticked for the wallpaper shown (its folder name is its id).
        let (folder, busy) = (inspector.folder.clone(), inspector.bug_busy.clone());
        let reload = reload.clone();
        inspector.bug.connect_toggled(move |b| {
            if busy.get() {
                return;
            }
            if let Some(id) = Path::new(folder.text().as_str()).file_name() {
                bugs::set(&id.to_string_lossy(), b.is_active());
            }
            // Ticked, it leaves every other view for « À signaler »; unticked, it leaves « À signaler »
            // for where it was. Once this signal is over: the reload rebuilds the panel holding this box.
            let reload = reload.clone();
            glib::idle_add_local_once(move || reload());
        });
    }
    {
        // « Signaler un problème » : the report page takes the place of the library until « Bibliothèque ».
        let chrome = [tabs.clone().upcast::<gtk::Widget>(), toggle.clone().upcast(), refresh.clone().upcast()];
        let (pages2, chrome2) = (pages.clone(), chrome.clone());
        let (widget, report) = report::page(move || {
            pages2.set_visible_child_name("library");
            chrome2.iter().for_each(|w| w.set_visible(true));
        });
        pages.add_named(&widget, Some("report"));
        let (title, folder, pages3, chrome3, report3) = (inspector.title.clone(), inspector.folder.clone(), pages.clone(), chrome.clone(), report.clone());
        inspector.copy.connect_clicked(move |_| {
            report3.show(&[(PathBuf::from(folder.text().as_str()), title.text().to_string())]);
            pages3.set_visible_child_name("report");
            chrome3.iter().for_each(|w| w.set_visible(false));
        });
        let listed = listed.clone();
        report_all.connect_clicked(move |_| {
            report.show(&listed.borrow());
            pages.set_visible_child_name("report");
            chrome.iter().for_each(|w| w.set_visible(false));
        });
    }
    {
        // Subscribe to, or unsubscribe from, the wallpaper shown (unsubscribing asks first).
        let (ui, bar, inspector) = (ui.clone(), bar.clone(), inspector.clone());
        inspector.steam_button.clone().connect_clicked(move |button| {
            let Some(w) = ui.borrow().selected.and_then(|i| ui.borrow().library.get(i).cloned()) else { return };
            let Some(subscribed) = subscription(&ui.borrow(), &w) else { return };
            let (ui, bar, inspector) = (ui.clone(), bar.clone(), inspector.clone());
            if !subscribed {
                change_subscription(ui, bar, inspector, w, true);
                return;
            }
            ask_unsubscribe(ui, bar, inspector, w, button);
        });
    }
    {
        let (shelf, busy) = (shelf.clone(), menu_busy.clone());
        which.connect_selected_notify(move |d| {
            if busy.get() {
                return;
            }
            let Some(view) = shelf.ui.borrow().menu.get(d.selected() as usize).cloned() else { return };
            // Acted on once this signal is over: the menu must not be touched (moved back, or its
            // list replaced) while it is itself telling of its change — that never ends.
            let shelf = shelf.clone();
            glib::idle_add_local_once(move || {
                if view != View::New {
                    shelf.ui.borrow_mut().view = view;
                    (shelf.reload)();
                    return;
                }
                // "Nouvelle collection…" is an action: the menu goes back to where it was, and
                // the grid moves only when the collection exists.
                (shelf.update_menu)();
                let shelf2 = shelf.clone();
                ask_name(&shelf.window, &tr("Nouvelle collection"), "", move |name| match new_collection(&name, Vec::new()) {
                    Ok(name) => {
                        shelf2.ui.borrow_mut().view = View::Collection(name);
                        (shelf2.reload)();
                    }
                    Err(e) => shelf2.bar.label.set_label(&e.message()),
                });
            });
        });
    }
    {
        let shelf = shelf.clone();
        rename.connect_clicked(move |_| {
            let View::Collection(old) = shelf.ui.borrow().view.clone() else { return };
            let shelf = shelf.clone();
            ask_name(&shelf.window.clone(), &tr("Renommer la collection"), &collections::display_name(&old), move |name| {
                let mut all = collections::load();
                match collections::rename(&mut all, &old, &name) {
                    Ok(name) => {
                        collections::save(&all);
                        shelf.ui.borrow_mut().view = View::Collection(name);
                        (shelf.update_menu)();
                    }
                    Err(e) => shelf.bar.label.set_label(&e.message()),
                }
            });
        });
    }
    {
        let shelf = shelf.clone();
        delete.connect_clicked(move |_| {
            let View::Collection(name) = shelf.ui.borrow().view.clone() else { return };
            let dialog = adw::AlertDialog::new(Some(&trf("Supprimer la collection « {0} » ?", &[&collections::display_name(&name)])), Some(&tr("Les fonds restent sur ton disque et dans ta bibliothèque.")));
            let (cancel, delete) = (tr("Annuler"), tr("Supprimer"));
            dialog.add_responses(&[("cancel", cancel.as_str()), ("delete", delete.as_str())]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let shelf2 = shelf.clone();
            dialog.connect_response(None, move |_, response| {
                if response != "delete" {
                    return;
                }
                let mut all = collections::load();
                collections::remove(&mut all, &name);
                collections::save(&all);
                shelf2.ui.borrow_mut().view = View::Library;
                shelf2.bar.label.set_label(&trf("Collection « {0} » supprimée.", &[&collections::display_name(&name)]));
                (shelf2.reload)();
            });
            dialog.present(Some(&shelf.window));
        });
    }
    if let Some(popover) = inspector.shelf.popover() {
        // The "Collections" button of the details panel: filled each time it opens.
        let (shelf, boxed) = (shelf.clone(), inspector.shelf_box.clone());
        popover.connect_show(move |popover| {
            let w = shelf.ui.borrow().selected.and_then(|i| shelf.ui.borrow().library.get(i).cloned());
            fill_shelves(&boxed, popover, w.as_ref(), &shelf);
        });
    }
    {
        // Right click on a card: the same list, where the pointer is.
        let boxed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let menu = gtk::Popover::builder().child(&boxed).has_arrow(false).halign(gtk::Align::Start).build();
        // On the scrolling area, not on the grid: emptying the grid removes each of its children
        // in turn, and would never be done with one that is not a card.
        menu.set_parent(&scroller);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        {
            let (shelf, flow, menu, scroller, apply) = (shelf.clone(), flow.clone(), menu.clone(), scroller.clone(), inspector.apply.clone());
            click.connect_pressed(move |gesture, _, x, y| {
                let Some(child) = flow.child_at_pos(x as i32, y as i32) else { return };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                flow.select_child(&child);
                let Some(w) = shelf.ui.borrow().library.get(child.index() as usize).cloned() else { return };
                fill_card_menu(&boxed, &menu, &w, &shelf, &apply);
                let at = flow.compute_point(&scroller, &gtk::graphene::Point::new(x as f32, y as f32)).unwrap_or_else(|| gtk::graphene::Point::new(0.0, 0.0));
                menu.set_pointing_to(Some(&gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1)));
                menu.popup();
            });
        }
        flow.add_controller(click);
        // A popover put on a widget by hand has to be taken off by hand.
        window.connect_close_request(move |_| {
            menu.unparent();
            glib::Propagation::Proceed
        });
    }

    // Initial state: the library and what is playing.
    reload();
    let playing = launch::playing();
    let title_playing = playing.as_ref().map(|p| {
        if !settings::Content::load().allows_path(p) { return tr("Fond en cours"); }
        let listed = ui.borrow().library.iter().find(|w| same_dir(&w.dir, p)).map(|w| w.title.clone());
        listed
            .or_else(|| wallora_library::read_wallpaper(p, Source::Local).map(|w| w.title))
            .unwrap_or_else(|| p.display().to_string())
    });
    set_playing(&bar, title_playing.as_deref());

    window.present();

}

/// Whether the Steam account is subscribed to `w`; `None` when `w` is not a Workshop wallpaper
/// (its folder name is not a Workshop number).
fn subscription(ui: &Ui, w: &Wallpaper) -> Option<bool> {
    (!w.id.is_empty() && w.id.bytes().all(|b| b.is_ascii_digit())).then(|| ui.subscribed.contains(&w.id))
}

/// The Steam line of the details panel.
fn show_steam(i: &Inspector, subscribed: Option<bool>) {
    i.steam.set_visible(subscribed.is_some());
    i.steam_button.set_sensitive(true);
    match subscribed {
        Some(true) => {
            i.steam_state.set_label(&tr("Steam : abonné"));
            i.steam_button.set_label(&tr("Se désabonner"));
        }
        _ => {
            i.steam_state.set_label(&tr("Steam : pas abonné"));
            i.steam_button.set_label(&tr("S'abonner"));
        }
    }
}

/// What the bottom bar says after Steam answered a subscription change.
fn subscription_outcome(title: &str, subscribe: bool, result: &Result<String, steam::Failure>) -> (bool, String) {
    let output = match result {
        Ok(output) | Err(steam::Failure::Partial(output)) => output,
        Err(failure) => return (false, failure.message()),
    };
    let (done, failed) = wallora_library::steam::parse_changes(output);
    match (done.is_empty(), failed.first(), subscribe) {
        (false, _, true) => (true, trf("Abonné à « {0} » sur Steam.", &[title])),
        (false, _, false) => (true, trf("Désabonné de « {0} » sur Steam.", &[title])),
        (true, Some((_, why)), _) => (false, trf("Steam a refusé pour « {0} » : {1}", &[title, why])),
        (true, None, _) => (false, trf("Steam n'a rien répondu pour « {0} ».", &[title])),
    }
}

/// Asks, then unsubscribes from `w` on Steam.
fn ask_unsubscribe(ui: Rc<RefCell<Ui>>, bar: Bar, inspector: Inspector, w: Wallpaper, parent: &impl IsA<gtk::Widget>) {
    let body = if w.source == Source::Steam {
        tr("Steam supprimera ce fond de ton disque.")
    } else {
        tr("Le fond reste sur ton disque : il n'est pas dans le dossier de Steam.")
    };
    let dialog = adw::AlertDialog::new(Some(&trf("Se désabonner de « {0} » ?", &[&w.title])), Some(&body));
    let (cancel, leave) = (tr("Annuler"), tr("Se désabonner"));
    dialog.add_responses(&[("cancel", cancel.as_str()), ("leave", leave.as_str())]);
    dialog.set_response_appearance("leave", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(None, move |_, response| {
        if response == "leave" {
            change_subscription(ui.clone(), bar.clone(), inspector.clone(), w.clone(), false);
        }
    });
    dialog.present(Some(parent));
}

/// Asks Steam to subscribe to (or unsubscribe from) `w`, then shows the outcome.
fn change_subscription(ui: Rc<RefCell<Ui>>, bar: Bar, inspector: Inspector, w: Wallpaper, subscribe: bool) {
    inspector.steam_button.set_sensitive(false);
    bar.label.set_label(&if subscribe { tr("Abonnement sur Steam…") } else { tr("Désabonnement sur Steam…") });
    glib::spawn_future_local(async move {
        let args = vec![if subscribe { "subscribe" } else { "unsubscribe" }.to_owned(), w.id.clone()];
        let result = gio::spawn_blocking(move || steam::helper(&args)).await.unwrap_or_else(|_| Err(steam::Failure::Other(tr("arrêt inattendu"))));
        let (changed, text) = subscription_outcome(&w.title, subscribe, &result);
        if changed {
            let mut ui = ui.borrow_mut();
            ui.changes.insert(w.id.clone(), subscribe);
            if subscribe {
                ui.subscribed.insert(w.id.clone());
            } else {
                ui.subscribed.remove(&w.id);
            }
        }
        bar.label.set_label(&text);
        // The panel may show another wallpaper by now: only the one asked about is updated.
        let ui = ui.borrow();
        if ui.selected.and_then(|i| ui.library.get(i)).is_some_and(|shown| shown.id == w.id) {
            show_steam(&inspector, subscription(&ui, &w));
        } else {
            inspector.steam_button.set_sensitive(true);
        }
    });
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().is_some_and(|a| b.canonicalize().ok().is_some_and(|b| a == b))
}

fn set_playing(bar: &Bar, title: Option<&str>) {
    match title {
        Some(t) => {
            bar.label.set_markup(&trf("Lecture en cours : <b>{0}</b>", &[&glib::markup_escape_text(t)]));
            bar.stop.set_sensitive(true);
            bar.restart.set_sensitive(true);
        }
        None => {
            bar.label.set_label(&tr("Aucun fond animé en cours"));
            bar.stop.set_sensitive(false);
            bar.restart.set_sensitive(false);
        }
    }
}

fn source_label(s: Source) -> String {
    match s {
        Source::Steam => tr("Steam"),
        Source::Wallora => tr("Wallora"),
        Source::Local => tr("Local"),
        Source::Test => tr("Base de test"),
    }
}

fn texture_of(picture: image::RgbaImage) -> gdk::Texture {
    let (w, h) = picture.dimensions();
    let bytes = glib::Bytes::from_owned(picture.into_raw());
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast()
}

/// A blurred copy of a preview: shrunk to `BLUR_SIZE` pixels then smoothed, so that nothing of the
/// picture can be made out once GTK stretches it back over the card. The sharp picture never
/// reaches the screen.
fn blurred(tex: &gdk::Texture) -> Option<gdk::Texture> {
    let (w, h) = (u32::try_from(tex.width()).ok()?, u32::try_from(tex.height()).ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    let mut data = vec![0u8; w as usize * h as usize * 4];
    tex.download(&mut data, w as usize * 4);
    // Blue, green, red, alpha, colours already multiplied by alpha: the order of the channels does
    // not matter to a blur, and the result goes back to GTK in the same format.
    let sharp = image::RgbaImage::from_raw(w, h, data)?;
    let (sw, sh) = if w >= h { (BLUR_SIZE, (BLUR_SIZE * h / w).max(1)) } else { ((BLUR_SIZE * w / h).max(1), BLUR_SIZE) };
    let soft = image::imageops::blur(&image::imageops::thumbnail(&sharp, sw, sh), 3.5);
    let bytes = glib::Bytes::from_owned(soft.into_raw());
    Some(gdk::MemoryTexture::new(sw as i32, sh as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, sw as usize * 4).upcast())
}

/// Loads a preview off the main thread into `picture`; `blur`: a blurred copy of it (and nothing at
/// all if that copy cannot be made).
/// `card`: for a card of the grid, the picture is kept at twice the card's size (enough for a
/// scaled screen); the details panel keeps the larger copy.
fn load_preview(picture: &gtk::Picture, path: Option<PathBuf>, blur: bool, card: bool) {
    // Discard a pending preview when its card leaves the library or the selection changes.
    if !card { INSPECTOR_PREVIEW.set(INSPECTOR_PREVIEW.get().wrapping_add(1)); }
    let turn = INSPECTOR_PREVIEW.get();
    picture.set_paintable(None::<&gdk::Paintable>);
    let Some(path) = path else { return };
    let picture = picture.downgrade();
    glib::spawn_future_local(async move {
        let p = path.clone();
        let tex = gio::spawn_blocking(move || {
            // Shrunk once and kept on disk (see `thumbs`); a format it cannot read goes to GTK.
            let small = |i| if card { thumbs::covering(i, 2 * CARD_W as u32, 2 * CARD_H as u32) } else { i };
            let tex = thumbs::load(&p).map(small).map(texture_of).or_else(|| gdk::Texture::from_filename(&p).ok())?;
            if blur { blurred(&tex) } else { Some(tex) }
        })
        .await
        .ok()
        .flatten();
        if !card && turn != INSPECTOR_PREVIEW.get() { return; }
        if let (Some(picture), Some(tex)) = (picture.upgrade(), tex) {
            picture.set_paintable(Some(&tex));
        }
    });
}

thread_local! {
    static INSPECTOR_PREVIEW: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The line under a title: kind, where it comes from, and its rating when it is not for everyone.
fn meta_line(w: &Wallpaper) -> String {
    let mut meta = format!("{} · {}", tr(w.kind.label()), source_label(w.source));
    if w.is_mature() {
        meta.push_str(&format!(" · {}", tr(w.rating.label())));
    }
    meta
}

/// A wallpaper's card in the grid; `blur`: with a blurred preview.
/// What a star does when it is ticked or unticked: the wallpaper id, and starred or not.
type StarFn = Rc<dyn Fn(&str, bool)>;

/// The star's picture follows whether it is ticked.
fn star_icon(b: &gtk::ToggleButton) {
    b.set_icon_name(if b.is_active() { "starred-symbolic" } else { "non-starred-symbolic" });
}

/// A star to tick: the wallpaper is one of the favourites.
fn star_button(starred: bool) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::builder().active(starred).tooltip_text(tr("Favori")).css_classes(["flat", "circular", "wallora-star"]).valign(gtk::Align::Center).build();
    star_icon(&b);
    b
}

fn card(w: &Wallpaper, blur: bool, starred: bool) -> (gtk::Widget, gtk::ToggleButton) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .width_request(CARD_W)
        .height_request(CARD_H)
        .css_classes(["wallora-thumb"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    load_preview(&picture, w.preview.clone(), blur, true);
    let title = gtk::Label::builder()
        .label(&w.title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(1)
        .hexpand(true)
        .css_classes(["wallora-card-title"])
        .tooltip_text(&w.title)
        .build();
    let meta = gtk::Label::builder()
        .label(meta_line(w))
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let star = star_button(starred);
    let head = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(2).build();
    head.append(&title);
    head.append(&star);
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["wallora-card"]).build();
    b.append(&picture);
    b.append(&head);
    b.append(&meta);
    if !w.kind.supported() {
        b.set_opacity(0.55);
    }
    // Fixed card width: without the clamp, the preview's own size makes the grid two columns wide.
    (adw::Clamp::builder().maximum_size(CARD_W + 12).tightening_threshold(CARD_W + 12).child(&b).build().upcast(), star)
}

/// A card of the « on their way » row: the wallpaper id, its place in the row, its progress and
/// its « try again » button.
type ComingCard = (String, gtk::FlowBoxChild, downloads::Badge, gtk::Button);

/// The card of a wallpaper being downloaded: its Workshop preview with the progress over it,
/// its title, and buttons to stop or try again.
fn coming_card(it: &downloads::Item) -> (gtk::Widget, downloads::Badge, gtk::Button) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .width_request(CARD_W)
        .height_request(CARD_H)
        .css_classes(["wallora-thumb"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    if let Some(p) = &it.preview {
        let file = gio::File::for_path(p);
        // A GIF preview: its first picture.
        if let Ok(tex) = gdk::Texture::from_file(&file) {
            picture.set_paintable(Some(&tex));
        } else if let Some(tex) = thumbs::decode(p).map(texture_of) {
            picture.set_paintable(Some(&tex));
        }
    }
    let badge = downloads::Badge::new();
    badge.show(Some(&it.progress));
    let over = downloads::over(&picture, &badge);
    let title = gtk::Label::builder().label(&it.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).css_classes(["wallora-card-title"]).tooltip_text(&it.title).build();
    let retry = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text(tr("Réessayer")).css_classes(["flat", "circular"]).valign(gtk::Align::Center).visible(false).build();
    let cancel = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(tr("Annuler le téléchargement")).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
    {
        let (id, title, preview) = (it.id.clone(), it.title.clone(), it.preview.clone());
        let rating = it.rating;
        retry.connect_clicked(move |_| downloads::get(&id, &title, preview.clone(), rating));
    }
    {
        let id = it.id.clone();
        cancel.connect_clicked(move |_| downloads::cancel(&id));
    }
    let head = gtk::Box::builder().spacing(2).build();
    head.append(&title);
    head.append(&retry);
    head.append(&cancel);
    let meta = gtk::Label::builder().label(tr("Workshop · téléchargement")).xalign(0.0).css_classes(["dim-label", "caption"]).build();
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["wallora-card"]).build();
    b.append(&over);
    b.append(&head);
    b.append(&meta);
    (adw::Clamp::builder().maximum_size(CARD_W + 12).tightening_threshold(CARD_W + 12).child(&b).build().upcast(), badge, retry)
}

fn inspector() -> Inspector {
    let shelf_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    Inspector {
        shelf: gtk::MenuButton::builder()
            .label(tr("Collections"))
            .tooltip_text(tr("Ranger ce fond dans tes collections"))
            .css_classes(["flat", "wallora-inline"])
            .halign(gtk::Align::Start)
            .popover(&gtk::Popover::builder().child(&shelf_box).build())
            .build(),
        shelf_box,
        bug: gtk::CheckButton::builder().label(tr("Il y a un souci")).tooltip_text(tr("Ce fond s'affiche mal : il est rangé dans « À signaler », en haut de la bibliothèque")).build(),
        bug_busy: Rc::default(),
        fav: star_button(false),
        fav_busy: Rc::default(),
        picture: gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .height_request(200)
            .css_classes(["wallora-inspector-thumb"])
            .overflow(gtk::Overflow::Hidden)
            .build(),
        title: gtk::Label::builder().xalign(0.0).wrap(true).selectable(true).css_classes(["title-3"]).build(),
        meta: gtk::Label::builder().xalign(0.0).selectable(true).css_classes(["dim-label"]).build(),
        tags: gtk::Label::builder().xalign(0.0).wrap(true).selectable(true).css_classes(["caption"]).build(),
        copy: gtk::Button::builder()
            .label(tr("Signaler un problème"))
            .tooltip_text(tr("Le rapport de diagnostic de ce fond, à relire puis copier dans ton signalement"))
            .css_classes(["flat"])
            .halign(gtk::Align::Start)
            .build(),
        folder: gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Char)
            .selectable(true)
            .css_classes(["caption", "dim-label"])
            .build(),
        apply: gtk::Button::builder().label(tr("Appliquer")).css_classes(["suggested-action", "pill"]).build(),
        vertical: gtk::Button::builder().label(tr("Cadrage vertical…")).visible(false).build(),
        note: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build(),
        steam: gtk::Box::builder().spacing(8).visible(false).build(),
        steam_state: gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["caption"]).build(),
        steam_button: gtk::Button::builder().css_classes(["flat"]).build(),
        props: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build(),
    }
}

fn inspector_box(i: &Inspector) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    b.append(&i.picture);
    let head = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(6).build();
    i.title.set_hexpand(true);
    head.append(&i.title);
    head.append(&i.fav);
    b.append(&head);
    b.append(&i.copy);
    b.append(&i.meta);
    b.append(&i.tags);
    b.append(&i.apply);
    b.append(&i.vertical);
    b.append(&i.note);
    i.steam.append(&i.steam_state);
    i.steam.append(&i.steam_button);
    b.append(&i.steam);
    b.append(&i.shelf);
    b.append(&i.bug);
    b.append(&i.props);
    b.append(&i.folder);
    b
}

/// Empties the details panel (nothing is selected: the library is empty).
fn clear(i: &Inspector) {
    load_preview(&i.picture, None, false, false);
    for label in [&i.title, &i.meta, &i.tags, &i.folder, &i.note] {
        label.set_label("");
    }
    i.apply.set_sensitive(false);
    i.vertical.set_visible(false);
    i.steam.set_visible(false);
    i.shelf.set_sensitive(false);
    i.fav.set_sensitive(false);
    while let Some(c) = i.props.first_child() {
        i.props.remove(&c);
    }
}

fn show(i: &Inspector, w: &Wallpaper, blur: bool) {
    load_preview(&i.picture, w.preview.clone(), blur, false);
    i.title.set_label(&w.title);
    i.meta.set_label(&meta_line(w));
    i.tags.set_label(&w.tags.join(" · "));
    i.tags.set_visible(!w.tags.is_empty());
    i.folder.set_label(&w.dir.display().to_string());
    i.bug_busy.set(true);
    i.bug.set_active(bugs::load().contains(&w.id));
    i.bug_busy.set(false);
    i.fav_busy.set(true);
    i.fav.set_active(favorites::load().contains(&w.id));
    i.fav_busy.set(false);
    i.fav.set_sensitive(true);
    let ok = w.kind.supported();
    i.shelf.set_sensitive(true);
    i.apply.set_sensitive(ok);
    i.vertical.set_visible(false);
    i.note.set_visible(false);
    // Inspect the selected scene or video off the UI thread. A slow result must not
    // change the actions for a different selection.
    let (panel, selected) = (i.clone(), w.clone());
    glib::spawn_future_local(async move {
        let dir = selected.dir.clone();
        let Ok((reason, horizontal)) = gio::spawn_blocking(move || wallora_library::inspect(&selected)).await else { return };
        if panel.folder.text().as_str() == dir.to_string_lossy() {
            panel.note.set_label(&reason.map(tr).unwrap_or_default());
            panel.note.set_visible(reason.is_some());
            panel.vertical.set_visible(horizontal);
        }
    });
    props::fill(&i.props, w, blur && w.is_mature());
}

#[cfg(test)]
mod tests {
    use super::*;
    use wallora_library::{Kind, Rating};

    fn wallpaper(id: &str, rating: Rating) -> Wallpaper {
        Wallpaper { id: id.into(), dir: PathBuf::from(id), title: format!("Fond {id}"), kind: Kind::Scene, preview: None, tags: vec!["Anime".into()], rating, source: Source::Steam }
    }

    #[test]
    fn mature_wallpapers_are_left_out_unless_asked_for() {
        let all = || vec![wallpaper("1", Rating::Everyone), wallpaper("2", Rating::Questionable), wallpaper("3", Rating::Mature)];
        let hide_all = settings::Content::default();
        let (shown, hidden) = visible(all(), &hide_all);
        assert_eq!(shown.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["1"]);
        assert_eq!(hidden, 2);
        let (shown, hidden) = visible(all(), &settings::Content { excluded: Default::default(), safe: false, show_sensitive: true, show_mature: true, blur_mature: false });
        assert_eq!((shown.len(), hidden), (3, 0));
        // Only mature ones hidden: « Sensible » is listed, and only the mature one is counted out.
        let (shown, hidden) = visible(all(), &settings::Content { show_sensitive: true, ..hide_all });
        assert_eq!((shown.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), hidden), (vec!["1", "2"], 1));
    }

    #[test]
    fn safe_library_filters_before_search_and_never_counts_exclusions() {
        let all = || vec![wallpaper("1", Rating::Everyone), wallpaper("2", Rating::Questionable), wallpaper("3", Rating::Mature), wallpaper("4", Rating::Everyone)];
        let mut content = settings::Content { safe: true, show_sensitive: true, show_mature: true, blur_mature: true, excluded: ["4".into()].into() };
        let (shown, hidden) = visible(all(), &content);
        assert_eq!((shown.len(), hidden), (1, 0));
        assert!(!shown.iter().any(|w| matches(w, "4") || matches(w, "2")));
        assert!(!content.blurs());
        i18n::both_languages(|| {
            assert!(settings::neutral(&meta_line(&shown[0])));
            assert!(settings::neutral(&library_count(1, 1)));
            assert!(settings::neutral(&library_count(0, 1)));
            assert!(settings::neutral(&library_count(0, 0)));
        });
        content.safe = false;
        assert_eq!(visible(all(), &content).0.len(), 4);
        assert!(content.blurs());
    }

    #[test]
    fn rating_is_named_only_when_not_for_everyone() {
        assert_eq!(meta_line(&wallpaper("1", Rating::Everyone)), "Scène · Steam");
        assert_eq!(meta_line(&wallpaper("3", Rating::Mature)), "Scène · Steam · Mature");
    }

    #[test]
    fn only_wallora_downloads_can_be_deleted() {
        let root = std::env::temp_dir().join(format!("wallora-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("downloads/123")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere/123")).unwrap();
        std::fs::create_dir_all(root.join("downloads/deep/456")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere/123"), root.join("downloads/789")).unwrap();
        let downloads = root.join("downloads");
        let at = |dir: &str, id: &str, source: Source| {
            let mut w = wallpaper(id, Rating::Everyone);
            w.dir = root.join(dir);
            w.source = source;
            w
        };
        assert_eq!(deletable_in(&downloads, &at("downloads/123", "123", Source::Wallora)), Some(root.join("downloads/123")));
        // Not Wallora's own download, another folder, a deeper one, a link, a missing one, a name that is not the id.
        assert_eq!(deletable_in(&downloads, &at("downloads/123", "123", Source::Steam)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads/123", "123", Source::Local)), None);
        assert_eq!(deletable_in(&downloads, &at("elsewhere/123", "123", Source::Wallora)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads/deep/456", "456", Source::Wallora)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads/789", "789", Source::Wallora)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads/999", "999", Source::Wallora)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads/123", "124", Source::Wallora)), None);
        assert_eq!(deletable_in(&downloads, &at("downloads", "downloads", Source::Wallora)), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_library_folder_of_a_wallpaper_can_be_deleted() {
        let root = std::env::temp_dir().join(format!("wallora-delete-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["steam/431960/123", "mine/Mon fond", "mine/empty", "elsewhere/real"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for d in ["steam/431960/123", "mine/Mon fond", "elsewhere/real"] {
            std::fs::write(root.join(d).join("project.json"), "{}").unwrap();
        }
        std::os::unix::fs::symlink(root.join("elsewhere/real"), root.join("mine/link")).unwrap();
        let at = |dir: &str, id: &str, source: Source| {
            let mut w = wallpaper(id, Rating::Everyone);
            w.dir = root.join(dir);
            w.source = source;
            w
        };
        // Steam's own folder (named by its number), a folder of the user's own, the test base.
        assert_eq!(deletable(&at("steam/431960/123", "123", Source::Steam)), Some(root.join("steam/431960/123")));
        assert_eq!(deletable(&at("mine/Mon fond", "Mon fond", Source::Local)), Some(root.join("mine/Mon fond")));
        assert_eq!(deletable(&at("mine/Mon fond", "Mon fond", Source::Test)), Some(root.join("mine/Mon fond")));
        // Not a wallpaper's folder, a link (deleting would reach elsewhere), a Steam folder not
        // named by its number, a missing one.
        assert_eq!(deletable(&at("mine/empty", "empty", Source::Local)), None);
        assert_eq!(deletable(&at("mine/link", "link", Source::Local)), None);
        assert_eq!(deletable(&at("steam/431960/123", "124", Source::Steam)), None);
        assert_eq!(deletable(&at("mine/gone", "gone", Source::Local)), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn library_menu() {
        let shelves = [collections::Collection { rotation: Default::default(), name: "Calme".into(), ids: vec!["1".into(), "2".into()] }];
        let entries = menu_entries(Some(200), 5, 3, &shelves, &HashSet::new());
        let labels: Vec<&str> = entries.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["Ma bibliothèque", "Favoris (5)", "Base de test (200)", "À signaler (3)", "Calme (2)", "Nouvelle collection…"]);
        // A hidden wallpaper is not counted.
        let entries = menu_entries(Some(200), 5, 3, &shelves, &HashSet::from(["2".to_owned()]));
        assert_eq!(entries[4].1, "Calme (1)");
        assert_eq!(entries[1].0, View::Favorites);
        assert_eq!(entries[4].0, View::Collection("Calme".into()));
        // No test base: its entry is gone, and creating a collection stays last.
        let entries = menu_entries(None, 0, 0, &[], &HashSet::new());
        assert_eq!(entries.iter().map(|(v, _)| v.clone()).collect::<Vec<_>>(), [View::Library, View::Favorites, View::Bugs, View::New]);
    }

    #[test]
    fn subscription_state_and_outcome() {
        let mut ui = Ui { library: Vec::new(), hidden_ids: HashSet::new(), undo_exclusion: None, test_shown: 0, blur: false, subscribed: ["42".to_string()].into(), changes: HashMap::new(), selected: None, search: String::new(), orientation: OrientationFilter::default(), view: View::Library, menu: Vec::new() };
        assert_eq!(subscription(&ui, &wallpaper("42", Rating::Everyone)), Some(true));
        assert_eq!(subscription(&ui, &wallpaper("43", Rating::Everyone)), Some(false));
        // A local folder that is not a Workshop number has no Steam line at all.
        assert_eq!(subscription(&ui, &wallpaper("mon-fond", Rating::Everyone)), None);
        ui.subscribed.clear();
        assert_eq!(subscription(&ui, &wallpaper("42", Rating::Everyone)), Some(false));

        assert_eq!(subscription_outcome("T", true, &Ok("ok 42\n".into())), (true, "Abonné à « T » sur Steam.".into()));
        assert_eq!(subscription_outcome("T", false, &Ok("ok 42\n".into())), (true, "Désabonné de « T » sur Steam.".into()));
        assert_eq!(subscription_outcome("T", true, &Err(steam::Failure::Partial("fail 42 access denied\n".into()))), (false, "Steam a refusé pour « T » : access denied".into()));
        let (changed, text) = subscription_outcome("T", true, &Err(steam::Failure::NoSteam));
        assert!(!changed && text.contains("lance Steam"), "{text}");
        assert!(!subscription_outcome("T", true, &Ok(String::new())).0);
    }

    #[test]
    fn orientation_uses_real_size_before_preview_and_combines_with_search() {
        let root = std::env::temp_dir().join(format!("wallora-shape-filter-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut w = wallpaper("42", Rating::Everyone);
        w.dir = root.clone();
        w.preview = Some(root.join("preview.png"));
        image::RgbImage::new(60, 30).save(w.preview.as_ref().unwrap()).unwrap();
        assert_eq!(orientation(&w), Some(Shape::Landscape));
        std::fs::write(root.join("scene.json"), r#"{"general":{"orthogonalprojection":{"width":600,"height":1200}}}"#).unwrap();
        assert_eq!(orientation(&w), Some(Shape::Portrait));
        let mut filter = OrientationFilter { selected: Some(Shape::Portrait), ..Default::default() };
        filter.cache.insert(root.clone(), orientation(&w));
        std::fs::write(root.join("scene.json"), r#"{"general":{"orthogonalprojection":{"width":600,"height":600}}}"#).unwrap();
        assert!(filter.accepts(&w, "42"));
        assert!(!filter.accepts(&w, "unrelated"));
        filter.cache.insert(root.clone(), orientation(&w));
        assert!(!filter.accepts(&w, ""));
        filter.selected = Some(Shape::Landscape);
        assert!(!filter.accepts(&w, ""));
        filter.selected = None;
        assert!(filter.accepts(&w, "42"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn search_matches_title_tag_and_id() {
        let w = wallpaper("42", Rating::Everyone);
        assert!(matches(&w, "") && matches(&w, "fond") && matches(&w, "anim") && matches(&w, "42"));
        assert!(!matches(&w, "paysage"));
    }

    /// A sharp checkerboard (8-pixel black and white squares) comes back small and smooth.
    #[test]
    fn a_blurred_preview_keeps_no_detail() {
        // 320 × 176 shrinks to exactly 40 × 22: one square per pixel, the hardest pattern to smooth.
        let (w, h) = (320usize, 176usize);
        let mut pixels = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let v = if (x / 8 + y / 8) % 2 == 0 { 255 } else { 0 };
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let sharp: gdk::Texture = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(pixels), w * 4).upcast();
        let soft = blurred(&sharp).expect("blurred");
        assert_eq!((soft.width(), soft.height()), (40, 22));
        let mut out = vec![0u8; 40 * 22 * 4];
        soft.download(&mut out, 40 * 4);
        // Detail is a jump between neighbours: 255 in the shrunk checkerboard, a few levels once blurred.
        let grey = |x: usize, y: usize| out[(y * 40 + x) * 4] as i32;
        let mut jump = 0;
        for y in 0..22 {
            for x in 0..40 {
                if x > 0 {
                    jump = jump.max((grey(x, y) - grey(x - 1, y)).abs());
                }
                if y > 0 {
                    jump = jump.max((grey(x, y) - grey(x, y - 1)).abs());
                }
            }
        }
        assert!(jump < 16, "detail left: neighbours differ by up to {jump}");
        assert!(out.chunks(4).all(|p| p[3] == 255), "opaque");
    }
}
