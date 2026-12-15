//! The bar of the screens, above the library: which screen a wallpaper is applied to.
//!
//! « Tous » applies a wallpaper to every screen; a screen's own button applies it to that
//! screen alone. What each screen shows is written to `~/.config/wallora/screens.json` — the
//! file the players read, live. The setup of a screen that is not plugged in is kept:
//! plugging it back in gives it its wallpaper again. « Cadrer… » chooses the part of the
//! wallpaper to show on screens of that orientation. A vertical screen asks for it when
//! the wallpaper has no portrait framing yet.
//!
//! What the bar knows of the screens and of what they show is the `Sheet`: it holds no
//! widget, so that it can be tried without a window. The widgets only show it, and tell it
//! what the user chose.

use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use wallora_desktop::assign::{Setup, Setups};
use wallora_desktop::screens::{Change, Orientation, Screen};
use wallora_scene::framing::{Frame, Layout, Mode};

use crate::framing::FramingView;
use crate::i18n::{tr, trf};
use crate::screens;

/// What the bar needs from the application.
#[derive(Clone)]
pub struct Hooks {
    /// The window the framing is shown over.
    pub window: adw::ApplicationWindow,
    /// Says something in the bottom bar.
    pub say: Rc<dyn Fn(String)>,
    /// The wallpapers of the library: their title and their folder.
    pub library: Rc<dyn Fn() -> Vec<(String, PathBuf)>>,
    /// The screen the library applies to changed (None: every screen).
    pub target_changed: Rc<dyn Fn(Option<String>)>,
    /// The wallpaper selected in the library: what « Cadrer… » frames on a screen that
    /// shows nothing yet.
    pub selected: Rc<dyn Fn() -> Option<PathBuf>>,
}

// ---------- what the page knows, without any widget ----------

/// What each screen shows, and the file it is written to.
struct Sheet {
    /// The file the setups are written to; none when the configuration folder is unknown.
    path: Option<PathBuf>,
    /// What each screen shows.
    setups: Setups,
    /// The setups that are not written yet: the changes are grouped into one write.
    waiting: std::collections::BTreeMap<(PathBuf, bool), Frame>,
    /// What is wrong with the file, if anything: it is there, but it could not be read.
    trouble: Option<String>,
}

impl Sheet {
    /// Move only legacy crops whose wallpaper and screen orientation are known.
    fn load(path: Option<PathBuf>, last: Option<&Path>, screens: &[Screen]) -> Self {
        let mut sheet = Self::open(path);
        let portrait = |connector: &str| screens.iter().find(|s| s.connector == connector).map(|s| s.orientation == Orientation::Portrait);
        if sheet.trouble.is_none() && sheet.setups.migrate(last.filter(|p| p.is_absolute()), portrait)
            && let Err(error) = sheet.write()
        {
            sheet.trouble = Some(error);
        }
        sheet
    }

    /// Reads the setups of the file.
    fn open(path: Option<PathBuf>) -> Self {
        let (setups, trouble) = match &path {
            Some(path) => (screens::load_setups(path), trouble(path)),
            None => (Setups::default(), Some(tr("Les fonds par écran ne peuvent pas être enregistrés : le dossier de configuration est introuvable."))),
        };
        Sheet { path, setups, waiting: Default::default(), trouble }
    }

    fn frame(&self, folder: &Path, portrait: bool) -> Frame {
        self.setups.remembered(folder, portrait).unwrap_or(Frame::CENTRED)
    }

    /// Gives a screen a wallpaper of its own (`None`: the one Wallora was started with)
    /// and writes the setups at once: the choice is the user's, and nothing else is waiting
    /// for it. A relative path is refused, and nothing is written then.
    fn choose(&mut self, connector: &str, folder: Option<PathBuf>) -> Result<(), String> {
        self.merge_changes();
        let mut setups = self.setups.clone();
        screens::set_wallpaper(&mut setups, connector, folder)?;
        self.setups = setups;
        self.write()
    }

    /// Keep the wallpaper and orientation chosen when the dialog opened.
    fn frame_changed(&mut self, folder: &Path, portrait: bool, frame: Frame) -> bool {
        if self.frame(folder, portrait) == frame.usable() {
            return false;
        }
        self.setups.remember(folder, portrait, frame);
        self.waiting.insert((folder.to_owned(), portrait), frame);
        true
    }

    /// Only overlay the edited crops. A timer or shortcut may have changed the screens.
    fn merge_changes(&mut self) {
        let Some(path) = self.path.as_deref() else { return };
        self.setups = screens::load_setups(path);
        for ((dir, portrait), frame) in &self.waiting {
            self.setups.remember(dir, *portrait, *frame);
        }
    }

    /// Writes what is waiting, if anything: nothing is written twice.
    fn flush(&mut self) -> Result<(), String> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        self.merge_changes();
        self.write()
    }

    /// Writes the setups of the screens to the file the players read.
    fn write(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err(tr("Les fonds par écran ne peuvent pas être enregistrés : le dossier de configuration est introuvable."));
        };
        match screens::save_setups(&self.setups, &path) {
            Ok(()) => {
                self.waiting.clear();
                self.trouble = None;
                Ok(())
            }
            Err(e) => Err(trf("Les fonds par écran n'ont pas pu être enregistrés : {0}", &[&e.to_string()])),
        }
    }

    /// Reads the file again. Nothing is read while a change is waiting to be written: the
    /// file would give back what the user has just changed, and lose it.
    fn reread(&mut self) {
        if !self.waiting.is_empty() {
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
    let what = || trf("« {0} »", &[&path.display().to_string()]);
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(trf("{0} n'a pas pu être lu ({1}) : les écrans montrent le fond en cours, et le fichier sera remplacé au prochain enregistrement.", &[&what(), &e.to_string()])),
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .err()
            .map(|e| trf("{0} n'est pas un fichier d'écrans valide ({1}) : les écrans montrent le fond en cours, et le fichier sera remplacé au prochain enregistrement.", &[&what(), &e.to_string()])),
    }
}

// ---------- the bar ----------

/// What the bar knows of the screens themselves.
struct State {
    /// The screens of the desktop, as they were last read.
    screens: Vec<Screen>,
    /// The watcher of the screens: it lives here, so that it lives as long as the bar.
    watcher: Option<screens::Watcher>,
}

/// The bar itself.
struct Inner {
    /// The buttons of the screens: « Tous », then one per screen.
    buttons: gtk::Box,
    /// What the chosen screen is, and what it shows.
    details: gtk::Label,
    /// Opens the framing of the chosen screen.
    framing_button: gtk::Button,
    layout_button: gtk::MenuButton,
    /// What the bar needs from the application.
    hooks: Hooks,
    /// What each screen shows, and the file it is written to.
    sheet: RefCell<Sheet>,
    /// The screens of the desktop.
    state: RefCell<State>,
    /// The screen the library applies to: None for every screen.
    target: RefCell<Option<String>>,
    /// The framing window, when it is open.
    framing: RefCell<Option<Rc<Framing>>>,
    /// The wallpaper Wallora was started with: the one a screen without a setup shows.
    default: RefCell<Option<PathBuf>>,
    /// The setups are written a moment after the last change: the pointer moves faster
    /// than the disk.
    pending: Cell<Option<glib::SourceId>>,
}

/// The framing window of a screen.
struct Framing {
    /// The screen it frames.
    connector: String,
    folder: PathBuf,
    portrait: bool,
    /// The view: the live wallpaper, and the zone the screen shows.
    view: Rc<FramingView>,
    /// The window it is shown in.
    dialog: adw::Dialog,
    /// « Appliquer » was clicked: the zone is written when the window closes.
    keep: Cell<bool>,
}

/// Builds the bar.
pub fn bar(hooks: Hooks) -> ScreenBar {
    let sheet = Sheet::load(screens::setups_path(), crate::launch::last().as_deref(), &screens::now());
    let buttons = gtk::Box::builder().css_classes(["linked"]).build();
    let details = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label", "caption"]).build();
    let framing_button = gtk::Button::builder().label(tr("Cadrer…")).tooltip_text(tr("Choisir la partie du fond que cet écran montre")).visible(false).build();
    let widget = gtk::Box::builder().spacing(10).margin_top(8).margin_start(12).margin_end(12).css_classes(["wallora-screens"]).build();
    widget.append(&gtk::Label::builder().label(tr("Écran")).css_classes(["dim-label"]).build());
    widget.append(&buttons);
    widget.append(&details);
    let layout_button = gtk::MenuButton::builder().tooltip_text(tr("Mode d’affichage de cet écran")).visible(false).build();
    widget.append(&layout_button);
    widget.append(&framing_button);
    let inner = Rc::new(Inner {
        buttons,
        details,
        framing_button: framing_button.clone(),
        layout_button,
        hooks,
        sheet: RefCell::new(sheet),
        state: RefCell::new(State { screens: Vec::new(), watcher: None }),
        target: RefCell::new(None),
        framing: RefCell::new(None),
        default: RefCell::new(crate::launch::playing()),
        pending: Cell::new(None),
    });
    {
        let inner = inner.clone();
        framing_button.connect_clicked(move |_| {
            if let Some(screen) = inner.framing_screen() {
                inner.open_framing(&screen, None);
            }
        });
    }
    // The screens of the desktop, and the way their changes are noticed.
    let watcher = screens::Watcher::new({
        let inner = inner.clone();
        move |now, diff| inner.screens_changed(now, diff)
    });
    let first = watcher.as_ref().map(|w| w.screens()).unwrap_or_default();
    {
        let mut state = inner.state.borrow_mut();
        state.screens = first;
        state.watcher = watcher;
    }
    inner.rebuild();
    // Refresh labels when the rotation service or a shortcut writes a new assignment.
    let weak = Rc::downgrade(&inner);
    let mut stamp = Setups::stamp();
    glib::timeout_add_local(Duration::from_secs(1), move || {
        let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
        let now = Setups::stamp();
        if now != stamp && inner.sheet.borrow().waiting.is_empty() {
            stamp = now;
            inner.sheet.borrow_mut().reread();
            *inner.default.borrow_mut() = crate::launch::playing();
            inner.show_details();
        }
        glib::ControlFlow::Continue
    });
    ScreenBar { widget: widget.upcast(), inner }
}

/// The bar of the screens, above the library: which screen the library applies to.
pub struct ScreenBar {
    /// The widget to put above the grid.
    pub widget: gtk::Widget,
    inner: Rc<Inner>,
}

impl ScreenBar {
    /// The screen the library applies to: None for every screen.
    pub fn target(&self) -> Option<String> {
        self.inner.target.borrow().clone()
    }

    /// Gives the chosen screen `folder`, and writes it to the file the players read.
    pub fn apply_here(&self, connector: &str, folder: &Path) -> Result<(), String> {
        let _guard = crate::rotation::settings_lock()?;
        let outcome = self.inner.sheet.borrow_mut().choose(connector, Some(folder.to_path_buf()));
        self.inner.show_details();
        outcome
    }

    /// Every screen shows the wallpaper applied to them all: the wallpapers of their own are
    /// forgotten (their framing is kept).
    pub fn apply_everywhere(&self) -> Result<(), String> {
        let _guard = crate::rotation::settings_lock()?;
        let mut sheet = self.inner.sheet.borrow_mut();
        sheet.merge_changes();
        let connectors: Vec<String> = sheet.setups.screens.iter().filter(|(_, s)| s.wallpaper.is_some()).map(|(c, _)| c.clone()).collect();
        if connectors.is_empty() {
            return Ok(());
        }
        for connector in &connectors {
            screens::set_wallpaper(&mut sheet.setups, connector, None)?;
        }
        sheet.write()
    }

    /// The screens that show a wallpaper of their own, with it: what `apply_everywhere` forgets,
    /// for `give_back`.
    pub fn own_wallpapers(&self) -> Vec<(String, PathBuf)> {
        let mut sheet = self.inner.sheet.borrow_mut();
        sheet.merge_changes();
        sheet.setups.screens.iter().filter_map(|(c, s)| s.wallpaper.clone().map(|w| (c.clone(), w))).collect()
    }

    /// Gives the screens their own wallpapers back (from `own_wallpapers`).
    pub fn give_back(&self, own: &[(String, PathBuf)]) -> Result<(), String> {
        if own.is_empty() {
            return Ok(());
        }
        let _guard = crate::rotation::settings_lock()?;
        let mut sheet = self.inner.sheet.borrow_mut();
        sheet.merge_changes();
        for (connector, wallpaper) in own {
            screens::set_wallpaper(&mut sheet.setups, connector, Some(wallpaper.clone()))?;
        }
        let written = sheet.write();
        drop(sheet);
        self.inner.show_details();
        written
    }

    /// Prepare a wallpaper for portrait screens without assigning it to one.
    pub fn frame_selected_vertical(&self) {
        let Some(folder) = (self.inner.hooks.selected)() else { return };
        let screen = portrait_screen(&self.inner.state.borrow().screens);
        self.inner.open_framing(&screen, Some(folder));
    }

    /// Ask once for a portrait crop. « Cadrer… » can change it later.
    /// Never for a wallpaper that is portrait itself, never twice for the same wallpaper (a
    /// centred choice or a closed question is not kept as a crop, and would ask again).
    pub fn ask_framing(&self, target: Option<&str>, folder: &Path, portrait_wallpaper: bool) {
        if portrait_wallpaper || self.inner.sheet.borrow().setups.remembered(folder, true).is_some() {
            return;
        }
        let asked_file = asked_path();
        if was_asked(&asked_file, folder) {
            return;
        }
        let screens = self.inner.state.borrow().screens.clone();
        let asked = screen_to_ask(&screens, target, |c| self.inner.sheet.borrow().setups.layout(c).mode);
        if let Some(screen) = asked {
            if let Err(e) = mark_asked(&asked_file, folder) {
                problem!("framing question not remembered ({}): {e}", asked_file.display());
            }
            self.inner.open_framing(&screen, Some(folder.to_path_buf()));
        }
    }

    /// Reads the file and the screens again (a wallpaper was applied, or stopped).
    pub fn refresh(&self) {
        let inner = &self.inner;
        inner.sheet.borrow_mut().reread();
        *inner.default.borrow_mut() = crate::launch::playing();
        let screens = inner.state.borrow().watcher.as_ref().map(|w| w.screens());
        if let Some(screens) = screens {
            inner.state.borrow_mut().screens = screens;
        }
        inner.rebuild();
    }
}

impl Inner {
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
        let outcome = crate::rotation::settings_lock().and_then(|_guard| self.sheet.borrow_mut().flush());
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
            said.push(trf("{0} branché", &[&screen.connector]));
        }
        for screen in &diff.removed {
            said.push(trf("{0} débranché", &[&screen.connector]));
        }
        for changed in &diff.changed {
            let what: Vec<String> = changed.changes.iter().map(|c| change_label(*c)).collect();
            said.push(trf("{0} : {1}", &[&changed.after.connector, &what.join(", ")]));
        }
        if !said.is_empty() {
            (self.hooks.say)(said.join(" · "));
        }
    }

    /// Rebuilds the buttons: the screens changed. A chosen screen that went away gives the
    /// choice back to every screen.
    fn rebuild(self: &Rc<Self>) {
        let (all, setups, file) = {
            let state = self.state.borrow();
            let sheet = self.sheet.borrow();
            (state.screens.clone(), sheet.setups.clone(), sheet.trouble.clone())
        };
        if self.target.borrow().as_ref().is_some_and(|t| !all.iter().any(|s| &s.connector == t)) {
            *self.target.borrow_mut() = None;
            (self.hooks.target_changed)(None);
        }
        while let Some(child) = self.buttons.first_child() {
            self.buttons.remove(&child);
        }
        let target = self.target.borrow().clone();
        let everywhere = gtk::ToggleButton::builder().label(tr("Tous")).tooltip_text(trf("Appliquer le fond sur tous les écrans — {0}", &[&summary_of(&all)])).active(target.is_none()).build();
        {
            let inner = self.clone();
            everywhere.connect_toggled(move |b| {
                if b.is_active() {
                    inner.choose_target(None);
                }
            });
        }
        self.buttons.append(&everywhere);
        // One screen alone: « Tous » is that screen, there is nothing to choose.
        self.buttons.set_visible(all.len() > 1);
        for (i, screen) in all.iter().enumerate() {
            let button = gtk::ToggleButton::builder()
                .child(&screen_glyph(i + 1, screen))
                .tooltip_text(format!("{} · {}", screen_title(screen), details_of(screen, &all)))
                .active(target.as_deref() == Some(screen.connector.as_str()))
                .group(&everywhere)
                .build();
            {
                let (inner, connector) = (self.clone(), screen.connector.clone());
                button.connect_toggled(move |b| {
                    if b.is_active() {
                        inner.choose_target(Some(connector.clone()));
                    }
                });
            }
            self.buttons.append(&button);
        }
        self.show_details();
        let said = notices(&all, &setups, file.as_deref());
        if !said.is_empty() {
            (self.hooks.say)(said.join(" "));
        }
    }

    /// The library now applies to `target` (None: every screen).
    fn choose_target(self: &Rc<Self>, target: Option<String>) {
        if *self.target.borrow() == target {
            return;
        }
        *self.target.borrow_mut() = target.clone();
        self.show_details();
        (self.hooks.target_changed)(target);
    }

    /// What the chosen screen is and what it shows, and the framing button for it.
    fn show_details(self: &Rc<Self>) {
        let all = self.state.borrow().screens.clone();
        let library = (self.hooks.library)();
        let started_with = self.default.borrow().clone();
        let sheet = self.sheet.borrow();
        let screen = self.framing_screen();
        match screen.as_ref() {
            Some(screen) => {
                let shows = sheet.setups.get(&screen.connector).and_then(|s| s.wallpaper.clone()).or(started_with);
                let mut text = format!("{} · {} · {}", screen_title(screen), orientation_label(screen.orientation), details_of(screen, &all));
                let available = shows.as_ref().is_none_or(|p| crate::settings::Content::load().allows_path(p));
                if available && let Some(folder) = &shows {
                    text.push_str(&trf(" · montre « {0} »", &[&title_of(&library, folder)]));
                }
                self.details.set_label(&text);
                let vertical = screen.orientation == Orientation::Portrait;
                let layout = sheet.setups.layout(&screen.connector);
                self.layout_button.set_visible(true);
                self.layout_button.set_label(&mode_label(layout.mode));
                self.layout_button.set_popover(Some(&self.layout_popover(screen.connector.clone(), layout)));
                self.framing_button.set_visible(available && layout.mode == Mode::Fill);
                if vertical {
                    self.framing_button.add_css_class("suggested-action");
                } else {
                    self.framing_button.remove_css_class("suggested-action");
                }
                let frame = shows.or_else(|| (self.hooks.selected)()).map_or(Frame::CENTRED, |folder| sheet.frame(&folder, vertical));
                self.framing_button.set_tooltip_text(Some(&trf("Choisir la partie du fond que {0} montre. {1}", &[&screen_title(screen), &frame_label(frame)])));
            }
            None => {
                let text = match all.len() {
                    0 => String::new(),
                    1 => format!("{} · {}", screen_title(&all[0]), details_of(&all[0], &all)),
                    n => trf("Le fond choisi s'applique aux {0} écrans.", &[&n.to_string()]),
                };
                self.details.set_label(&text);
                self.layout_button.set_visible(false);
                self.framing_button.set_visible(false);
            }
        }
    }

    fn layout_popover(self: &Rc<Self>, connector: String, layout: Layout) -> gtk::Popover {
        let popover = gtk::Popover::new();
        let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let modes = [Mode::Fill, Mode::Fit, Mode::Stretch, Mode::Center];
        let names = modes.map(mode_label);
        let choice = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
        choice.set_selected(modes.iter().position(|m| *m == layout.mode).unwrap_or_default() as u32);
        column.append(&choice);
        let margins = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let blur = gtk::CheckButton::builder().label(tr("Bandes floutées")).active(layout.color.is_none()).build();
        let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
        let [r, g, b] = layout.color.unwrap_or([0; 3]).map(|v| f32::from(v) / 255.0);
        color.set_rgba(&gtk::gdk::RGBA::new(r, g, b, 1.0));
        blur.bind_property("active", &color, "sensitive").invert_boolean().sync_create().build();
        margins.append(&blur);
        margins.append(&color);
        column.append(&margins);
        margins.set_visible(layout.mode == Mode::Fit);
        choice.connect_selected_notify(move |c| margins.set_visible(c.selected() == 1));
        let apply = gtk::Button::builder().label(tr("Appliquer")).css_classes(["suggested-action"]).build();
        column.append(&apply);
        let weak = Rc::downgrade(self);
        apply.connect_clicked(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            let Some(&mode) = modes.get(choice.selected() as usize) else { return };
            let rgba = color.rgba();
            let color = (!blur.is_active()).then(|| [rgba.red(), rgba.green(), rgba.blue()].map(|v| (v * 255.0).round() as u8));
            let result = crate::rotation::settings_lock().and_then(|_guard| {
                let mut sheet = inner.sheet.borrow_mut();
                sheet.merge_changes();
                let before = sheet.setups.layout(&connector);
                sheet.setups.set_layout(&connector, Layout { mode, color });
                sheet.write().inspect_err(|_| sheet.setups.set_layout(&connector, before))
            });
            inner.layout_button.popdown();
            if let Err(e) = result {
                (inner.hooks.say)(e);
            }
            inner.show_details();
        });
        popover.set_child(Some(&column));
        popover
    }

    /// The screen « Cadrer… » is for: the chosen one, or the only one.
    fn framing_screen(&self) -> Option<Screen> {
        let state = self.state.borrow();
        match self.target.borrow().as_ref() {
            Some(t) => state.screens.iter().find(|s| &s.connector == t).cloned(),
            None if state.screens.len() == 1 => state.screens.first().cloned(),
            None => None,
        }
    }

    /// Opens the framing of `screen` on `folder` (None: the wallpaper it shows), in a
    /// window over the library: the wallpaper, live, and the part of it that the screen shows.
    fn open_framing(self: &Rc<Self>, screen: &Screen, folder: Option<PathBuf>) {
        let connector = screen.connector.clone();
        // Taken out before it is closed: closing runs `framing_closed`, which looks at it too.
        let open = self.framing.borrow_mut().take();
        if let Some(open) = open {
            open.dialog.close();
        }
        *self.default.borrow_mut() = crate::launch::playing();
        self.sheet.borrow_mut().reread();
        let setup = self.sheet.borrow().setups.get(&connector).cloned();
        let shown = self.default.borrow().clone().or_else(|| (self.hooks.selected)());
        let folder = match folder.map(Ok).unwrap_or_else(|| framing_wallpaper(&connector, setup.as_ref(), shown.as_deref())) {
            Ok(folder) => folder,
            Err(e) => {
                (self.hooks.say)(e);
                return;
            }
        };
        if !crate::settings::Content::load().allows_path(&folder) { return; }
        let vertical = screen.orientation == Orientation::Portrait;
        let frame = self.sheet.borrow().frame(&folder, vertical);
        // Nothing is written while the zone moves: the wallpaper playing would be cut again on
        // every move of the mouse. « Appliquer » writes the zone chosen, once.
        let view = Rc::new(FramingView::new(&folder, (screen.native.0, screen.native.1), frame, |_| {}));

        let question = if vertical {
            trf("{0} est vertical : quelle partie du fond veux-tu y voir ?", &[&screen_title(screen)])
        } else {
            trf("Quelle partie du fond veux-tu voir sur {0} ?", &[&screen_title(screen)])
        };
        let title = gtk::Label::builder().label(question).xalign(0.0).wrap(true).css_classes(["title-3"]).build();
        let subtitle = gtk::Label::builder()
            .label(tr("Glisse la zone, tire ses coins ou zoome à la molette, puis applique."))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        let cancel = gtk::Button::builder().label(tr("Annuler")).css_classes(["pill"]).build();
        let done = gtk::Button::builder().label(tr("Appliquer")).css_classes(["suggested-action", "pill"]).build();
        let actions = gtk::Box::builder().spacing(10).halign(gtk::Align::End).build();
        actions.append(&cancel);
        actions.append(&done);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(18).margin_bottom(18).margin_start(18).margin_end(18).build();
        content.append(&title);
        content.append(&subtitle);
        let widget = view.widget();
        widget.set_vexpand(true);
        content.append(&widget);
        content.append(&actions);
        let dialog = adw::Dialog::builder()
            .title(trf("Cadrage — {0}", &[&screen_title(screen)]))
            .content_width(if vertical { 760 } else { 980 })
            .content_height(if vertical { 900 } else { 720 })
            .child(&content)
            .build();
        let framing = Rc::new(Framing { connector, folder, portrait: vertical, view: view.clone(), dialog: dialog.clone(), keep: Cell::new(false) });
        {
            let framing = framing.clone();
            done.connect_clicked(move |_| {
                framing.keep.set(true);
                framing.dialog.close();
            });
        }
        {
            let dialog = dialog.clone();
            cancel.connect_clicked(move |_| {
                dialog.close();
            });
        }
        // Closed, whichever way: the zone is kept only through « Appliquer ».
        {
            let (inner, framing) = (self.clone(), framing.clone());
            dialog.connect_closed(move |_| inner.framing_closed(&framing));
        }
        *self.framing.borrow_mut() = Some(framing);
        dialog.present(Some(&self.hooks.window));
    }

    /// The framing window was closed: what it shows is kept, and its preview stops.
    fn framing_closed(self: &Rc<Self>, framing: &Rc<Framing>) {
        let keep = framing.keep.get();
        if keep && self.sheet.borrow_mut().frame_changed(&framing.folder, framing.portrait, framing.view.frame()) {
            self.write_later();
        }
        framing.view.stop();
        let mut open = self.framing.borrow_mut();
        if open.as_ref().is_some_and(|o| Rc::ptr_eq(o, framing)) {
            *open = None;
        }
        drop(open);
        self.show_details();
        if keep {
            (self.hooks.say)(trf("{0} : cadrage appliqué.", &[&framing.connector]));
        }
    }
}

/// The screen the portrait question is for: a vertical screen that crops (Fill), the one
/// applied to, or any when every screen was. A horizontal screen is never asked for.
fn screen_to_ask(screens: &[Screen], target: Option<&str>, mode_of: impl Fn(&str) -> Mode) -> Option<Screen> {
    screens
        .iter()
        .find(|s| s.orientation == Orientation::Portrait && target.is_none_or(|t| t == s.connector) && mode_of(&s.connector) == Mode::Fill)
        .cloned()
}

/// The wallpapers whose portrait crop was already asked for once (the app's own file: the
/// players never read it).
fn asked_path() -> PathBuf {
    wallora_library::config_dir().join("framing-asked.json")
}

fn asked_list(file: &Path) -> Vec<String> {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn was_asked(file: &Path, folder: &Path) -> bool {
    asked_list(file).iter().any(|f| Path::new(f) == folder)
}

fn mark_asked(file: &Path, folder: &Path) -> std::io::Result<()> {
    let mut list = asked_list(file);
    let folder = folder.to_string_lossy().into_owned();
    if !list.contains(&folder) {
        list.push(folder);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::atomic::write_atomic(file, serde_json::to_string_pretty(&list).unwrap_or_default().as_bytes())
}

/// Without a connected portrait monitor, preview the most common portrait proportions.
/// Only the relative crop is saved, never this example screen.
fn mode_label(mode: Mode) -> String {
    tr(match mode {
        Mode::Fill => "Remplir",
        Mode::Fit => "Ajuster",
        Mode::Stretch => "Étirer",
        Mode::Center => "Centrer",
    })
}

fn portrait_screen(screens: &[Screen]) -> Screen {
    screens.iter().find(|s| s.orientation == Orientation::Portrait).cloned().unwrap_or_else(|| {
        Screen::new("9:16", [0.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1.0, 0, false, None)
    })
}

/// A screen's button: a small screen with its number, in its own proportions, and its name.
fn screen_glyph(number: usize, screen: &Screen) -> gtk::Widget {
    // Small enough for the button's height: a vertical screen must not make it taller.
    let (w, h) = match screen.orientation {
        Orientation::Portrait => (12, 18),
        Orientation::Square => (16, 16),
        Orientation::Landscape => (22, 14),
    };
    let shape = gtk::Label::builder().label(number.to_string()).width_request(w).height_request(h).valign(gtk::Align::Center).css_classes(["wallora-monitor"]).build();
    let row = gtk::Box::builder().spacing(6).build();
    row.append(&shape);
    row.append(&gtk::Label::new(Some(&screen_title(screen))));
    row.upcast()
}

/// The title of a wallpaper: the one the library gives it, or the name of its folder.
fn title_of(library: &[(String, PathBuf)], folder: &Path) -> String {
    library.iter().find(|(_, dir)| dir.as_path() == folder).map(|(title, _)| title.clone()).unwrap_or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string()))
}

/// The wallpaper a screen can be framed on: its own, or the one Wallora was started with.
/// None when there is none, or when the folder is not there any more.
fn framing_wallpaper(connector: &str, setup: Option<&Setup>, started_with: Option<&Path>) -> Result<PathBuf, String> {
    let folder = setup.and_then(|s| s.wallpaper.clone()).or_else(|| started_with.map(Path::to_path_buf));
    let Some(folder) = folder else {
        return Err(trf("Aucun fond à cadrer pour {0} : cet écran n'a pas de fond à lui, et aucun fond n'est lancé.", &[connector]));
    };
    if !folder.exists() {
        return Err(trf("Le fond de {0} n'existe plus ({1}) : il ne peut pas être cadré.", &[connector, &folder.display().to_string()]));
    }
    Ok(folder)
}

// ---------- what the page says ----------

/// The line that says how many screens there are, and which.
fn summary_of(all: &[Screen]) -> String {
    if all.is_empty() {
        return tr("Aucun écran n'a été trouvé.");
    }
    let names: Vec<String> = all.iter().map(|s| format!("{} ({} × {})", screen_title(s), s.native.0, s.native.1)).collect();
    let (how_many, joined) = (names.len().to_string(), names.join(", "));
    if names.len() > 1 { trf("{0} écrans : {1}", &[&how_many, &joined]) } else { trf("{0} écran : {1}", &[&how_many, &joined]) }
}

/// What the page has to say in the bottom bar: what keeps the page from being fully
/// usable, or what the user has to know.
fn notices(all: &[Screen], setups: &Setups, file: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if all.is_empty() {
        out.push(tr("Aucun écran n'a été détecté : branche un écran, il apparaîtra ici."));
    }
    for screen in all.iter().filter(|s| !has_connector(s)) {
        out.push(trf("Un écran n'a pas de connecteur connu : ses réglages sont enregistrés sous « {0} ».", &[&screen.connector]));
    }
    for screen in all {
        if let Some(folder) = setups.get(&screen.connector).and_then(|s| s.wallpaper.as_deref())
            && !folder.exists()
        {
            out.push(trf("Le fond de {0} n'existe plus : {1}.", &[&screen_title(screen), &folder.display().to_string()]));
        }
    }
    out.extend(file.map(str::to_owned));
    out
}

/// The name of a screen, as the page shows it.
fn screen_title(screen: &Screen) -> String {
    if has_connector(screen) { screen.connector.clone() } else { trf("Écran sans connecteur ({0})", &[&screen.connector]) }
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
        out.push_str(&trf(" · échelle {0} %", &[&((screen.scale * 100.0).round() as i32).to_string()]));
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
        return tr("seul écran");
    }
    let (cx, cy) = (screen.logical[0] + screen.logical[2] / 2.0, screen.logical[1] + screen.logical[3] / 2.0);
    let mut best: Option<(f64, String)> = None;
    for other in others {
        let (dx, dy) = (other.logical[0] + other.logical[2] / 2.0 - cx, other.logical[1] + other.logical[3] / 2.0 - cy);
        let name = screen_title(other);
        let said = if dx.abs() >= dy.abs() {
            if dx > 0.0 { trf("à gauche de {0}", &[&name]) } else { trf("à droite de {0}", &[&name]) }
        } else if dy > 0.0 {
            trf("au-dessus de {0}", &[&name])
        } else {
            trf("en dessous de {0}", &[&name])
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
        return tr("Le fond est montré entier, centré.");
    }
    let mut parts: Vec<String> = Vec::new();
    if frame.x < 0.45 {
        parts.push(tr("à gauche"));
    } else if frame.x > 0.55 {
        parts.push(tr("à droite"));
    }
    if frame.y < 0.45 {
        parts.push(tr("en haut"));
    } else if frame.y > 0.55 {
        parts.push(tr("en bas"));
    }
    let mut out = if parts.is_empty() { tr("Le fond est centré.") } else { trf("Le fond est décalé {0}.", &[&parts.join(", ")]) };
    if frame.zoom > 1.01 {
        out.push_str(&trf(" Zoom ×{0}.", &[&format!("{:.1}", frame.zoom)]));
    }
    out
}

/// The name of an orientation.
fn orientation_label(orientation: Orientation) -> String {
    match orientation {
        Orientation::Landscape => tr("paysage"),
        Orientation::Portrait => tr("portrait"),
        Orientation::Square => tr("carré"),
    }
}

/// The name of a change, as it is said.
fn change_label(change: Change) -> String {
    match change {
        Change::Resolution => tr("résolution"),
        Change::LogicalSize => tr("taille"),
        Change::Position => tr("position"),
        Change::Orientation => tr("orientation"),
        Change::Scale => tr("échelle"),
        Change::Transform => tr("rotation"),
        Change::Refresh => tr("fréquence"),
        Change::Primary => tr("écran principal"),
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
    fn loading_moves_the_vertical_screen_crop_to_the_last_wallpaper_once() {
        let (path, dir) = setups_file("migration");
        let last = dir.join("3133545620");
        let old = serde_json::json!({"screens": {
            "DP-1": {"wallpaper": "/wallpapers/own", "frame": {"zoom": 2.0}},
            "DP-2": {"frame": {"x": 0.448, "y": 0.5, "zoom": 1.0}},
            "DP-9": {"frame": {"x": 0.2}}
        }});
        std::fs::write(&path, old.to_string()).unwrap();
        let screens = two_screens();
        let sheet = Sheet::load(Some(path.clone()), Some(&last), &screens);
        let saved = screens::load_setups(&path);
        assert_eq!(sheet.setups, saved);
        assert_eq!(saved.remembered(&last, true), Some(Frame { x: 0.448, ..Frame::CENTRED }));
        assert_eq!(saved.remembered(&last, false), None);
        assert_eq!(saved.remembered(Path::new("/wallpapers/own"), false).unwrap().zoom, 2.0);
        assert!(saved.get("DP-2").is_none());
        assert_eq!(saved.frame("DP-9").x, 0.2);
        assert_eq!(saved.frame_for("DP-2", Path::new("/wallpapers/other"), true), Frame::CENTRED);

        // A second load, even with a different default, must not rewrite the file.
        let original = dir.join("original");
        std::fs::hard_link(&path, &original).unwrap();
        let again = Sheet::load(Some(path.clone()), Some(&dir), &screens);
        assert_eq!(again.setups, saved);
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), std::fs::metadata(original).unwrap().ino());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn loading_without_a_last_wallpaper_leaves_the_unassigned_crop_intact() {
        let (path, dir) = setups_file("unknown-default");
        let old = r#"{"screens":{"DP-2":{"frame":{"x":0.448}}}}"#;
        std::fs::write(&path, old).unwrap();
        let sheet = Sheet::load(Some(path.clone()), None, &two_screens());
        assert_eq!(sheet.setups.frame("DP-2").x, 0.448);
        assert_eq!(std::fs::read_to_string(path).unwrap(), old);
        std::fs::remove_dir_all(&dir).unwrap();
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
        assert_eq!(sheet.frame(&started, false), Frame::CENTRED);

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
        written.remember(Path::new("/wallpapers/two"), true, Frame { x: 0.25, y: 0.75, zoom: 2.0 });
        screens::save_setups(&written, &path).unwrap();

        sheet.reread();
        assert_eq!(sheet.setups.get("DP-2").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(sheet.frame(Path::new("/wallpapers/two"), true), Frame { x: 0.25, y: 0.75, zoom: 2.0 });
        assert!(sheet.trouble.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_portrait_frame_follows_the_wallpaper_across_screens() {
        let (path, dir) = setups_file("portrait");
        let mut sheet = Sheet::open(Some(path.clone()));
        let started = Path::new("/wallpapers/started");
        let frame = Frame { x: 0.3, ..Frame::CENTRED };
        sheet.frame_changed(started, true, frame);
        sheet.flush().unwrap();

        let again = Sheet::open(Some(path));
        assert_eq!(again.frame(started, true), frame);
        assert_eq!(again.frame(started, false), Frame::CENTRED);
        assert_eq!(again.frame(Path::new("/wallpapers/other"), true), Frame::CENTRED);
        assert!(again.setups.screens.is_empty());
        assert_eq!(again.setups.frame_for("DP-3", started, true), frame);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_a_crop_does_not_restore_the_wallpaper_from_before_a_rotation() {
        let (path, dir) = setups_file("rotation");
        let mut sheet = Sheet::open(Some(path.clone()));
        let one = Path::new("/wallpapers/one");
        let two = Path::new("/wallpapers/two");
        sheet.choose("DP-1", Some(one.into())).unwrap();
        sheet.frame_changed(one, true, Frame { x: 0.3, ..Frame::CENTRED });
        let mut rotated = screens::load_setups(&path);
        rotated.set_wallpaper("DP-1", Some(two.into()));
        screens::save_setups(&rotated, &path).unwrap();
        sheet.flush().unwrap();
        let written = screens::load_setups(&path);
        assert_eq!(written.wallpaper("DP-1", one), two);
        assert_eq!(written.remembered(one, true).unwrap().x, 0.3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_changes_of_the_framing_are_grouped_into_one_write() {
        let (path, dir) = setups_file("grouped");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();

        // The pointer moves, and moves again: nothing is written while it does.
        for at in 0..10 {
            assert!(sheet.frame_changed(Path::new("/wallpapers/one"), false, Frame { x: at as f32 / 10.0, y: 0.5, zoom: 1.0 + at as f32 / 10.0 }));
        }
        assert!(!sheet.waiting.is_empty());
        assert_eq!(screens::load_setups(&path).frame_for("DP-1", Path::new("/wallpapers/one"), false), Frame::CENTRED);

        // The last framing is the one that is written, once.
        sheet.flush().unwrap();
        assert!(sheet.waiting.is_empty());
        assert_eq!(screens::load_setups(&path).frame_for("DP-1", Path::new("/wallpapers/one"), false), Frame { x: 0.9, y: 0.5, zoom: 1.9 });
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
        sheet.frame_changed(Path::new("/wallpapers/one"), false, Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/two"))).unwrap();

        // The choice is written at once, with the framing that was waiting.
        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(written.remembered(Path::new("/wallpapers/one"), false), Some(Frame { x: 0.0, y: 0.5, zoom: 2.0 }));
        assert_eq!(written.remembered(Path::new("/wallpapers/one"), true), None);
        assert_eq!(written.frame_for("DP-1", Path::new("/wallpapers/two"), false), Frame::CENTRED);
        // And the write that was coming writes nothing more.
        assert!(sheet.waiting.is_empty());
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
        sheet.frame_changed(Path::new("/wallpapers/one"), false, Frame { x: 0.0, y: 0.5, zoom: 2.0 });

        // The file is read again (the page is shown again) before the change is written.
        sheet.reread();

        assert!(!sheet.waiting.is_empty());
        assert_eq!(sheet.frame(Path::new("/wallpapers/one"), false), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.flush().unwrap();
        assert_eq!(screens::load_setups(&path).frame_for("DP-1", Path::new("/wallpapers/one"), false), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_screen_that_goes_away_does_not_take_the_settings_of_the_others_away() {
        let (path, dir) = setups_file("away");
        let mut sheet = Sheet::open(Some(path.clone()));
        sheet.choose("DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        sheet.choose("DP-2", Some(PathBuf::from("/wallpapers/two"))).unwrap();
        sheet.frame_changed(Path::new("/wallpapers/two"), true, Frame { x: 0.0, y: 0.5, zoom: 2.0 });
        sheet.flush().unwrap();

        // DP-2 is unplugged: the page is shown again with the screens that are there.
        let all = two_screens();
        let there = &all[..1];
        assert_eq!(there.len(), 1);
        sheet.reread();
        // What is done for the screen that is there does not take DP-2's setup away.
        sheet.choose("DP-1", Some(dir.clone())).unwrap();
        sheet.frame_changed(&dir, false, Frame { x: 1.0, y: 0.5, zoom: 1.5 });
        sheet.flush().unwrap();

        let written = screens::load_setups(&path);
        assert_eq!(written.get("DP-1").unwrap().wallpaper, Some(dir.clone()));
        assert_eq!(written.frame_for("DP-1", &dir, false), Frame { x: 1.0, y: 0.5, zoom: 1.5 });
        assert_eq!(written.get("DP-2").unwrap().wallpaper, Some(PathBuf::from("/wallpapers/two")));
        assert_eq!(written.frame_for("DP-2", Path::new("/wallpapers/two"), true), Frame { x: 0.0, y: 0.5, zoom: 2.0 });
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
        // Its title is still the name of its folder.
        assert_eq!(title_of(&no_library(), &gone), "a-wallpaper-that-was-deleted");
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
    fn a_horizontal_screen_is_never_asked_for_a_portrait_crop() {
        let all = two_screens();
        let (landscape, vertical) = (&all[0], &all[1]);
        assert_eq!(landscape.orientation, Orientation::Landscape);
        let fill = |_: &str| Mode::Fill;
        // Applied to the horizontal screen only: no question.
        assert_eq!(screen_to_ask(&all, Some(&landscape.connector), fill), None);
        // Applied everywhere: the question is for the vertical screen, never the other.
        assert_eq!(screen_to_ask(&all, None, fill).map(|s| s.connector), Some(vertical.connector.clone()));
        assert_eq!(screen_to_ask(&all, Some(&vertical.connector), fill).map(|s| s.connector), Some(vertical.connector.clone()));
        // A vertical screen that fits the whole picture does not crop: no question.
        assert_eq!(screen_to_ask(&all, None, |_| Mode::Fit), None);
        // Only horizontal screens: never.
        assert_eq!(screen_to_ask(&all[..1], None, fill), None);
    }

    #[test]
    fn the_portrait_question_is_asked_once_per_wallpaper() {
        let dir = std::env::temp_dir().join(format!("wallora-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("framing-asked.json");
        let (a, b) = (Path::new("/wallpapers/a"), Path::new("/wallpapers/b"));
        assert!(!was_asked(&file, a));
        mark_asked(&file, a).unwrap();
        mark_asked(&file, a).unwrap();
        assert!(was_asked(&file, a));
        assert!(!was_asked(&file, b));
        assert_eq!(asked_list(&file).len(), 1);
        std::fs::write(&file, "not json").unwrap();
        assert!(!was_asked(&file, a), "a damaged file asks again rather than failing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vertical_preview_uses_a_portrait_screen_or_nine_by_sixteen() {
        let all = two_screens();
        assert_eq!(portrait_screen(&all), all[1]);
        let preview = portrait_screen(&all[..1]);
        assert_eq!(preview.native, (1080, 1920));
        assert_eq!(preview.orientation, Orientation::Portrait);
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
