//! Workshop downloads as Wallpaper Engine shows them: a click on « Télécharger » and the
//! wallpaper is at once in the library, its card filling up until it is on the disk. No window:
//! the progress is drawn on the cards (`badge`), and when Steam needs a password or a Steam
//! Guard code the question is asked in the Workshop's details panel.
//!
//! steamcmd downloads (see `crate::steam::Download`); one run at a time, the wallpapers asked for
//! meanwhile wait for the next one. How far a wallpaper got is read on the disk: the size of its
//! folder under steamcmd's `downloads`, against the size steamcmd writes in its content log.

use crate::i18n::{tr, trf};
use crate::settings;
use crate::steam::{Download, Step};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use wallora_library::steam::{self as workshop, SteamcmdEvent};

/// Where a wallpaper asked for is.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Waiting for the run in progress to end.
    Queued,
    /// steamcmd is starting or logging in.
    Connecting,
    /// Bytes on the disk so far, and the whole size once steamcmd has said it.
    Downloading { done: u64, total: Option<u64> },
    /// Did not come, with the reason.
    Failed(String),
}

/// What Steam waits for before the download can go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// No Steam account name in the settings yet.
    Account,
    Password,
    GuardCode,
    /// Approve the login in the Steam application of the phone (nothing to write).
    Phone,
}

/// A wallpaper asked for: what its placeholder card shows.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub rating: wallora_library::Rating,
    /// Its Workshop preview, when it was fetched.
    pub preview: Option<PathBuf>,
    pub progress: Progress,
}

struct Run {
    download: Rc<Download>,
    ids: Vec<String>,
    /// Ids of this run that are on the disk or failed.
    over: HashSet<String>,
    /// Where steamcmd's content and workshop logs ended when the run started.
    log_from: (u64, u64),
    refused: Option<String>,
    /// Downloaded by the Steam client (`wallora-steam download`), not by steamcmd.
    client: bool,
    /// The client said it is not logged on: the run is done again with steamcmd.
    offline: bool,
}

/// Told the id of a wallpaper that has come.
type Arrival = Rc<dyn Fn(&str)>;

#[derive(Default)]
struct Inner {
    /// Every wallpaper asked for and not on the disk yet, in the order asked.
    items: Vec<Item>,
    run: Option<Run>,
    question: Option<Question>,
    /// The Steam client was found offline: steamcmd downloads until the client is seen online.
    client_offline: bool,
    /// Called on every change (cards, panel).
    watchers: Vec<Rc<dyn Fn()>>,
    /// Called with the id of a wallpaper that has just come (the library reads the disk again).
    arrived: Vec<Arrival>,
    /// Asked with « Télécharger et essayer »: put on the desktop once it has come (`take_trial`).
    trials: HashSet<String>,
}

thread_local! {
    static INNER: RefCell<Inner> = RefCell::new(Inner::default());
}

fn with<R>(f: impl FnOnce(&mut Inner) -> R) -> R {
    INNER.with(|i| f(&mut i.borrow_mut()))
}

/// Tells every watcher, outside the borrow (a watcher reads the state again).
fn changed() {
    let watchers = with(|i| i.watchers.clone());
    for w in watchers {
        w();
    }
}

/// Re-evaluate pending trials even if Steam was already downloading when safe mode started.
/// Leave running transfers alone, since a single Steam process may serve several cards.
pub fn content_changed() {
    let content = settings::Content::load();
    if content.safe {
        with(|i| {
            for item in &i.items {
                if !content.allows(&item.id, &item.title, item.rating) {
                    i.trials.remove(&item.id);
                }
            }
        });
    }
    next();
    changed();
}

/// Runs `f` after each change.
pub fn watch(f: impl Fn() + 'static) {
    with(|i| i.watchers.push(Rc::new(f)));
}

/// Runs `f` with the id of each wallpaper that has just come onto the disk.
pub fn on_arrival(f: impl Fn(&str) + 'static) {
    with(|i| i.arrived.push(Rc::new(f)));
}

/// The wallpapers asked for that are not on the disk yet, in the order asked.
pub fn items() -> Vec<Item> {
    let content = settings::Content::load();
    with(|i| i.items.iter().filter(|it| !content.safe || content.allows(&it.id, &it.title, it.rating)).cloned().collect())
}

pub fn progress(id: &str) -> Option<Progress> {
    with(|i| i.items.iter().find(|it| it.id == id).map(|it| it.progress.clone()))
}

/// Whether the download going on is steamcmd's (it logs the Steam client out).
pub fn by_steamcmd() -> bool {
    with(|i| i.run.as_ref().is_some_and(|r| !r.client))
}

pub fn question() -> Option<Question> {
    with(|i| i.question)
}

/// Downloads a wallpaper of the Workshop: it is listed at once (see `items`), then fetched.
pub fn get(id: &str, title: &str, preview: Option<PathBuf>, rating: wallora_library::Rating) {
    enqueue(id, title, preview, rating, false);
}

fn enqueue(id: &str, title: &str, preview: Option<PathBuf>, rating: wallora_library::Rating, trial: bool) {
    if !settings::Content::load().allows(id, title, rating) { return; }
    let fresh = with(|i| {
        if trial { i.trials.insert(id.to_owned()); }
        match i.items.iter_mut().find(|it| it.id == id) {
            // Failed before: asked again.
            Some(it) if matches!(it.progress, Progress::Failed(_)) => it.progress = Progress::Queued,
            Some(_) => return false,
            None => i.items.push(Item { id: id.to_owned(), title: title.to_owned(), preview, rating, progress: Progress::Queued }),
        }
        true
    });
    if fresh {
        crate::journal::info(format!("download asked: {title} ({id})"));
        next();
    }
    if fresh || trial { changed(); }
}

/// Downloads like `get`, then the wallpaper is tried on the desktop once it has come: the app
/// asks whether to keep it (see `take_trial`).
pub fn get_and_try(id: &str, title: &str, preview: Option<PathBuf>, rating: wallora_library::Rating) {
    enqueue(id, title, preview, rating, true);
}

/// Whether `id` was asked with « Télécharger et essayer »; asked once: the mark is taken off.
pub fn take_trial(id: &str) -> bool {
    with(|i| i.trials.remove(id))
}

/// Whether `id`, on its way, will be tried on the desktop once it has come.
pub fn is_trial(id: &str) -> bool {
    with(|i| i.trials.contains(id))
}

/// Stops the download of `id` (or takes it out of the queue). The other wallpapers of the same
/// run are asked again.
pub fn cancel(id: &str) {
    let run = with(|i| {
        i.items.retain(|it| it.id != id);
        i.trials.remove(id);
        if i.run.as_ref().is_some_and(|r| r.ids.iter().any(|r| r == id)) {
            i.question = None;
            i.run.take()
        } else {
            None
        }
    });
    if let Some(run) = run {
        run.download.cancel();
        with(|i| {
            for it in &mut i.items {
                if run.ids.contains(&it.id) && !run.over.contains(&it.id) {
                    it.progress = Progress::Queued;
                }
            }
        });
    }
    crate::journal::info(format!("download cancelled: {id}"));
    next();
    changed();
}

/// Gives Steam what it asked for (`Question`). An account name is kept in the settings.
pub fn answer(text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    match question() {
        Some(Question::Account) => {
            if !workshop::plausible_account(text) {
                fail_all(&tr("ce n'est pas un nom de compte Steam"));
                return;
            }
            let mut cfg = settings::load();
            cfg.insert("steamaccount".into(), text.into());
            settings::save(&cfg);
            with(|i| i.question = None);
            next();
        }
        Some(Question::Password | Question::GuardCode) => {
            with(|i| {
                if let Some(run) = &i.run {
                    run.download.answer(text);
                }
                i.question = None;
            });
        }
        Some(Question::Phone) | None => {}
    }
    changed();
}

/// Every wallpaper waiting is marked failed with `why` (nothing can start).
fn fail_all(why: &str) {
    with(|i| {
        i.question = None;
        for it in &mut i.items {
            if !matches!(it.progress, Progress::Failed(_)) {
                it.progress = Progress::Failed(why.to_owned());
            }
        }
    });
    crate::journal::warn(format!("downloads stopped: {why}"));
    changed();
}

fn account() -> String {
    settings::load().get("steamaccount").and_then(|v| v.as_str()).unwrap_or("").trim().to_owned()
}

/// steamcmd's logs: `content_log.txt` gives the size of each download, `workshop_log.txt` says
/// which wallpaper each download is.
fn log(name: &str) -> PathBuf {
    workshop::steamcmd_root(&workshop::steamcmd_home()).join("logs").join(name)
}

fn log_ends() -> (u64, u64) {
    let len = |name| std::fs::metadata(log(name)).map(|m| m.len()).unwrap_or(0);
    (len("content_log.txt"), len("workshop_log.txt"))
}

/// What a log holds after `from`.
fn log_after(name: &str, from: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut text = String::new();
    if let Ok(mut file) = std::fs::File::open(log(name))
        && file.seek(SeekFrom::Start(from)).is_ok()
    {
        let _ = file.take(4 << 20).read_to_string(&mut text);
    }
    text
}

/// The size of `id`'s download, from the logs written since the run started.
fn size_from_logs(id: &str, from: (u64, u64)) -> Option<u64> {
    stage_total(&log_after("content_log.txt", from.0), &log_after("workshop_log.txt", from.1), id)
}

/// « [2026-12-13 16:51:41] … »: the time a log line starts with, as written (it sorts).
fn stamp(line: &str) -> Option<&str> {
    line.strip_prefix('[')?.split(']').next()
}

/// The size of `id`'s download: the workshop log says when steamcmd began it (« … requested
/// item ID »), and the first « update started : … stage c/d » line of the content log from that
/// second on gives `d` (what ends up on the disk). Without that line, the last size written.
fn stage_total(content: &str, workshop_log: &str, id: &str) -> Option<u64> {
    let size = |l: &str| -> Option<u64> { l.split("stage ").nth(1)?.split('/').nth(1)?.split([' ', ',']).next()?.trim().parse().ok() };
    let started = content.lines().filter(|l| l.contains("update started"));
    let asked = format!("requested item {id} ");
    match workshop_log.lines().rev().find(|l| l.contains(&asked)).and_then(stamp) {
        Some(at) => started.filter(|l| stamp(l).is_some_and(|t| t >= at)).find_map(size),
        None => started.filter_map(size).next_back(),
    }
}

/// The bytes a folder really holds (steamcmd makes its files at their full size at once: their
/// length says nothing, the blocks written do).
fn bytes_in(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => bytes_in(&e.path()),
            Ok(m) => m.blocks() * 512,
            Err(_) => 0,
        })
        .sum()
}

/// Where steamcmd puts a wallpaper while it comes.
fn partial_dir(id: &str) -> PathBuf {
    workshop::steamcmd_install_dir().join("steamapps/workshop/downloads").join(wallora_library::APP_ID).join(id)
}

/// Starts a run for the wallpapers waiting, when none is going.
fn next() {
    if with(|i| i.run.is_some() || i.question.is_some()) { return; }
    let ids: Vec<String> = items().into_iter().filter(|it| it.progress == Progress::Queued).map(|it| it.id).collect();
    if ids.is_empty() {
        return;
    }
    // As Wallpaper Engine: when the Steam client runs, it downloads. steamcmd logs in with the
    // same account, which logs the client out (« Session Replaced », seen on 2026-12-13).
    if crate::steam::client_running() && crate::steam::api_library_present() && !with(|i| i.client_offline) {
        match Download::start_client(&ids) {
            Ok(d) => {
                begin(Rc::new(d), &ids, true);
                return;
            }
            Err(why) => crate::journal::warn(format!("the Steam client could not be asked to download: {why}")),
        }
    }
    with(|i| i.client_offline = false);
    if workshop::steamcmd().is_none() {
        fail_all(&tr("steamcmd n'est pas installé (Réglages → Steam)"));
        return;
    }
    let account = account();
    if account.is_empty() {
        with(|i| i.question = Some(Question::Account));
        changed();
        return;
    }
    let throttle = settings::load().get("downloadthrottle").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let download = match Download::start(&account, &ids, throttle) {
        Ok(d) => Rc::new(d),
        Err(why) => {
            fail_all(&trf("steamcmd n'a pas pu démarrer : {0}", &[why.as_str()]));
            return;
        }
    };
    begin(download, &ids, false);
}

/// Follows a run that has just started.
fn begin(download: Rc<Download>, ids: &[String], client: bool) {
    with(|i| {
        for it in &mut i.items {
            if ids.contains(&it.id) {
                it.progress = Progress::Connecting;
            }
        }
        i.run = Some(Run { download: download.clone(), ids: ids.to_vec(), over: HashSet::new(), log_from: log_ends(), refused: None, client, offline: false });
    });
    crate::journal::info(format!("{} started for {} wallpaper(s)", if client { "the Steam client" } else { "steamcmd" }, ids.len()));
    glib::timeout_add_local(Duration::from_millis(400), move || follow(&download));
}

/// One look at the run of `download`: what steamcmd said, how far the wallpaper got.
fn follow(download: &Rc<Download>) -> glib::ControlFlow {
    if !with(|i| i.run.as_ref().is_some_and(|r| Rc::ptr_eq(&r.download, download))) {
        return glib::ControlFlow::Break;
    }
    let mut came = Vec::new();
    for step in download.take() {
        match step {
            Step::Event(SteamcmdEvent::WantsPassword) => with(|i| i.question = Some(Question::Password)),
            Step::Event(SteamcmdEvent::WantsGuardCode) => with(|i| i.question = Some(Question::GuardCode)),
            Step::Event(SteamcmdEvent::WantsPhoneApproval) => with(|i| i.question = Some(Question::Phone)),
            Step::Event(SteamcmdEvent::LoggedIn) => with(|i| i.question = None),
            Step::Event(SteamcmdEvent::LoginRefused(why)) => with(|i| {
                if let Some(run) = &mut i.run {
                    run.refused = Some(crate::workshop::refusal(&why));
                }
            }),
            Step::Event(SteamcmdEvent::NoSavedLogin) => {}
            Step::Progress(id, done, total) => with(|i| {
                if let Some(it) = i.items.iter_mut().find(|it| it.id == id) {
                    it.progress = Progress::Downloading { done: done.min(total), total: Some(total) };
                }
            }),
            Step::Offline => with(|i| {
                i.client_offline = true;
                if let Some(run) = &mut i.run {
                    run.offline = true;
                }
            }),
            Step::Event(SteamcmdEvent::Downloaded(id)) => {
                with(|i| {
                    i.items.retain(|it| it.id != id);
                    if let Some(run) = &mut i.run {
                        run.over.insert(id.clone());
                    }
                });
                crate::journal::info(format!("downloaded: {id}"));
                came.push(id);
            }
            Step::Event(SteamcmdEvent::DownloadFailed(id, why)) => {
                with(|i| {
                    if let Some(it) = i.items.iter_mut().find(|it| it.id == id) {
                        it.progress = Progress::Failed(why.clone());
                    }
                    if let Some(run) = &mut i.run {
                        run.over.insert(id.clone());
                    }
                });
                crate::journal::warn(format!("download failed: {id}: {why}"));
            }
            Step::Finished(_) => {
                let run = with(|i| {
                    i.question = None;
                    i.run.take()
                });
                if let Some(run) = run.as_ref().filter(|r| r.offline) {
                    // The client is offline: the same wallpapers, by steamcmd.
                    crate::journal::info("the Steam client is offline: steamcmd downloads instead");
                    with(|i| {
                        for it in &mut i.items {
                            if run.ids.contains(&it.id) && !run.over.contains(&it.id) {
                                it.progress = Progress::Queued;
                            }
                        }
                    });
                } else if let Some(run) = run {
                    let why = run.refused.map(|r| trf("Steam a refusé la connexion : {0}", &[&r])).unwrap_or_else(|| tr("steamcmd s'est arrêté avant la fin"));
                    with(|i| {
                        for it in &mut i.items {
                            if run.ids.contains(&it.id) && !run.over.contains(&it.id) {
                                it.progress = Progress::Failed(why.clone());
                            }
                        }
                    });
                }
                arrive(&came);
                next();
                changed();
                return glib::ControlFlow::Break;
            }
        }
    }
    // The wallpaper on its way: the first of the run not over yet.
    with(|i| {
        let Some(run) = i.run.as_ref().filter(|r| !r.client) else { return };
        let Some(current) = run.ids.iter().find(|id| !run.over.contains(*id)).cloned() else { return };
        let (done, total) = (bytes_in(&partial_dir(&current)), size_from_logs(&current, run.log_from));
        if let Some(it) = i.items.iter_mut().find(|it| it.id == current)
            && (done > 0 || total.is_some())
        {
            it.progress = Progress::Downloading { done: total.map_or(done, |t| done.min(t)), total };
        }
    });
    arrive(&came);
    changed();
    glib::ControlFlow::Continue
}

fn arrive(ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let arrived = with(|i| i.arrived.clone());
    for id in ids {
        for f in &arrived {
            f(id);
        }
    }
}

/// « 319 Mo » / « 1,2 Go ».
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 { format!("{} Go", format!("{:.1}", mb / 1000.0).replace('.', ",")) } else { format!("{} Mo", mb.round() as u64) }
}

/// What a card says under its progress bar, and how full the bar is (none: it pulses).
pub fn describe(p: &Progress) -> (String, Option<f64>) {
    match p {
        Progress::Queued => (tr("En attente…"), Some(0.0)),
        Progress::Connecting => (tr("Connexion à Steam…"), None),
        Progress::Downloading { done, total: Some(total) } if *total > 0 => {
            let f = (*done as f64 / *total as f64).clamp(0.0, 0.99);
            (format!("{} % · {} / {}", (f * 100.0).floor() as u32, size(*done), size(*total)), Some(f))
        }
        Progress::Downloading { done, .. } => (size(*done), None),
        Progress::Failed(why) => (trf("Échec : {0}", &[why]), Some(0.0)),
    }
}

/// The progress drawn over a card's picture: a bar and a line, at its bottom.
#[derive(Clone)]
pub struct Badge {
    pub root: gtk::Box,
    bar: gtk::ProgressBar,
    label: gtk::Label,
}

impl Badge {
    pub fn new() -> Self {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).valign(gtk::Align::End).css_classes(["wallora-download"]).visible(false).build();
        let label = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).css_classes(["caption"]).build();
        let bar = gtk::ProgressBar::new();
        root.append(&label);
        root.append(&bar);
        Badge { root, bar, label }
    }

    /// Shows `p`, or nothing.
    pub fn show(&self, p: Option<&Progress>) {
        let Some(p) = p else {
            self.root.set_visible(false);
            return;
        };
        let (text, fraction) = describe(p);
        self.label.set_label(&text);
        self.label.set_tooltip_text(Some(&text));
        match fraction {
            Some(f) => self.bar.set_fraction(f),
            None => self.bar.pulse(),
        }
        self.root.set_visible(true);
    }
}

/// A picture with a badge over it.
pub fn over(picture: &impl IsA<gtk::Widget>, badge: &Badge) -> gtk::Overlay {
    let overlay = gtk::Overlay::builder().child(picture).build();
    overlay.add_overlay(&badge.root);
    overlay
}

/// What `Question` asks, for the panel.
pub fn question_text(q: Question) -> String {
    match q {
        Question::Account => tr("Ton nom de compte Steam, pour télécharger :"),
        Question::Password => trf("Steam demande le mot de passe du compte « {0} ». Il est donné à steamcmd ; Wallora ne l'enregistre pas.", &[&account()]),
        Question::GuardCode => tr("Steam demande un code Steam Guard (e-mail ou application Steam du téléphone) :"),
        Question::Phone => tr("Valide la connexion dans l'application Steam de ton téléphone."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_from_steamcmd_logs() {
        // As steamcmd wrote them on 2026-12-13 (two wallpapers, one after the other).
        let content = "[2026-12-13 16:51:41] AppID 431960 update started : download 0/908083168, store 0/0, reuse 0/0, delta 0/0, stage 0/910170727 \n[2026-12-13 16:51:42] other\n[2026-12-13 16:58:03] AppID 431960 update started : download 0/10, store 0/0, reuse 0/0, delta 0/0, stage 0/12\n";
        let workshop_log = "[2026-12-13 16:51:41] [AppID 431960] Starting Workshop download job (requested item 3840098421 )\n[2026-12-13 16:58:02] [AppID 431960] Starting Workshop download job (requested item 77 )\n";
        assert_eq!(stage_total(content, workshop_log, "3840098421"), Some(910_170_727));
        assert_eq!(stage_total(content, workshop_log, "77"), Some(12));
        // Not said yet for this one: nothing rather than another wallpaper's size.
        assert_eq!(stage_total(content, "[2026-12-13 17:00:00] [AppID 431960] Starting Workshop download job (requested item 5 )\n", "5"), None);
        // No workshop log: the last size written.
        assert_eq!(stage_total(content, "", "77"), Some(12));
        assert_eq!(stage_total("nothing here", "", "1"), None);
    }

    #[test]
    fn a_trial_is_asked_once() {
        with(|i| i.trials.insert("12".into()));
        assert!(is_trial("12"));
        assert!(take_trial("12"));
        // Taken: the next arrival of the same wallpaper is not tried again.
        assert!(!take_trial("12"));
        assert!(!is_trial("12"));
    }

    #[test]
    fn card_lines() {
        assert_eq!(size(319_000_000), "319 Mo");
        assert_eq!(size(1_234_000_000), "1,2 Go");
        let (text, f) = describe(&Progress::Downloading { done: 319_000_000, total: Some(910_000_000) });
        assert_eq!(text, "35 % · 319 Mo / 910 Mo");
        assert!((f.unwrap() - 0.35).abs() < 0.01);
        // Never shown full before steamcmd says it is there.
        assert_eq!(describe(&Progress::Downloading { done: 10, total: Some(10) }).1, Some(0.99));
        assert_eq!(describe(&Progress::Connecting).1, None);
    }
}
