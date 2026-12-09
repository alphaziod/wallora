//! The « Écrans » page: the screens of the desktop, and what each one shows.
//!
//! Every screen has a card of its own: its connector, its true pixels, its orientation and
//! where it is. The wallpaper it shows is picked here, for one screen at a time, and is
//! written to `~/.config/wallora/screens.json` — the file the players read. The setup of
//! a screen that is not plugged in is kept: plugging it back in gives it its wallpaper
//! again.
//!
//! What the page knows of the screens and of what they show is the `Sheet`: it holds no
//! widget, so that it can be tried without a window. The widgets only show it, and tell it
//! what the user chose.

use adw::prelude::*;
use gtk::gio;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use wallora_desktop::assign::{Setup, Setups};
use wallora_desktop::screens::{Change, Orientation, Screen};
use wallora_scene::framing::Frame;

use crate::framing::FramingView;
use crate::screens;

/// What the page needs from the application.
#[derive(Clone)]
pub struct Hooks {
    /// The window the dialogs belong to.
    pub window: adw::ApplicationWindow,
    /// Says something in the bottom bar.
    pub say: Rc<dyn Fn(String)>,
    /// The wallpapers of the library: their title and their folder.
    pub library: Rc<dyn Fn() -> Vec<(String, PathBuf)>>,
}

/// The « Écrans » page.
pub struct Page {
    /// The widget to put in the window's stack.
    pub widget: gtk::Widget,
    /// Reads the file again and shows what is there.
    pub refresh: Rc<dyn Fn()>,
}

// ---------- what the page knows, without any widget ----------

/// What each screen shows, and the file it is written to.
struct Sheet {
    /// The file the setups are written to; none when the configuration folder is unknown.
    path: Option<PathBuf>,
    /// What each screen shows.
    setups: Setups,
    /// The setups that are not written yet: the changes are grouped into one write.
    waiting: Option<Setups>,
    /// What is wrong with the file, if anything: it is there, but it could not be read.
    trouble: Option<String>,
}

impl Sheet {
    /// Reads the setups of the file.
    fn open(path: Option<PathBuf>) -> Self {
        let (setups, trouble) = match &path {
            Some(path) => (screens::load_setups(path), trouble(path)),
            None => (Setups::default(), Some("Les fonds par écran ne peuvent pas être enregistrés : le dossier de configuration est introuvable.".to_owned())),
        };
        Sheet { path, setups, waiting: None, trouble }
    }

    /// The part of the picture a screen shows.
    fn frame(&self, connector: &str) -> Frame {
        self.setups.frame(connector)
    }

    /// Gives a screen a wallpaper of its own (`None`: the one Wallora was started with)
    /// and writes the setups at once: the choice is the user's, and nothing else is waiting
    /// for it. A relative path is refused, and nothing is written then.
    fn choose(&mut self, connector: &str, folder: Option<PathBuf>) -> Result<(), String> {
        let mut setups = self.setups.clone();
        screens::set_wallpaper(&mut setups, connector, folder)?;
        self.setups = setups;
        self.write()
    }

    /// The framing of a screen changed: it is kept, and written with the next write. True
    /// when a write is now waiting.
    fn frame_changed(&mut self, connector: &str, frame: Frame) -> bool {
        let mut setups = self.setups.clone();
        screens::set_frame(&mut setups, connector, frame);
        self.setups = setups.clone();
        self.waiting = Some(setups);
        true
    }

    /// Writes what is waiting, if anything: nothing is written twice.
    fn flush(&mut self) -> Result<(), String> {
        if self.waiting.take().is_none() {
            return Ok(());
        }
        self.write()
    }

    /// Writes the setups of the screens to the file the players read.
    fn write(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("Les fonds par écran ne peuvent pas être enregistrés : le dossier de configuration est introuvable.".to_owned());
        };
        self.waiting = None;
        match screens::save_setups(&self.setups, &path) {
            Ok(()) => {
                self.trouble = None;
                Ok(())
            }
            Err(e) => Err(format!("Les fonds par écran n'ont pas pu être enregistrés : {e}")),
        }
    }

    /// Reads the file again. Nothing is read while a change is waiting to be written: the
    /// file would give back what the user has just changed, and lose it.
    fn reread(&mut self) {
        if self.waiting.is_some() {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        self.setups = screens::load_setups(&path);
        self.trouble = trouble(&path);
    }
}

/// What is wrong with the file of the setups, if anything: it is there, but it cannot be
/// read. A file that is not there is not a trouble: the screens then show what Wallora was
/// started with.
fn trouble(path: &Path) -> Option<String> {
    let what = || format!("« {} »", path.display());
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("{} n'a pas pu être lu ({e}) : les écrans montrent le fond en cours, et le fichier sera remplacé au prochain enregistrement.", what())),
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .err()
            .map(|e| format!("{} n'est pas un fichier d'écrans valide ({e}) : les écrans montrent le fond en cours, et le fichier sera remplacé au prochain enregistrement.", what())),
    }
}

// ---------- the page ----------

/// What the page knows of the screens themselves.
struct State {
    /// The screens of the desktop, as they were last read.
    screens: Vec<Screen>,
    /// The watcher of the screens: it lives here, so that it lives as long as the page.
    watcher: Option<screens::Watcher>,
}

/// The page itself.
struct Inner {
    /// The widget of the page.
    widget: gtk::Widget,
    /// The cards, one per screen.
    cards: gtk::Box,
    /// What is shown when no screen is there.
    empty: gtk::Widget,
    /// The line that says how many screens there are.
    summary: gtk::Label,
    /// What the page needs from the application.
    hooks: Hooks,
    /// What each screen shows, and the file it is written to.
    sheet: RefCell<Sheet>,
    /// The screens of the desktop.
    state: RefCell<State>,
    /// The framing window of each screen, when it is open.
    framing: RefCell<HashMap<String, Rc<Framing>>>,
    /// The wallpaper Wallora was started with: the one a screen without a setup shows.
    default: RefCell<Option<PathBuf>>,
    /// The setups are written a moment after the last change: the pointer moves faster
    /// than the disk.
    pending: Cell<Option<glib::SourceId>>,
}

/// The framing window of a screen.
struct Framing {
    /// The window itself.
    window: adw::Window,
    /// The view: the live wallpaper, and the zone the screen shows.
    view: Rc<FramingView>,
    /// The timer that waits for the size of the wallpaper's picture.
    tick: RefCell<Option<glib::SourceId>>,
}

/// What a screen may show.
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// The wallpaper Wallora was started with.
    Current,
    /// A wallpaper of the library, or a folder of the user's own.
    Wallpaper(PathBuf),
    /// Another folder, to be picked.
    Pick,
}

/// Builds the page.
pub fn page(hooks: Hooks) -> Page {
    let sheet = Sheet::open(screens::setups_path());
    let cards = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    let summary = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).build();
    let empty: gtk::Widget = adw::StatusPage::builder()
        .icon_name("video-display-symbolic")
        .title("Aucun écran détecté")
        .description("Branche un écran : il apparaît ici avec le fond qu'il montre. Les réglages des écrans déjà connus sont gardés.")
        .vexpand(true)
        .build()
        .upcast();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    column.append(&summary);
    column.append(&cards);
    column.append(&empty);
    let clamp = adw::Clamp::builder().maximum_size(880).child(&column).build();
    let widget = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();
    let inner = Rc::new(Inner {
        widget: widget.clone().upcast(),
        cards,
        empty,
        summary,
        hooks,
        sheet: RefCell::new(sheet),
        state: RefCell::new(State { screens: Vec::new(), watcher: None }),
        framing: RefCell::new(HashMap::new()),
        default: RefCell::new(crate::launch::playing()),
        pending: Cell::new(None),
    });
    // The screens of the desktop, and the way their changes are noticed.
    let watcher = screens::Watcher::new({
        let inner = inner.clone();
        move |now, diff| inner.screens_changed(now, diff)
    });
    inner.state.borrow_mut().watcher = watcher;
    inner.rebuild();
    let refresh: Rc<dyn Fn()> = {
        let inner = inner.clone();
        Rc::new(move || inner.refresh())
    };
    Page { widget: inner.widget.clone(), refresh }
}

impl Inner {
    /// Reads the file again and shows what is there.
    fn refresh(self: &Rc<Self>) {
        self.sheet.borrow_mut().reread();
        *self.default.borrow_mut() = crate::launch::playing();
        // The screens are read again: one may have been plugged in, or taken away.
        let screens = self.state.borrow().watcher.as_ref().map(|w| w.screens());
        if let Some(screens) = screens {
            self.state.borrow_mut().screens = screens;
        }
        self.rebuild();
    }

    /// The framing of a screen changed: it is written to the file the players read.
    fn frame_changed(self: &Rc<Self>, connector: &str, frame: Frame) {
        if self.sheet.borrow_mut().frame_changed(connector, frame) {
            self.write_later();
        }
    }

    /// The setups are written a moment after the last change: the pointer moves faster
    /// than the disk. A change that comes before the write replaces the one that was
    /// waiting: one write, with the last state.
    fn write_later(self: &Rc<Self>) {
        if let Some(id) = self.pending.replace(None) {
            id.remove();
        }
        let inner = self.clone();
        let id = glib::timeout_add_local(Duration::from_millis(400), move || {
            inner.pending.set(None);
            inner.flush();
            glib::ControlFlow::Break
        });
        self.pending.set(Some(id));
    }

    /// Writes what is waiting to be written.
    fn flush(self: &Rc<Self>) {
        let outcome = self.sheet.borrow_mut().flush();
        if let Err(e) = outcome {
            (self.hooks.say)(e);
        }
    }

    /// The screens changed: they are shown again, and what changed is said.
    fn screens_changed(self: &Rc<Self>, now: &[Screen], diff: &wallora_desktop::screens::Diff) {
        self.state.borrow_mut().screens = now.to_vec();
        self.rebuild();
        let mut said = Vec::new();
        for screen in &diff.added {
            said.push(format!("{} branché", screen.connector));
        }
        for screen in &diff.removed {
            said.push(format!("{} débranché", screen.connector));
        }
        for changed in &diff.changed {
            let what: Vec<String> = changed.changes.iter().map(|c| change_label(*c).to_owned()).collect();
            said.push(format!("{} : {}", changed.after.connector, what.join(", ")));
        }
        if !said.is_empty() {
            (self.hooks.say)(said.join(" · "));
        }
    }

    /// Rebuilds the cards: the screens changed, or the setup of one of them did. What has to
    /// be said about them is said in the bottom bar.
    fn rebuild(self: &Rc<Self>) {
        let (all, setups, file) = {
            let state = self.state.borrow();
            let sheet = self.sheet.borrow();
            (state.screens.clone(), sheet.setups.clone(), sheet.trouble.clone())
        };
        // The line that says how many screens there are.
        self.summary.set_label(&summary_of(&all));
        self.empty.set_visible(all.is_empty());
        self.cards.set_visible(!all.is_empty());
        // The cards.
        while let Some(child) = self.cards.first_child() {
            self.cards.remove(&child);
        }
        for screen in &all {
            let setup = setups.get(&screen.connector);
            self.cards.append(&card(screen, &all, setup, self));
        }
        let said = notices(&all, &setups, file.as_deref());
        if !said.is_empty() {
            (self.hooks.say)(said.join(" "));
        }
    }
}

/// The card of one screen: what it is, and what it shows.
fn card(screen: &Screen, all: &[Screen], setup: Option<&Setup>, inner: &Rc<Inner>) -> gtk::Widget {
    let box_ = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).css_classes(["wallora-panel"]).build();

    // The name of the screen, and how it is laid out.
    let head = gtk::Box::builder().spacing(8).build();
    head.append(&gtk::Label::builder().label(screen_title(screen)).hexpand(true).xalign(0.0).css_classes(["title-4"]).build());
    if screen.primary {
        head.append(&gtk::Label::builder().label("principal").css_classes(["dim-label", "caption"]).build());
    }
    head.append(&gtk::Label::builder().label(orientation_label(screen.orientation)).css_classes(["dim-label", "caption"]).build());
    box_.append(&head);

    // What the screen is: its true pixels, its scale, its rate and where it is.
    box_.append(&gtk::Label::builder().label(details_of(screen, all)).xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).build());

    // What the screen shows.
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&gtk::Label::builder().label("Fond").css_classes(["dim-label", "caption"]).build());
    let (choice, entries, at) = wallpaper_choice(setup, inner);
    choice.set_hexpand(true);
    row.append(&choice);
    // The framing of the screen: the part of the wallpaper it shows. A vertical screen
    // shows a strip of a horizontal wallpaper: there, the framing is what makes it right.
    let vertical = screen.orientation == Orientation::Portrait;
    let classes: Vec<&str> = if vertical { vec!["suggested-action", "pill"] } else { vec!["flat"] };
    let framing = gtk::Button::builder().label("Cadrer…").tooltip_text("Choisir la partie du fond que cet écran montre").css_classes(classes).build();
    {
        let (inner, screen) = (inner.clone(), screen.clone());
        framing.connect_clicked(move |_| open_framing(&inner, &screen));
    }
    row.append(&framing);
    box_.append(&row);

    // What the framing is, and why it matters on a vertical screen.
    let frame = setup.map_or(Frame::CENTRED, |s| s.frame);
    let hint = if vertical {
        format!("Écran vertical : le fond est recadré pour remplir l'écran. {}", frame_label(frame))
    } else if !frame.is_centred() {
        frame_label(frame)
    } else {
        String::new()
    };
    if !hint.is_empty() {
        box_.append(&gtk::Label::builder().label(hint).xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).build());
    }

    // The choice is the user's: what it does is written to the file.
    {
        let busy = Rc::new(Cell::new(false));
        let previous = Rc::new(Cell::new(at));
        let (inner, connector, entries) = (inner.clone(), screen.connector.clone(), entries);
        choice.connect_selected_notify(move |drop| {
            if busy.get() {
                return;
            }
            let at = drop.selected() as usize;
            let Some(entry) = entries.get(at) else { return };
            match entry {
                Choice::Current => {
                    previous.set(at as u32);
                    set_wallpaper(&inner, &connector, None);
                }
                Choice::Wallpaper(folder) => {
                    previous.set(at as u32);
                    set_wallpaper(&inner, &connector, Some(folder.clone()));
                }
                Choice::Pick => {
                    // The list goes back where it was: the folder is picked in a dialog.
                    busy.set(true);
                    drop.set_selected(previous.get());
                    busy.set(false);
                    let (inner, connector) = (inner.clone(), connector.clone());
                    let window = inner.hooks.window.clone();
                    choose_folder(&window, move |folder| set_wallpaper(&inner, &connector, Some(folder)));
                }
            }
        });
    }

    box_.upcast()
}

/// The list of the wallpapers a screen may show, and the one it shows.
fn wallpaper_choice(setup: Option<&Setup>, inner: &Rc<Inner>) -> (gtk::DropDown, Vec<Choice>, u32) {
    let library = (inner.hooks.library)();
    let (entries, at) = choices_of(setup, &library);
    let started_with = inner.default.borrow().clone();
    let titles: Vec<String> = entries.iter().map(|entry| choice_title(entry, &library, started_with.as_deref())).collect();
    let names: Vec<&str> = titles.iter().map(|t| t.as_str()).collect();
    let choice = gtk::DropDown::builder().model(&gtk::StringList::new(&names)).selected(at as u32).build();
    (choice, entries, at as u32)
}

/// The list of the wallpapers a screen may show, and the place of the one it shows.
fn choices_of(setup: Option<&Setup>, library: &[(String, PathBuf)]) -> (Vec<Choice>, usize) {
    let shown = setup.and_then(|s| s.wallpaper.clone());
    let mut entries = vec![Choice::Current];
    for (_, folder) in library {
        entries.push(Choice::Wallpaper(folder.clone()));
    }
    // The wallpaper of the screen, when it is not one of the library's.
    let mut at = 0usize;
    if let Some(folder) = &shown {
        at = match entries.iter().position(|e| matches!(e, Choice::Wallpaper(f) if f == folder)) {
            Some(at) => at,
            None => {
                entries.push(Choice::Wallpaper(folder.clone()));
                entries.len() - 1
            }
        };
    }
    entries.push(Choice::Pick);
    (entries, at)
}

/// The title of a choice, as the list shows it. A folder that is not there any more is
/// still offered — it is what the screen shows — but it says so.
fn choice_title(choice: &Choice, library: &[(String, PathBuf)], started_with: Option<&Path>) -> String {
    match choice {
        Choice::Current => match started_with {
            Some(folder) => format!("Le fond en cours ({})", title_of(library, folder)),
            None => "Le fond en cours (aucun fond lancé)".to_owned(),
        },
        Choice::Wallpaper(folder) => {
            let title = title_of(library, folder);
            if folder.exists() { title } else { format!("{title} — introuvable") }
        }
        Choice::Pick => "Dossier…".to_owned(),
    }
}

/// The title of a wallpaper: the one the library gives it, or the name of its folder.
fn title_of(library: &[(String, PathBuf)], folder: &Path) -> String {
    library.iter().find(|(_, dir)| dir.as_path() == folder).map(|(title, _)| title.clone()).unwrap_or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string()))
}

/// Gives a screen a wallpaper of its own, writes the setups, and shows what is there now:
/// the list goes back to what the screen really shows when the choice is refused.
fn set_wallpaper(inner: &Rc<Inner>, connector: &str, folder: Option<PathBuf>) {
    let outcome = inner.sheet.borrow_mut().choose(connector, folder);
    inner.rebuild();
    match outcome {
        Ok(()) => (inner.hooks.say)(format!("{connector} : le fond de cet écran est enregistré.")),
        Err(e) => (inner.hooks.say)(e),
    }
}

/// Opens the framing of a screen: the wallpaper it shows, and the part of it that the
/// screen shows.
fn open_framing(inner: &Rc<Inner>, screen: &Screen) {
    let connector = screen.connector.clone();
    // The window is already open: it is shown again, with the framing that is saved now.
    if let Some(open) = inner.framing.borrow().get(&connector).cloned() {
        open.view.set_frame(inner.sheet.borrow().frame(&connector));
        open.window.present();
        return;
    }
    // The wallpaper the screen shows: its own, or the one Wallora was started with.
    let setup = inner.sheet.borrow().setups.get(&connector).cloned();
    let folder = match framing_wallpaper(&connector, setup.as_ref(), inner.default.borrow().as_deref()) {
        Ok(folder) => folder,
        Err(e) => {
            (inner.hooks.say)(e);
            return;
        }
    };
    let frame = setup.as_ref().map(|s| s.frame).unwrap_or(Frame::CENTRED);
    let view = Rc::new(FramingView::new(&folder, (screen.native.0, screen.native.1), frame, {
        let (inner, connector) = (inner.clone(), connector.clone());
        move |frame| inner.frame_changed(&connector, frame)
    }));

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&gtk::Label::builder().label(format!("Cadrage de {connector}")).xalign(0.0).css_classes(["title-4"]).build());
    let subtitle = gtk::Label::builder().xalign(0.0).css_classes(["dim-label", "caption"]).build();
    content.append(&subtitle);
    content.append(&view.widget());
    let window = adw::Window::builder().title(format!("Cadrage — {connector}")).default_width(760).default_height(860).content(&content).build();
    window.set_transient_for(Some(&inner.hooks.window));

    let framing = Rc::new(Framing { window: window.clone(), view: view.clone(), tick: RefCell::new(None) });
    // The size of the wallpaper's picture, once the preview has answered.
    {
        let (view, subtitle) = (view.clone(), subtitle.clone());
        let id = glib::timeout_add_local(Duration::from_millis(250), move || match view.picture() {
            Some((w, h)) => {
                subtitle.set_label(&format!("Le fond fait {w} × {h} px."));
                glib::ControlFlow::Break
            }
            None => glib::ControlFlow::Continue,
        });
        *framing.tick.borrow_mut() = Some(id);
    }
    // The window is closed: the framing that is shown now is the one that is kept.
    {
        let (inner, connector, framing) = (inner.clone(), connector.clone(), framing.clone());
        window.connect_close_request(move |_| {
            inner.frame_changed(&connector, framing.view.frame());
            framing.view.stop();
            if let Some(id) = framing.tick.borrow_mut().take() {
                id.remove();
            }
            inner.framing.borrow_mut().remove(&connector);
            glib::Propagation::Proceed
        });
    }
    inner.framing.borrow_mut().insert(connector, framing);
    window.present();
}

/// The wallpaper a screen can be framed on: its own, or the one Wallora was started with.
/// None when there is none, or when the folder is not there any more.
fn framing_wallpaper(connector: &str, setup: Option<&Setup>, started_with: Option<&Path>) -> Result<PathBuf, String> {
    let folder = setup.and_then(|s| s.wallpaper.clone()).or_else(|| started_with.map(Path::to_path_buf));
    let Some(folder) = folder else {
        return Err(format!("Aucun fond à cadrer pour {connector} : cet écran n'a pas de fond à lui, et aucun fond n'est lancé."));
    };
    if !folder.exists() {
        return Err(format!("Le fond de {connector} n'existe plus ({}) : il ne peut pas être cadré.", folder.display()));
    }
    Ok(folder)
}

/// Asks for the folder of a wallpaper.
fn choose_folder(parent: &adw::ApplicationWindow, on_ok: impl Fn(PathBuf) + 'static) {
    let dialog = gtk::FileDialog::new();
    dialog.set_title("Choisir un fond");
    dialog.select_folder(Some(parent), gio::Cancellable::NONE, move |result| {
        if let Ok(file) = result
            && let Some(path) = file.path()
        {
            on_ok(path);
        }
    });
}

// ---------- what the page says ----------

/// The line that says how many screens there are, and which.
fn summary_of(all: &[Screen]) -> String {
    if all.is_empty() {
        return "Aucun écran n'a été trouvé.".to_owned();
    }
    let names: Vec<String> = all.iter().map(|s| format!("{} ({} × {})", screen_title(s), s.native.0, s.native.1)).collect();
    format!("{} écran{} : {}", names.len(), if names.len() > 1 { "s" } else { "" }, names.join(", "))
}

/// What the page has to say in the bottom bar: what keeps the page from being fully
/// usable, or what the user has to know.
fn notices(all: &[Screen], setups: &Setups, file: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if all.is_empty() {
        out.push("Aucun écran n'a été détecté : branche un écran, il apparaîtra ici.".to_owned());
    }
    for screen in all.iter().filter(|s| !has_connector(s)) {
        out.push(format!("Un écran n'a pas de connecteur connu : ses réglages sont enregistrés sous « {} ».", screen.connector));
    }
    for screen in all {
        if let Some(folder) = setups.get(&screen.connector).and_then(|s| s.wallpaper.as_deref())
            && !folder.exists()
        {
            out.push(format!("Le fond de {} n'existe plus : {}.", screen_title(screen), folder.display()));
        }
    }
    out.extend(file.map(str::to_owned));
    out
}

/// The name of a screen, as the page shows it.
fn screen_title(screen: &Screen) -> String {
    if has_connector(screen) { screen.connector.clone() } else { format!("Écran sans connecteur ({})", screen.connector) }
}

/// Whether the desktop gave the screen a connector of its own. A desktop that names no
/// screen has them named `output-0`, `output-1`… by the reader: the name is then a made-up
/// one, and the page says so.
fn has_connector(screen: &Screen) -> bool {
    !screen.connector.strip_prefix("output-").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// What the screen is, in one line: its true pixels, its scale, its rate, and where it is.
fn details_of(screen: &Screen, all: &[Screen]) -> String {
    let mut out = format!("{} × {} px", screen.native.0, screen.native.1);
    if (screen.scale - 1.0).abs() > 0.001 {
        out.push_str(&format!(" · échelle {} %", (screen.scale * 100.0).round() as i32));
    }
    if let Some(hz) = screen.refresh_hz {
        out.push_str(&format!(" · {} Hz", hz.round()));
    }
    out.push_str(&format!(" · {}", placement(screen, all)));
    out
}

/// Where a screen is in the layout, said with words: beside which other screen it sits.
fn placement(screen: &Screen, all: &[Screen]) -> String {
    let others: Vec<&Screen> = all.iter().filter(|s| s.connector != screen.connector).collect();
    if others.is_empty() {
        return "seul écran".to_owned();
    }
    let (cx, cy) = (screen.logical[0] + screen.logical[2] / 2.0, screen.logical[1] + screen.logical[3] / 2.0);
    let mut best: Option<(f64, String)> = None;
    for other in others {
        let (dx, dy) = (other.logical[0] + other.logical[2] / 2.0 - cx, other.logical[1] + other.logical[3] / 2.0 - cy);
        let name = screen_title(other);
        let said = if dx.abs() >= dy.abs() {
            if dx > 0.0 { format!("à gauche de {name}") } else { format!("à droite de {name}") }
        } else if dy > 0.0 {
            format!("au-dessus de {name}")
        } else {
            format!("en dessous de {name}")
        };
        let distance = dx.abs() + dy.abs();
        if best.as_ref().is_none_or(|(d, _)| distance < *d) {
            best = Some((distance, said));
        }
    }
    best.map(|(_, said)| said).unwrap_or_default()
}

/// What the framing of a screen is, in words.
fn frame_label(frame: Frame) -> String {
    if frame.is_centred() {
        return "Le fond est montré entier, centré.".to_owned();
    }
    let mut parts = Vec::new();
    if frame.x < 0.45 {
        parts.push("à gauche");
    } else if frame.x > 0.55 {
        parts.push("à droite");
    }
    if frame.y < 0.45 {
        parts.push("en haut");
    } else if frame.y > 0.55 {
        parts.push("en bas");
    }
    let mut out = if parts.is_empty() { "Le fond est centré.".to_owned() } else { format!("Le fond est décalé {}.", parts.join(", ")) };
    if frame.zoom > 1.01 {
        out.push_str(&format!(" Zoom ×{:.1}.", frame.zoom));
    }
    out
}

/// The name of an orientation.
fn orientation_label(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Landscape => "paysage",
        Orientation::Portrait => "portrait",
        Orientation::Square => "carré",
    }
}

/// The name of a change, as it is said.
fn change_label(change: Change) -> &'static str {
    match change {
        Change::Resolution => "résolution",
        Change::LogicalSize => "taille",
        Change::Position => "position",
        Change::Orientation => "orientation",
        Change::Scale => "échelle",
        Change::Transform => "rotation",
        Change::Refresh => "fréquence",
        Change::Primary => "écran principal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, for a test.
    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("wallora-screens-page-{}-{name}", std::process::id()))
    }

    /// A file of the setups in a folder of its own, and the folder.
    fn setups_file(name: &str) -> (PathBuf, PathBuf) {
        let dir = folder(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.join("screens.json"), dir)
    }

    /// A screen of the desktop.
    fn screen(connector: &str, logical: [f64; 4], panel: (u32, u32), transform: u64) -> Screen {
        Screen::new(connector, logical, panel, 1.0, transform, false, Some(60.0))
    }

    /// Two screens side by side: a landscape one, and a vertical one on its right.
    fn two_screens() -> Vec<Screen> {
        vec![screen("DP-1", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0), screen("DP-2", [1920.0, 0.0, 1080.0, 1920.0], (1920, 1080), 1)]
    }

    /// A library without any wallpaper.
    fn no_library() -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    #[test]
    fn a_wallpaper_chosen_for_a_screen_is_written_to_the_file() {
        let (path, dir) = setups_file("chosen");
        let mut sheet = Sheet::open(Some(path.clone()));
        assert!(sheet.setups.is_empty());

        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        // The file the players read says it.
        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        // And the page knows it.
        assert_eq!(sheet.setups.get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_screen_without_an_entry_shows_what_wallora_was_started_with() {
        let (path, dir) = setups_file("default");
        let mut sheet = Sheet::open(Some(path.clone()));
        let started = PathBuf::from("/wallpapers/started");
        assert_eq!(sheet.setups.wallpaper("DP-1", &started), started);
        assert_eq!(sheet.frame("DP-1"), Frame::CENTRED);
        // The list of the wallpapers it may show starts with the one Wallora was started
        // with, and that is the one that is selected.
        let (entries, at) = choices_of(None, &no_library());
        assert_eq!(entries, [Choice::Current, Choice::Pick]);
        assert_eq!(at, 0);

        // A wallpaper of its own for another screen does not change what this one shows.
        sheet.choose("DP-2", Some(PathBuf::from("/wallpapers/two"))).unwrap();
        assert_eq!(sheet.setups.wallpaper("DP-1", &started), started);
        // Back to the wallpaper Wallora was started with: the entry says nothing any more.
        sheet.choose("DP-2", None).unwrap();
        assert!(sheet.setups.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_entry_of_a_screen_that_is_not_plugged_in_is_kept() {
        let (path, dir) = setups_file("absent");
        let mut known = Setups::default();
        screens::set_wallpaper(&mut known, "DP-9", Some(PathBuf::from("/wallpapers/nine"))).unwrap();
        screens::save_setups(&known, &path).unwrap();

        // DP-9 is not plugged in: a wallpaper is chosen for DP-1.
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        assert_eq!(written.get("DP-9").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/nine")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_relative_wallpaper_is_refused_and_nothing_is_written() {
        let (path, dir) = setups_file("relative");
        let mut sheet = Sheet::open(Some(path.clone()));

        let refused = sheet.choose("DP-1", Some(PathBuf::from("relative/path")));

        assert!(refused.is_err());
        // Nothing was written: there is no file, and the page shows what it showed.
        assert!(!path.exists());
        assert!(sheet.setups.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_file_is_read_again() {
        let (path, dir) = setups_file("again");
        let mut sheet = Sheet::open(Some(path.clone()));
        assert!(sheet.setups.is_empty());

        // Another program writes the file.
        let mut written = Setups::default();
        screens::set_wallpaper(&mut written, "DP-2", Some(PathBuf::from("/wallpapers/two"))).unwrap();
        screens::set_frame(&mut written, "DP-2", Frame { x: 0.25, y: 0.75, zoom: 2.0 });
        screens::save_setups(&written, &path).unwrap();

        sheet.reread();
        assert_eq!(sheet.setups.get("DP-2").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(sheet.frame("DP-2"), Frame { x: 0.25, y: 0.75, zoom: 2.0 });
        assert!(sheet.trouble.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_changes_of_the_framing_are_grouped_into_one_write() {
        let (path, dir) = setups_file("grouped");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        // The pointer moves, and moves again: nothing is written while it does.
        for at in 0..10 {
            assert!(sheet.frame_changed("DP-1", Frame { x: at as f32 / 10.0, y: 0.5, zoom: 1.0 + at as f32 / 10.0 }));
        }
        assert!(sheet.waiting.is_some());
        assert_eq!(screens::load_setups(&path).frame("DP-1"), Frame::CENTRED);

        // The last framing is the one that is written, once.
        sheet.flush().unwrap();
        assert!(sheet.waiting.is_none());
        assert_eq!(screens::load_setups(&path).frame("DP-1"), Frame { x: 0.9, y: 0.5, zoom: 1.9 });
        // Nothing is waiting any more: the file is left alone.
        let before = std::fs::read_to_string(&path).unwrap();
        sheet.flush().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wallpaper_chosen_while_a_framing_is_waiting_keeps_both() {
        let (path, dir) = setups_file("both");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        // The framing is being moved, and a wallpaper is chosen before it is written.
        sheet.frame_changed("DP-1", Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/two"))).unwrap();

        // The choice is written at once, with the framing that was waiting.
        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(written.frame("DP-1"), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        // And the write that was coming writes nothing more.
        assert!(sheet.waiting.is_none());
        let before = std::fs::read_to_string(&path).unwrap();
        sheet.flush().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_that_is_waiting_is_not_lost_when_the_file_is_read_again() {
        let (path, dir) = setups_file("waiting");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        sheet.frame_changed("DP-1", Frame { x: 0.0, y: 0.5, zoom: 2.0 });

        // The file is read again (the page is shown again) before the change is written.
        sheet.reread();

        assert!(sheet.waiting.is_some());
        assert_eq!(sheet.frame("DP-1"), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.flush().unwrap();
        assert_eq!(screens::load_setups(&path).frame("DP-1"), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_screen_that_goes_away_does_not_take_the_settings_of_the_others_away() {
        let (path, dir) = setups_file("away");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        sheet.choose("DP-2", Some(PathBuf::from("/wallpapers/two"))).unwrap();
        sheet.frame_changed("DP-2", Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.flush().unwrap();

        // DP-2 is unplugged: the page is shown again with the screens that are there.
        let all = two_screens();
        let there = &all[..1];
        assert_eq!(there.len(), 1);
        sheet.reread();
        // What is done for the screen that is there does not take DP-2's setup away.
        sheet.choose("DP-1", Some(dir.clone())).unwrap();
        sheet.frame_changed("DP-1", Frame { x: 1.0, y: 0.5, zoom: 1.5 });
        sheet.flush().unwrap();

        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(dir.clone()));
        assert_eq!(written.frame("DP-1"), Frame { x: 1.0, y: 0.5, zoom: 1.5 });
        assert_eq!(written.get("DP-2").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(written.frame("DP-2"), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        // Nothing has to be said about the screen that is gone.
        assert!(notices(there, &written, None).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_screen_at_all_is_said_and_nothing_is_lost() {
        let (path, dir) = setups_file("none");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        assert_eq!(summary_of(&[]), "Aucun écran n'a été trouvé.");
        let said = notices(&[], &sheet.setups, sheet.trouble.as_deref());
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("Aucun écran"));
        // The setup of the screen that is not there is kept all the same.
        assert_eq!(screens::load_setups(&path).get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_screen_without_a_connector_is_named_and_said_and_stays_usable() {
        let (path, dir) = setups_file("unnamed");
        let unknown = screen("output-0", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0);
        let known = screen("DP-1", [1920.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0);
        assert!(!has_connector(&unknown) && has_connector(&known));
        assert_eq!(screen_title(&unknown), "Écran sans connecteur (output-0)");
        assert_eq!(screen_title(&known), "DP-1");

        let said = notices(&[unknown.clone(), known.clone()], &Setups::default(), None);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("output-0"), "{said:?}");

        // It is usable all the same: its wallpaper is chosen under the name it was given.
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("output-0", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        assert_eq!(screens::load_setups(&path).get("output-0").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wallpaper_whose_folder_is_gone_is_said_and_stays_usable() {
        let (path, dir) = setups_file("gone");
        let mut sheet = Sheet::open(Some(path.clone()));
        let gone = dir.join("a-wallpaper-that-was-deleted");
        sheet.choose("DP-1", Some(gone.clone())).unwrap();
        let all = [screen("DP-1", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0)];

        let said = notices(&all, &sheet.setups, None);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("DP-1") && said[0].contains("n'existe plus"), "{said:?}");
        // The list still offers it, and says that it is not there any more.
        let (entries, at) = choices_of(sheet.setups.get("DP-1"), &no_library());
        assert_eq!(entries[at], Choice::Wallpaper(gone.clone()));
        assert!(choice_title(&entries[at], &no_library(), None).contains("introuvable"));
        // It cannot be framed…
        assert!(framing_wallpaper("DP-1", sheet.setups.get("DP-1"), None).is_err());
        // …but another wallpaper can be chosen: the page stays usable.
        sheet.choose("DP-1", Some(dir.clone())).unwrap();
        assert!(notices(&all, &sheet.setups, None).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_said_and_the_page_stays_usable() {
        let (path, dir) = setups_file("broken");
        std::fs::write(&path, "not json at all").unwrap();
        let all = [screen("DP-1", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0)];

        let mut sheet = Sheet::open(Some(path.clone()));
        // Nothing could be read: every screen shows what Wallora was started with…
        assert!(sheet.setups.is_empty());
        // …and the page says why.
        assert!(sheet.trouble.is_some());
        let said = notices(&all, &sheet.setups, sheet.trouble.as_deref());
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("screens.json"), "{said:?}");

        // A choice is made all the same: the file is written again, and reads.
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        assert!(sheet.trouble.is_none());
        assert_eq!(screens::load_setups(&path).get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/one")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_card_says_the_resolution_the_orientation_and_the_place() {
        let all = two_screens();
        let (landscape, vertical) = (&all[0], &all[1]);
        assert_eq!(orientation_label(vertical.orientation), "portrait");
        assert_eq!(orientation_label(landscape.orientation), "paysage");
        // The true pixels, as the screen shows them.
        assert!(details_of(vertical, &all).starts_with("1080 × 1920 px"), "{}", details_of(vertical, &all));
        assert!(details_of(landscape, &all).starts_with("1920 × 1080 px"), "{}", details_of(landscape, &all));
        // Where it is in the layout, said with words.
        assert_eq!(placement(vertical, &all), "à droite de DP-1");
        assert_eq!(placement(landscape, &all), "à gauche de DP-2");
        assert_eq!(placement(landscape, std::slice::from_ref(landscape)), "seul écran");
        // A screen above another one.
        let above = screen("DP-3", [0.0, -1080.0, 1920.0, 1080.0], (1920, 1080), 0);
        assert_eq!(placement(&above, &[landscape.clone(), above.clone()]), "au-dessus de DP-1");
        assert_eq!(placement(landscape, &[landscape.clone(), above.clone()]), "en dessous de DP-3");
        // The line that says how many screens there are.
        assert_eq!(summary_of(&all), "2 écrans : DP-1 (1920 × 1080), DP-2 (1080 × 1920)");
        assert_eq!(summary_of(std::slice::from_ref(landscape)), "1 écran : DP-1 (1920 × 1080)");
    }

    #[test]
    fn the_framing_is_told_in_words() {
        assert!(frame_label(Frame::CENTRED).contains("entier"));
        let moved = frame_label(Frame { x: 0.0, y: 0.5, zoom: 1.0 });
        assert!(moved.contains("gauche"), "{moved}");
        let zoomed = frame_label(Frame { x: 0.5, y: 0.5, zoom: 2.0 });
        assert!(zoomed.contains("×2.0"), "{zoomed}");
    }

    #[test]
    fn a_screen_is_framed_on_the_wallpaper_it_shows() {
        let (path, dir) = setups_file("framed");
        let mut sheet = Sheet::open(Some(path.clone()));
        // No wallpaper of its own: the one Wallora was started with.
        assert_eq!(framing_wallpaper("DP-1", None, Some(dir.as_path())).unwrap(), dir);
        // Its own, when it has one.
        sheet.choose("DP-1", Some(dir.clone())).unwrap();
        assert_eq!(framing_wallpaper("DP-1", sheet.setups.get("DP-1"), None).unwrap(), dir);
        // Nothing at all: it says so instead of opening anything.
        assert!(framing_wallpaper("DP-1", None, None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
