//! The Workshop window: the Steam account's subscriptions, a collection's wallpapers, and
//! downloading them with steamcmd into Wallora's own folder.
//!
//! Subscribing goes through the running Steam client (`wallora-steam`); downloading goes through
//! steamcmd and needs neither the Steam client nor Wallpaper Engine installed.

use crate::collections;
use crate::settings;
use crate::steam::{self, Download, Failure, Step};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;
use wallora_library::steam::{self as workshop, SteamcmdEvent, WorkshopItem};

/// Called when wallpapers were added or subscriptions changed, with the ids subscribed to just now.
type Changed = Rc<dyn Fn(&[String])>;

/// Megabytes per second (the interface) to kilobits per second (steamcmd's `set_download_throttle`).
const KBIT_PER_MB: f64 = 8000.0;

struct State {
    /// Ids the Steam account is subscribed to.
    subscribed: HashSet<String>,
    /// Ids already on this disk (every source, hidden wallpapers included).
    present: HashSet<String>,
    /// The wallpapers of the collection looked up last.
    /// Wallpapers picked in the "Parcourir le Workshop" window, to download.
    asked: Vec<String>,
    collection: Vec<WorkshopItem>,
    /// Its title on the Workshop (the name a local collection made from it gets).
    collection_title: String,
    /// Mature wallpapers are hidden in the library: collections leave them out too.
    hide_mature: bool,
    download: Option<Running>,
    /// The question (password, code) on screen, to take it away when the download stops.
    question: Option<adw::AlertDialog>,
}

/// A download in progress and how far it got.
struct Running {
    download: Rc<Download>,
    total: usize,
    done: usize,
    failed: Vec<String>,
    refused: Option<String>,
}

#[derive(Clone)]
struct Widgets {
    dialog: adw::Dialog,
    asked: adw::ActionRow,
    get_asked: gtk::Button,
    subscriptions: adw::ActionRow,
    get_missing: gtk::Button,
    entry: adw::EntryRow,
    found: adw::ActionRow,
    /// "Collection locale": keeps what was found as one of the user's own collections.
    keep: adw::ActionRow,
    subscribe_all: gtk::Button,
    get_collection: gtk::Button,
    account: adw::EntryRow,
    throttle: adw::SpinRow,
    status: gtk::Label,
    progress: gtk::ProgressBar,
    cancel: gtk::Button,
}

const KEEP_HINT: &str = "Range ces fonds dans une collection de Wallora, à retrouver dans le menu de la bibliothèque. Rien n'est changé sur Steam.";

/// What keeping a Workshop collection as a local one did.
fn kept(name: &str, created: bool, added: usize, on_disk: usize) -> String {
    let what = match (created, added) {
        (true, n) => format!("Collection « {name} » créée : {}", count(n, "fond", "fonds")),
        (false, 0) => format!("La collection « {name} » avait déjà tous ces fonds"),
        (false, n) => format!("Collection « {name} » complétée : {} de plus", count(n, "fond", "fonds")),
    };
    format!("{what}. {on_disk} sur ce disque pour l'instant ; les autres apparaîtront une fois téléchargés.")
}

/// "1 fond" / "3 fonds": `one` when n is 1, else `many`.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The subscribed ids that are not on this disk yet, in a stable order.
fn missing(subscribed: &HashSet<String>, present: &HashSet<String>) -> Vec<String> {
    let mut ids: Vec<String> = subscribed.difference(present).cloned().collect();
    ids.sort();
    ids
}

/// The wallpapers of a collection Wallora acts on, and how many mature ones were left out.
fn wanted(items: &[WorkshopItem], hide_mature: bool) -> (Vec<&WorkshopItem>, usize) {
    let kept: Vec<&WorkshopItem> = items.iter().filter(|i| !hide_mature || i.rating() == wallora_library::Rating::Everyone).collect();
    let left_out = items.len() - kept.len();
    (kept, left_out)
}

/// Steam's reason for refusing a login, in French.
fn refusal(why: &str) -> String {
    match why {
        "Invalid Password" => "mot de passe refusé".into(),
        "Rate Limit Exceeded" => "trop d'essais, Steam demande d'attendre avant de réessayer".into(),
        "Invalid Login Auth Code" | "Two-factor code mismatch" => "code Steam Guard refusé".into(),
        "Account Logon Denied" | "Account Login Denied Need Two Factor" => "Steam demande un code Steam Guard".into(),
        other => other.to_owned(),
    }
}

fn ids_on_disk() -> HashSet<String> {
    let mut ids: HashSet<String> = wallora_library::scan().into_iter().map(|w| w.id).collect();
    // Downloaded by steamcmd but not readable as a wallpaper (yet): still not to download again.
    if let Ok(entries) = std::fs::read_dir(wallora_library::wallora_workshop_dir()) {
        ids.extend(entries.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()));
    }
    ids
}

/// Opens the Workshop window over `parent`. `on_library_change` runs each time wallpapers were
/// added to the disk or the subscriptions changed, with the ids subscribed to just now (Steam's
/// own list on disk follows a moment later). `asked`: wallpapers to download at once (picked in
/// the "Parcourir le Workshop" window).
pub fn open(parent: &impl IsA<gtk::Widget>, asked: Vec<String>, on_library_change: impl Fn(&[String]) + 'static) {
    let cfg = settings::load();
    let state = Rc::new(RefCell::new(State {
        subscribed: workshop::subscriptions(),
        present: ids_on_disk(),
        asked,
        collection: Vec::new(),
        collection_title: String::new(),
        hide_mature: !settings::Content::load().show_mature,
        download: None,
        question: None,
    }));
    let on_library_change: Changed = Rc::new(on_library_change);

    let page = adw::PreferencesPage::new();

    // --- picked in the browse window ---
    let group = adw::PreferencesGroup::builder().title("Fonds choisis").visible(!state.borrow().asked.is_empty()).build();
    let asked_row = adw::ActionRow::builder().build();
    let get_asked = gtk::Button::builder().label("Télécharger").valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
    asked_row.add_suffix(&get_asked);
    group.add(&asked_row);
    page.add(&group);

    // --- subscriptions ---
    let group = adw::PreferencesGroup::builder().title("Abonnements Steam").description("Les fonds auxquels ton compte Steam est abonné sur le Workshop de Wallpaper Engine.").build();
    let subscriptions = adw::ActionRow::builder().build();
    let get_missing = gtk::Button::builder().label("Télécharger").valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
    subscriptions.add_suffix(&get_missing);
    group.add(&subscriptions);
    page.add(&group);

    // --- collection ---
    let group = adw::PreferencesGroup::builder().title("Collection ou fond").description("Colle le numéro ou l'adresse d'une collection ou d'un fond du Workshop, puis « Chercher ».").build();
    let entry = adw::EntryRow::builder().title("Numéro ou adresse du Workshop").build();
    let search = gtk::Button::builder().label("Chercher").valign(gtk::Align::Center).build();
    entry.add_suffix(&search);
    let found = adw::ActionRow::builder().visible(false).build();
    let subscribe_all = gtk::Button::builder().label("S'abonner à tout").valign(gtk::Align::Center).build();
    let get_collection = gtk::Button::builder().label("Télécharger").valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
    found.add_suffix(&subscribe_all);
    found.add_suffix(&get_collection);
    group.add(&entry);
    group.add(&found);
    let keep = adw::ActionRow::builder().title("Collection locale").subtitle(KEEP_HINT).visible(false).build();
    let keep_button = gtk::Button::builder().label("Garder").valign(gtk::Align::Center).build();
    keep.add_suffix(&keep_button);
    group.add(&keep);
    page.add(&group);

    // --- download ---
    let group = adw::PreferencesGroup::builder()
        .title("Téléchargement")
        .description("Wallora télécharge avec steamcmd, l'outil de Valve, dans son propre dossier : Steam n'a pas besoin d'être lancé. Ton compte doit posséder Wallpaper Engine. Le mot de passe est donné à steamcmd, Wallora ne l'enregistre jamais.")
        .build();
    let account = adw::EntryRow::builder().title("Nom de compte Steam").text(cfg.get("steamaccount").and_then(|v| v.as_str()).unwrap_or("")).build();
    let throttle_now = cfg.get("downloadthrottle").and_then(|v| v.as_f64()).unwrap_or(0.0) / KBIT_PER_MB;
    let throttle = adw::SpinRow::builder()
        .title("Limite de débit")
        .subtitle("En Mo par seconde ; 0 = sans limite")
        .digits(1)
        .adjustment(&gtk::Adjustment::new(throttle_now, 0.0, 100.0, 0.5, 5.0, 0.0))
        .build();
    let status = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).css_classes(["dim-label"]).build();
    let progress = gtk::ProgressBar::builder().visible(false).valign(gtk::Align::Center).build();
    let cancel = gtk::Button::builder().label("Annuler").visible(false).valign(gtk::Align::Center).build();
    let state_box = gtk::Box::builder().spacing(12).margin_top(12).build();
    state_box.append(&status);
    state_box.append(&progress);
    state_box.append(&cancel);
    group.add(&account);
    group.add(&throttle);
    group.add(&state_box);
    page.add(&group);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    let dialog = adw::Dialog::builder().title("Workshop").content_width(620).content_height(640).child(&toolbar).build();

    let w = Widgets { dialog, asked: asked_row, get_asked, subscriptions, get_missing, entry, found, keep, subscribe_all, get_collection, account, throttle, status, progress, cancel };
    if workshop::steamcmd().is_none() {
        w.status.set_label("steamcmd n'est pas installé : le téléchargement est indisponible (paquet « steamcmd » de ta distribution, ou tools/download-test-base.sh qui l'installe).");
    }
    refresh(&w, &state.borrow());

    {
        let (w2, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
        w.get_asked.connect_clicked(move |_| {
            let ids = {
                let s = state.borrow();
                still_to_get(&s.asked, &s.present)
            };
            start_download(&w2, &state, ids, &changed);
        });
    }
    {
        let (w2, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
        w.get_missing.connect_clicked(move |_| {
            let ids = {
                let s = state.borrow();
                missing(&s.subscribed, &s.present)
            };
            start_download(&w2, &state, ids, &changed);
        });
    }
    {
        let (w2, state) = (w.clone(), state.clone());
        w.entry.connect_entry_activated(move |entry| look_up(&w2, &state, &entry.text()));
    }
    {
        let (w2, state) = (w.clone(), state.clone());
        search.connect_clicked(move |_| look_up(&w2, &state, &w2.entry.text()));
    }
    {
        let (w2, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
        w.get_collection.connect_clicked(move |_| {
            let ids = {
                let s = state.borrow();
                let mut ids: Vec<String> = wanted(&s.collection, s.hide_mature).0.into_iter().filter(|i| !s.present.contains(&i.id)).map(|i| i.id.clone()).collect();
                ids.sort();
                ids
            };
            start_download(&w2, &state, ids, &changed);
        });
    }
    {
        let (w2, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
        w.subscribe_all.connect_clicked(move |button| {
            let ids: Vec<String> = {
                let s = state.borrow();
                wanted(&s.collection, s.hide_mature).0.into_iter().filter(|i| !s.subscribed.contains(&i.id)).map(|i| i.id.clone()).collect()
            };
            if ids.is_empty() {
                return;
            }
            button.set_sensitive(false);
            w2.found.set_subtitle(&format!("Abonnement à {}…", count(ids.len(), "fond", "fonds")));
            let (w3, state, changed) = (w2.clone(), state.clone(), changed.clone());
            glib::spawn_future_local(async move {
                let mut args = vec!["subscribe".to_owned()];
                args.extend(ids);
                let result = gio::spawn_blocking(move || steam::helper(&args)).await.unwrap_or_else(|_| Err(Failure::Other("arrêt inattendu".into())));
                let (output, note) = match result {
                    Ok(output) => (output, None),
                    Err(Failure::Partial(output)) => (output, Some(Failure::Partial(String::new()).message())),
                    Err(failure) => (String::new(), Some(failure.message())),
                };
                let (done, failed) = workshop::parse_changes(&output);
                let added = done.len();
                state.borrow_mut().subscribed.extend(done.iter().cloned());
                refresh(&w3, &state.borrow());
                let mut text = format!("{} ajouté{}", count(added, "abonnement", "abonnements"), if added == 1 { "" } else { "s" });
                if !failed.is_empty() {
                    text.push_str(&format!(", {} refusé{}", failed.len(), if failed.len() == 1 { "" } else { "s" }));
                }
                if let Some(note) = note {
                    text = if added == 0 && failed.is_empty() { note } else { format!("{text}. {note}") };
                }
                w3.found.set_subtitle(&text);
                if added > 0 {
                    changed(&done);
                }
            });
        });
    }
    {
        // Keeps what was found as a local collection (completed when it exists already).
        let (w2, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
        keep_button.connect_clicked(move |_| {
            let (title, ids, on_disk) = {
                let s = state.borrow();
                let ids: Vec<String> = wanted(&s.collection, s.hide_mature).0.into_iter().map(|i| i.id.clone()).collect();
                let on_disk = ids.iter().filter(|id| s.present.contains(*id)).count();
                (s.collection_title.clone(), ids, on_disk)
            };
            let mut all = collections::load();
            match collections::add_all(&mut all, &title, &ids) {
                Ok((name, created, added)) => {
                    collections::save(&all);
                    w2.keep.set_subtitle(&glib::markup_escape_text(&kept(&name, created, added, on_disk)));
                    changed(&[]);
                }
                Err(e) => w2.keep.set_subtitle(e.message()),
            }
        });
    }
    {
        let state = state.clone();
        let w2 = w.clone();
        w.cancel.connect_clicked(move |_| {
            stop(&state);
            finished(&w2, "Téléchargement annulé.");
            refresh(&w2, &state.borrow());
        });
    }
    {
        // Closing the window stops a download in progress: nothing keeps running unseen.
        let state = state.clone();
        w.dialog.connect_closed(move |_| stop(&state));
    }
    w.dialog.present(Some(parent));
    // Wallpapers picked in the browse window: downloaded at once when the account is known
    // (without it, the line "Fonds choisis" waits for the name to be written).
    let ids = {
        let s = state.borrow();
        still_to_get(&s.asked, &s.present)
    };
    if !ids.is_empty() && workshop::steamcmd().is_some() && !w.account.text().trim().is_empty() {
        start_download(&w, &state, ids, &on_library_change);
    }
}

/// The wallpapers asked for that are not on this disk yet, each once.
fn still_to_get(asked: &[String], present: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    asked.iter().filter(|id| !present.contains(*id) && seen.insert((*id).clone())).cloned().collect()
}

/// Updates the rows and buttons from the state.
fn refresh(w: &Widgets, s: &State) {
    let can_download = workshop::steamcmd().is_some() && s.download.is_none();
    let absent = missing(&s.subscribed, &s.present).len();
    w.subscriptions.set_title(&count(s.subscribed.len(), "abonnement", "abonnements"));
    w.subscriptions.set_subtitle(&match (s.subscribed.len(), absent) {
        (0, _) => "Aucun abonnement trouvé pour les comptes Steam de cette machine.".to_owned(),
        (_, 0) => "Tous sont déjà sur ce disque.".to_owned(),
        (_, 1) => "1 n'est pas encore sur ce disque.".to_owned(),
        (_, n) => format!("{n} ne sont pas encore sur ce disque."),
    });
    w.get_missing.set_sensitive(can_download && absent > 0);
    let to_get = still_to_get(&s.asked, &s.present).len();
    w.asked.set_title(&count(s.asked.len(), "fond choisi dans le Workshop", "fonds choisis dans le Workshop"));
    w.asked.set_subtitle(&match to_get {
        0 => "Déjà sur ce disque.".to_owned(),
        n => format!("{} à télécharger.", count(n, "fond", "fonds")),
    });
    w.get_asked.set_sensitive(can_download && to_get > 0);

    let (kept, _) = wanted(&s.collection, s.hide_mature);
    let to_get = kept.iter().filter(|i| !s.present.contains(&i.id)).count();
    let to_subscribe = kept.iter().filter(|i| !s.subscribed.contains(&i.id)).count();
    w.get_collection.set_sensitive(can_download && to_get > 0);
    w.keep.set_visible(!kept.is_empty());
    w.subscribe_all.set_sensitive(to_subscribe > 0);
}

/// What a collection holds, for the row under the entry.
fn collection_summary(s: &State) -> String {
    let (kept, left_out) = wanted(&s.collection, s.hide_mature);
    let on_disk = kept.iter().filter(|i| s.present.contains(&i.id)).count();
    let subscribed = kept.iter().filter(|i| s.subscribed.contains(&i.id)).count();
    let mut text = format!("{} · {on_disk} déjà sur ce disque · {subscribed} déjà en abonnement", count(kept.len(), "fond", "fonds"));
    if left_out > 0 {
        text.push_str(&format!(" · {left_out} au contenu mature laissé{} de côté (masqué dans les Réglages)", if left_out == 1 { "" } else { "s" }));
    }
    text
}

/// Asks Steam what the collection named in `text` holds.
fn look_up(w: &Widgets, state: &Rc<RefCell<State>>, text: &str) {
    w.found.set_visible(true);
    w.keep.set_subtitle(KEEP_HINT);
    state.borrow_mut().collection.clear();
    refresh(w, &state.borrow());
    let Some(id) = workshop::workshop_id(text) else {
        w.found.set_title("Numéro introuvable");
        w.found.set_subtitle("Il faut un numéro, ou une adresse du Workshop qui contient « id=… ».");
        return;
    };
    w.found.set_title(&format!("Workshop {id}"));
    w.found.set_subtitle("Question posée à Steam…");
    let (w, state) = (w.clone(), state.clone());
    glib::spawn_future_local(async move {
        let ask = |command: &str| {
            let args = vec![command.to_owned(), id.to_string()];
            gio::spawn_blocking(move || steam::helper(&args))
        };
        let mut result = ask("collection").await.unwrap_or_else(|_| Err(Failure::Other("arrêt inattendu".into())));
        // Not a collection: the number of one wallpaper, shown as a list of one.
        if matches!(result, Err(Failure::Partial(_))) {
            let single = ask("details").await.unwrap_or_else(|_| Err(Failure::Other("arrêt inattendu".into())));
            if let Some(item) = single.as_deref().ok().and_then(single_wallpaper) {
                result = Ok(format!("collection {id}\t{}\n{}", item.title, single.unwrap_or_default()));
            } else if !matches!(single, Ok(_) | Err(Failure::Partial(_))) {
                result = single;
            }
        }
        match result {
            Ok(output) => {
                let title = output.lines().find_map(workshop::parse_collection_title).unwrap_or_else(|| id.to_string());
                {
                    let mut s = state.borrow_mut();
                    s.collection = output.lines().filter_map(WorkshopItem::parse).filter(|i| !i.collection).collect();
                    s.collection_title = title.clone();
                }
                w.found.set_title(&glib::markup_escape_text(&title));
                w.found.set_subtitle(&collection_summary(&state.borrow()));
            }
            Err(Failure::Partial(_)) => {
                w.found.set_title(&format!("{id} : rien trouvé"));
                w.found.set_subtitle("Steam ne montre ni collection ni fond sous ce numéro (supprimé, privé, ou d'un autre jeu).");
            }
            Err(failure) => {
                w.found.set_title("Steam n'a pas répondu");
                w.found.set_subtitle(&failure.message());
            }
        }
        refresh(&w, &state.borrow());
    });
}

/// The wallpaper described by the output of `wallora-steam details <id>`, when it is one.
fn single_wallpaper(output: &str) -> Option<WorkshopItem> {
    output.lines().filter_map(WorkshopItem::parse).find(|i| !i.collection)
}

/// Stops the download in progress, if any, and takes its pending question off the screen.
fn stop(state: &Rc<RefCell<State>>) {
    let (running, question) = {
        let mut s = state.borrow_mut();
        (s.download.take(), s.question.take())
    };
    if let Some(running) = running {
        running.download.cancel();
    }
    // Closed after the state is released: closing answers "cancel", which looks at the state.
    if let Some(question) = question {
        question.close();
    }
}

/// Ends the progress display with a last sentence.
fn finished(w: &Widgets, text: &str) {
    w.status.set_label(text);
    w.progress.set_visible(false);
    w.cancel.set_visible(false);
}

/// Asks for a line steamcmd is waiting for; an empty answer or "Annuler" stops the download.
fn ask(w: &Widgets, state: &Rc<RefCell<State>>, heading: &str, body: &str, secret: bool) {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    let field: gtk::Widget = if secret {
        gtk::PasswordEntry::builder().show_peek_icon(true).activates_default(true).build().upcast()
    } else {
        gtk::Entry::builder().activates_default(true).build().upcast()
    };
    dialog.set_extra_child(Some(&field));
    dialog.add_responses(&[("cancel", "Annuler"), ("ok", "Valider")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    state.borrow_mut().question = Some(dialog.clone());
    let (w2, state) = (w.clone(), state.clone());
    dialog.connect_response(None, move |_, response| {
        state.borrow_mut().question = None;
        // The download ended or was cancelled while the question was up: nothing to answer.
        if state.borrow().download.is_none() {
            return;
        }
        let text = field.clone().dynamic_cast::<gtk::Editable>().map(|e| e.text().to_string()).unwrap_or_default();
        if response == "ok" && !text.is_empty() {
            if let Some(running) = &state.borrow().download {
                running.download.answer(&text);
            }
            w2.status.set_label("Connexion à Steam…");
        } else {
            stop(&state);
            finished(&w2, "Connexion annulée : rien n'a été téléchargé.");
            refresh(&w2, &state.borrow());
        }
    });
    dialog.present(Some(&w.dialog));
}

/// Downloads `ids` with steamcmd, showing how it goes.
fn start_download(w: &Widgets, state: &Rc<RefCell<State>>, ids: Vec<String>, on_library_change: &Changed) {
    if ids.is_empty() || state.borrow().download.is_some() {
        return;
    }
    let account = w.account.text().trim().to_owned();
    if account.is_empty() {
        w.status.set_label("Écris d'abord ton nom de compte Steam ci-dessus.");
        w.account.grab_focus();
        return;
    }
    let throttle = (w.throttle.value() * KBIT_PER_MB).round().max(0.0) as u32;
    let mut cfg = settings::load();
    cfg.insert("steamaccount".into(), account.clone().into());
    cfg.insert("downloadthrottle".into(), throttle.into());
    settings::save(&cfg);

    let download = match Download::start(&account, &ids, throttle) {
        Ok(d) => Rc::new(d),
        Err(why) => {
            w.status.set_label(&format!("steamcmd n'a pas pu démarrer : {why}"));
            return;
        }
    };
    state.borrow_mut().download = Some(Running { download: download.clone(), total: ids.len(), done: 0, failed: Vec::new(), refused: None });
    w.status.set_label("Connexion à Steam…");
    w.progress.set_fraction(0.0);
    w.progress.set_visible(true);
    w.cancel.set_visible(true);
    refresh(w, &state.borrow());

    let (w, state, changed) = (w.clone(), state.clone(), on_library_change.clone());
    glib::timeout_add_local(Duration::from_millis(150), move || {
        // Cancelled, or replaced by a newer download: this watcher has nothing left to follow.
        if !state.borrow().download.as_ref().is_some_and(|r| Rc::ptr_eq(&r.download, &download)) {
            return glib::ControlFlow::Break;
        }
        for step in download.take() {
            match step {
                Step::Event(SteamcmdEvent::NoSavedLogin) => w.status.set_label("Pas de connexion enregistrée pour ce compte."),
                Step::Event(SteamcmdEvent::WantsPassword) => {
                    w.status.set_label("Steam demande ton mot de passe.");
                    ask(&w, &state, "Mot de passe Steam", &format!("Pour le compte « {account} ». Il est donné à steamcmd ; Wallora ne l'enregistre pas."), true);
                }
                Step::Event(SteamcmdEvent::WantsGuardCode) => {
                    w.status.set_label("Steam demande un code Steam Guard.");
                    ask(&w, &state, "Code Steam Guard", "Le code reçu par e-mail, ou celui affiché par l'application Steam de ton téléphone.", false);
                }
                Step::Event(SteamcmdEvent::WantsPhoneApproval) => w.status.set_label("Valide la connexion dans l'application Steam de ton téléphone."),
                Step::Event(SteamcmdEvent::LoggedIn) => {
                    let total = state.borrow().download.as_ref().map_or(0, |r| r.total);
                    w.status.set_label(&format!("Connecté. Téléchargement de {}…", count(total, "fond", "fonds")));
                }
                Step::Event(SteamcmdEvent::LoginRefused(why)) => {
                    if let Some(r) = state.borrow_mut().download.as_mut() {
                        r.refused = Some(refusal(&why));
                    }
                }
                Step::Event(SteamcmdEvent::Downloaded(id)) => {
                    let mut s = state.borrow_mut();
                    s.present.insert(id);
                    if let Some(r) = s.download.as_mut() {
                        r.done += 1;
                        w.progress.set_fraction((r.done + r.failed.len()) as f64 / r.total.max(1) as f64);
                        w.status.set_label(&format!("{} / {} téléchargés", r.done, r.total));
                    }
                }
                Step::Event(SteamcmdEvent::DownloadFailed(id, _)) => {
                    if let Some(r) = state.borrow_mut().download.as_mut() {
                        r.failed.push(id);
                        w.progress.set_fraction((r.done + r.failed.len()) as f64 / r.total.max(1) as f64);
                    }
                }
                Step::Finished(_) => {
                    let Some(r) = state.borrow_mut().download.take() else { return glib::ControlFlow::Break };
                    stop(&state);
                    let text = match (&r.refused, r.done, r.failed.len()) {
                        (Some(why), 0, _) => format!("Steam a refusé la connexion : {why}."),
                        (_, done, 0) if done == r.total => format!("{} téléchargé{}.", count(done, "fond", "fonds"), if done == 1 { "" } else { "s" }),
                        (_, done, failed) => format!("{done} / {} téléchargés, {failed} en échec, {} non traités.", r.total, r.total - done - failed),
                    };
                    finished(&w, &text);
                    state.borrow_mut().present = ids_on_disk();
                    refresh(&w, &state.borrow());
                    if !state.borrow().collection.is_empty() {
                        w.found.set_subtitle(&collection_summary(&state.borrow()));
                    }
                    if r.done > 0 {
                        changed(&[]);
                    }
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, tags: &[&str]) -> WorkshopItem {
        WorkshopItem { id: id.into(), collection: false, children: 0, tags: tags.iter().map(|t| t.to_string()).collect(), title: id.into() }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|i| i.to_string()).collect()
    }

    #[test]
    fn what_is_left_to_download() {
        assert_eq!(missing(&set(&["3", "1", "2"]), &set(&["2", "9"])), ["1", "3"]);
        assert!(missing(&set(&["1"]), &set(&["1"])).is_empty());
    }

    #[test]
    fn mature_wallpapers_of_a_collection_follow_the_library_setting() {
        let items = [item("1", &["Scene", "Everyone"]), item("2", &["Questionable"]), item("3", &["Mature", "Anime"]), item("4", &["Scene"])];
        let (kept, left_out) = wanted(&items, true);
        assert_eq!(kept.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["1", "4"]);
        assert_eq!(left_out, 2);
        let (kept, left_out) = wanted(&items, false);
        assert_eq!((kept.len(), left_out), (4, 0));
    }

    #[test]
    fn a_number_can_name_one_wallpaper() {
        let one = single_wallpaper("item 12\twallpaper\t0\tScene,Everyone\tBMO\n").unwrap();
        assert_eq!((one.id.as_str(), one.title.as_str()), ("12", "BMO"));
        assert!(single_wallpaper("item 12\tcollection\t3\t\tMine\n").is_none());
        assert!(single_wallpaper("").is_none());
    }

    #[test]
    fn wallpapers_asked_for() {
        let asked: Vec<String> = ["5", "1", "5", "7"].iter().map(|i| i.to_string()).collect();
        assert_eq!(still_to_get(&asked, &set(&["1"])), ["5", "7"]);
        assert!(still_to_get(&asked, &set(&["1", "5", "7"])).is_empty());
    }

    #[test]
    fn keeping_a_collection() {
        assert_eq!(kept("Anime", true, 88, 1), "Collection « Anime » créée : 88 fonds. 1 sur ce disque pour l'instant ; les autres apparaîtront une fois téléchargés.");
        assert!(kept("Anime", false, 0, 88).starts_with("La collection « Anime » avait déjà tous ces fonds."));
        assert!(kept("Anime", false, 1, 3).starts_with("Collection « Anime » complétée : 1 fond de plus."));
    }

    #[test]
    fn sentences() {
        assert_eq!(count(1, "fond", "fonds"), "1 fond");
        assert_eq!(count(0, "fond", "fonds"), "0 fonds");
        assert_eq!(refusal("Invalid Password"), "mot de passe refusé");
        assert_eq!(refusal("Something New"), "Something New");
        let state = State { subscribed: set(&["1"]), present: set(&["1", "4"]), asked: Vec::new(), collection: vec![item("1", &["Everyone"]), item("3", &["Mature"]), item("4", &[])], collection_title: String::new(), hide_mature: true, download: None, question: None };
        assert_eq!(collection_summary(&state), "2 fonds · 2 déjà sur ce disque · 1 déjà en abonnement · 1 au contenu mature laissé de côté (masqué dans les Réglages)");
    }
}
