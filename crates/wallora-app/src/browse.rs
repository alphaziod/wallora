//! The "Workshop" page of the main window: Wallpaper Engine's Workshop as a grid, laid out like
//! the library (search row, cards, details panel), with an order and a type, page by page. A
//! wallpaper picked there can be subscribed to, downloaded or filed in one of the user's
//! collections. The page also leads to the subscriptions.
//!
//! The list comes from the running Steam client (`wallora-steam browse`); the preview pictures are
//! fetched from Steam's picture servers and kept in the cache folder.

use crate::collections;
use crate::downloads::{self, Progress, Question};
use crate::i18n::{tr, trf};
use crate::settings;
use crate::filters::{self, Filter};
use crate::steam::{self, Failure};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use wallora_library::Rating;
use wallora_library::steam::{self as workshop, WorkshopItem, WorkshopPage};

/// How much of a preview is fetched first. Most previews are animated GIFs of about a megabyte;
/// their first picture, the only one a card shows, sits in the first tens of kilobytes.
const PREVIEW_START: u64 = 128 * 1024;
/// A still preview (never a GIF) larger than `PREVIEW_START` is fetched whole, up to this size.
const PREVIEW_MAX: u64 = 2 * 1024 * 1024;
/// Longest side asked of Steam for a card: twice its width, for scaled screens. Steam scales
/// still pictures only; a GIF comes as the author made it (160 to 256 pixels for most).
const CARD_SIDE: u32 = 512;
/// Longest side asked for the details panel, fetched when a wallpaper is picked. Steam never
/// enlarges: most still previews are 860 to 900 pixels.
const PANEL_SIDE: u32 = 1024;
/// A card's preview is square, like nearly every Workshop preview, and shown whole.
const CARD_PICTURE: i32 = crate::CARD_W;

thread_local! {
    /// The progress drawn on the cards of the page shown, by wallpaper id.
    static BADGES: RefCell<std::collections::HashMap<String, downloads::Badge>> = RefCell::default();
    /// Counts the wallpapers shown in the details panel: a preview that arrives for an older
    /// pick is dropped.
    static PANEL_TURN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Called when subscriptions or collections changed, with the ids subscribed to just now.
pub type Changed = Rc<dyn Fn(&[String])>;
/// Called to open the subscriptions and downloads window over the given widget, with wallpapers
/// to download at once (none: just open it).
pub type Manage = Rc<dyn Fn(&gtk::Widget, Vec<String>)>;

/// Something to do again later (rebuilding the filters panel).
type Action = Rc<dyn Fn()>;

/// What the page asks of the main window.
#[derive(Clone)]
pub struct Hooks {
    pub changed: Changed,
    pub manage: Manage,
}

struct State {
    page: u32,
    pages: u32,
    items: Vec<(WorkshopItem, Option<String>)>,
    selected: Option<usize>,
    subscribed: HashSet<String>,
    /// Subscribed to from this page while the app runs: kept when Steam's list is read again
    /// before Steam has written them.
    subscribed_here: HashSet<String>,
    content: settings::Content,
    /// Counts the requests sent: an answer to an older one is dropped.
    request: u64,
}

#[derive(Clone)]
struct Widgets {
    /// The page itself.
    root: gtk::Stack,
    search: gtk::SearchEntry,
    sort: gtk::DropDown,
    /// "Filtres", with the number of boxes that differ from the defaults.
    filters: gtk::ToggleButton,
    status: gtk::Label,
    flow: gtk::FlowBox,
    /// The grid, or a page that says why there is nothing in it (Steam away, nothing found).
    results: gtk::Stack,
    empty: adw::StatusPage,
    previous: gtk::Button,
    next: gtk::Button,
    page: gtk::Label,
    side: adw::OverlaySplitView,
    picture: gtk::Picture,
    title: gtk::Label,
    tags: gtk::Label,
    place: gtk::Label,
    subscribe: gtk::Button,
    download: gtk::Button,
    /// Downloads, then puts it on the desktop and asks whether to keep it.
    try_it: gtk::Button,
    shelf: gtk::MenuButton,
    shelf_box: gtk::Box,
    steam_page: gtk::Button,
    note: gtk::Label,
    /// The download of the wallpaper picked: its progress, a way to stop it, and what Steam asks.
    fetch: Fetch,
}

/// The download part of the details panel.
#[derive(Clone)]
struct Fetch {
    root: gtk::Box,
    badge: downloads::Badge,
    cancel: gtk::Button,
    ask: gtk::Box,
    question: gtk::Label,
    secret: gtk::PasswordEntry,
    text: gtk::Entry,
    ok: gtk::Button,
    /// Said when the Steam client runs: steamcmd's login takes its session.
    kicked: gtk::Label,
}

impl Fetch {
    fn new() -> Self {
        let badge = downloads::Badge::new();
        badge.root.set_valign(gtk::Align::Start);
        let cancel = gtk::Button::builder().label(tr("Annuler le téléchargement")).css_classes(["flat"]).halign(gtk::Align::Start).build();
        let question = gtk::Label::builder().xalign(0.0).wrap(true).build();
        let secret = gtk::PasswordEntry::builder().show_peek_icon(true).activates_default(false).hexpand(true).build();
        let text = gtk::Entry::builder().hexpand(true).build();
        let ok = gtk::Button::builder().label(tr("Valider")).css_classes(["suggested-action"]).build();
        let line = gtk::Box::builder().spacing(6).build();
        line.append(&secret);
        line.append(&text);
        line.append(&ok);
        let ask = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).visible(false).build();
        ask.append(&question);
        ask.append(&line);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).visible(false).build();
        // The question first: it is what waits for the user.
        root.append(&ask);
        root.append(&badge.root);
        let kicked = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).label(tr("Pendant le téléchargement, Steam se déconnecte (steamcmd utilise ton compte). Ensuite, dans Steam : menu Steam → Passer en ligne.")).build();
        root.append(&kicked);
        root.append(&cancel);
        Fetch { root, badge, cancel, ask, question, secret, text, ok, kicked }
    }
}

/// "2 713 554": a count with its thousands apart (narrow no-break spaces).
fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// The line under a title: the tags that tell what the wallpaper is (not its size or approval).
fn tag_line(item: &WorkshopItem) -> String {
    let dull = ["Wallpaper", "Approved", "Everyone", "Questionable", "Mature", "Customizable", "Audio responsive"];
    let mut tags: Vec<String> = item.tags.iter().map(String::as_str).filter(|t| !dull.contains(t) && !t.contains(" x ") && !t.contains("resolution") && !t.contains("Definition")).take(4).map(|t| tr(filters::label(t).unwrap_or(t))).collect();
    if item.rating() != Rating::Everyone {
        tags.push(tr(item.rating().label()));
    }
    tags.join(" · ")
}

/// Where the preview pictures are kept (`$XDG_CACHE_HOME/wallora/workshop-previews`).
fn preview_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"))
        .join("wallora/workshop-previews")
}

/// Where the preview of `id` fetched at `side` pixels is kept.
pub fn preview_path(id: &str, side: &str) -> PathBuf {
    preview_dir().join(format!("{id}.{side}"))
}

/// Whether a partial answer (`Content-Range: bytes 0-131071/1009978`) holds the whole file.
fn is_whole(content_range: Option<&str>, received: usize) -> bool {
    let Some(total) = content_range.and_then(|r| r.rsplit('/').next()).and_then(|t| t.trim().parse::<usize>().ok()) else { return true };
    received >= total
}

/// The address a redirect leads to, when it leads to one of Steam's picture servers:
/// the address comes from the Workshop, so a redirect elsewhere is refused. A relative answer
/// stays on the server that was asked.
fn redirect_address(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() {
        return None;
    }
    let target = if location.starts_with("//") {
        // A scheme-less answer names its own host: it is checked like any other.
        format!("https:{location}")
    } else if location.starts_with('/') {
        let (scheme, rest) = base.split_once("://")?;
        let origin = rest.split(['/', '?', '#']).next()?;
        format!("{scheme}://{origin}{location}")
    } else if location.contains("://") {
        location.to_owned()
    } else {
        // A relative answer: the folder of the address it answers.
        let (scheme, rest) = base.split_once("://")?;
        let origin = rest.split(['/', '?', '#']).next()?;
        let path = rest.split_once('/').map(|(_, path)| path).unwrap_or("");
        let path = path.split(['?', '#']).next().unwrap_or("");
        let folder = match path.rfind('/') { Some(at) => &path[..=at], None => "" };
        format!("{scheme}://{origin}/{folder}{location}")
    };
    workshop::preview_address(&target)
}

/// How many redirects a preview request may follow.
const MAX_REDIRECTS: usize = 3;

/// The answer to a request for a preview: the bytes, the `Content-Range` header when the
/// server sent one, and whether the answer was only a part of the picture.
struct Answer {
    bytes: Vec<u8>,
    range: Option<String>,
    partial: bool,
}

/// Asks Steam's picture server for `url` and follows the redirects it answers, but only to the
/// hosts Wallora knows: a redirect may point anywhere, so every destination is checked again
/// before the request is made there.
fn fetch_bytes(agent: &ureq::Agent, url: &str, range: Option<&str>) -> Option<Answer> {
    let mut url = url.to_owned();
    for hop in 0..=MAX_REDIRECTS {
        let mut request = agent.get(&url);
        if let Some(range) = range {
            request = request.header("Range", range);
        }
        let mut answer = request.call().ok()?;
        let status = answer.status();
        if status.is_redirection() {
            if hop == MAX_REDIRECTS {
                return None;
            }
            let location = answer.headers().get("location")?.to_str().ok()?;
            url = redirect_address(&url, location)?;
            continue;
        }
        let range = answer.headers().get("content-range").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let bytes = answer.body_mut().with_config().limit(PREVIEW_MAX).read_to_vec().ok()?;
        return Some(Answer { bytes, range, partial: status.as_u16() == 206 });
    }
    None
}

/// The preview picture of `id` at most `side` pixels on its longest side, fetched once from
/// `url` then read from the cache folder (`<id>.<side>`). Only the start of an animated preview
/// is fetched. Blocking: call it off the main thread.
fn fetch_preview(id: &str, url: &str, side: u32) -> Option<PathBuf> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let path = preview_dir().join(format!("{id}.{side}"));
    if path.metadata().is_ok_and(|m| m.len() > 0) {
        return Some(path);
    }
    let url = workshop::preview_address(url)?;
    // Steam's picture servers scale still pictures on request, the proportions kept.
    let small = format!("{url}{}imw={side}&imh={side}&ima=fit&impolicy=Letterbox&letterbox=false", if url.contains('?') { '&' } else { '?' });
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    // The redirects are followed by hand, so that each destination is checked before the
    // request is made there: ureq's own would send it to any host the answer names.
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).https_only(true).max_redirects(0).tls_config(tls).build().into();
    let answer = fetch_bytes(&agent, &small, Some(&format!("bytes=0-{}", PREVIEW_START - 1)))?;
    let mut bytes = answer.bytes;
    // A cut GIF still shows its first picture; a cut still picture shows nothing: fetched whole.
    if answer.partial && !is_whole(answer.range.as_deref(), bytes.len()) && !bytes.starts_with(b"GIF8") {
        bytes = fetch_bytes(&agent, &small, None)?.bytes;
    }
    if bytes.is_empty() {
        return None;
    }
    std::fs::create_dir_all(path.parent()?).ok()?;
    write_preview(&path, &bytes).ok()?;
    Some(path)
}

/// The preview picture, written in one step: the temporary file is created exclusively and
/// renamed over the target, so that a link left where it goes is never written through.
fn write_preview(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::atomic::write_atomic(path, bytes)
}

/// The picture kept at `path`: the first picture of a GIF (cut or not), else the whole picture.
fn preview_texture(path: &std::path::Path, blur: bool) -> Option<gdk::Texture> {
    use image::AnimationDecoder;
    let first_of_gif = || {
        let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let frame = image::codecs::gif::GifDecoder::new(file).ok()?.into_frames().next()?.ok()?.into_buffer();
        let (w, h) = frame.dimensions();
        let bytes = glib::Bytes::from_owned(frame.into_raw());
        Some(gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast::<gdk::Texture>())
    };
    let texture = first_of_gif().or_else(|| gdk::Texture::from_filename(path).ok())?;
    if blur { crate::blurred(&texture) } else { Some(texture) }
}

/// Whether the file at `path` is a GIF: Steam does not scale those, a larger one is the same.
fn is_gif(path: &std::path::Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"GIF8"
}

/// Shows the card-sized preview of `id` in `picture` once it is there.
fn show_preview(picture: &gtk::Picture, id: &str, url: Option<&str>, blur: bool) {
    picture.set_paintable(None::<&gdk::Paintable>);
    let Some(url) = url else { return };
    let (weak, id, url) = (picture.downgrade(), id.to_owned(), url.to_owned());
    glib::spawn_future_local(async move {
        let texture = gio::spawn_blocking(move || fetch_preview(&id, &url, CARD_SIDE).and_then(|path| preview_texture(&path, blur))).await.ok().flatten();
        if let (Some(picture), Some(texture)) = (weak.upgrade(), texture) {
            picture.set_paintable(Some(&texture));
        }
    });
}

/// Shows the preview of `id` in the details panel: the card's one at once (already fetched
/// for the grid), then the large one when it has come.
fn show_panel_preview(picture: &gtk::Picture, id: &str, url: Option<&str>, blur: bool) {
    let turn = PANEL_TURN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    picture.set_paintable(None::<&gdk::Paintable>);
    let Some(url) = url else { return };
    let (weak, id, url) = (picture.downgrade(), id.to_owned(), url.to_owned());
    let current = move || PANEL_TURN.with(|t| t.get()) == turn;
    glib::spawn_future_local(async move {
        let (small_id, small_url) = (id.clone(), url.clone());
        let small = gio::spawn_blocking(move || {
            let path = fetch_preview(&small_id, &small_url, CARD_SIDE)?;
            Some((is_gif(&path), preview_texture(&path, blur)?))
        })
        .await
        .ok()
        .flatten();
        let Some((gif, texture)) = small else { return };
        match weak.upgrade() {
            Some(picture) if current() => picture.set_paintable(Some(&texture)),
            _ => return,
        }
        if gif {
            return;
        }
        let large = gio::spawn_blocking(move || fetch_preview(&id, &url, PANEL_SIDE).and_then(|path| preview_texture(&path, blur))).await.ok().flatten();
        if let (Some(picture), Some(texture)) = (weak.upgrade(), large)
            && current()
        {
            picture.set_paintable(Some(&texture));
        }
    });
}

/// Removes the previews kept before they were named after their size (`<id>` alone, 384
/// pixels): they are fetched again, sharper, when needed.
fn forget_old_previews() {
    let Ok(entries) = std::fs::read_dir(preview_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let old = name.to_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if old && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether the wallpaper `id` is on the disk, in any library folder. Read on the disk each time:
/// a list made once kept « Déjà sur ce disque » for wallpapers deleted since (2026-12-13).
fn on_disk(id: &str) -> bool {
    !id.is_empty() && wallora_library::folders().iter().any(|(root, _)| root.join(id).join("project.json").is_file())
}

/// The Workshop page. Steam is asked for the first page only once the page is shown.
pub fn page(hooks: Hooks) -> (gtk::Widget, Action) {
    let content = settings::Content::load();
    std::thread::spawn(forget_old_previews);
    let state = Rc::new(RefCell::new(State {
        page: 1,
        pages: 1,
        items: Vec::new(),
        selected: None,
        subscribed: workshop::subscriptions(),
        subscribed_here: HashSet::new(),
        content,
        request: 0,
    }));

    // --- what to list: the same row as the library ---
    let filter = Rc::new(RefCell::new(Filter::from_settings(&settings::load())));
    let search = gtk::SearchEntry::builder().placeholder_text(tr("Rechercher dans le Workshop")).hexpand(true).search_delay(700).build();
    let sort_labels: Vec<String> = filters::SORTS.iter().map(|s| tr(s.0)).collect();
    let sort = gtk::DropDown::from_strings(&sort_labels.iter().map(String::as_str).collect::<Vec<_>>());
    sort.set_selected(filter.borrow().sort as u32);
    sort.set_tooltip_text(Some(&tr("Ordre de la liste")));
    let filters_shown = settings::load().get("workshopfilterpanel").and_then(|v| v.as_bool()).unwrap_or(true);
    let filters_button = gtk::ToggleButton::builder().active(filters_shown).tooltip_text(tr("Afficher ou cacher les filtres")).build();
    let subscriptions = gtk::Button::builder().label(tr("Abonnements")).tooltip_text(tr("Tes abonnements Steam, les collections du Workshop et les téléchargements")).build();
    let controls = gtk::Box::builder().spacing(12).margin_top(10).margin_start(12).margin_end(12).build();
    controls.append(&gtk::Label::builder().label(tr("Workshop")).css_classes(["title-2"]).build());
    controls.append(&filters_button);
    controls.append(&search);
    controls.append(&sort);
    // What follows is about the account, not about the list: set apart.
    controls.append(&gtk::Separator::builder().orientation(gtk::Orientation::Vertical).margin_top(6).margin_bottom(6).build());
    controls.append(&subscriptions);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).margin_start(12).margin_end(12).margin_top(6).css_classes(["dim-label", "caption"]).build();

    // --- Valve's library missing: ask before fetching it ---
    let missing = MissingSteamFiles::new();

    // --- the grid ---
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
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).hexpand(true).child(&flow).build();

    // --- the wallpaper picked: the same panel as the library's ---
    let shelf_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    let w = Widgets {
        root: gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build(),
        search,
        sort,
        filters: filters_button,
        status,
        flow,
        results: gtk::Stack::builder().vexpand(true).hexpand(true).build(),
        empty: adw::StatusPage::builder().icon_name("system-search-symbolic").css_classes(["compact"]).build(),
        previous: gtk::Button::builder().label(tr("Page précédente")).build(),
        next: gtk::Button::builder().label(tr("Page suivante")).build(),
        page: gtk::Label::builder().css_classes(["dim-label"]).build(),
        side: adw::OverlaySplitView::builder().sidebar_position(gtk::PackType::End).min_sidebar_width(320.0).max_sidebar_width(400.0).show_sidebar(false).build(),
        picture: gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).height_request(320).css_classes(["wallora-inspector-thumb"]).overflow(gtk::Overflow::Hidden).build(),
        title: gtk::Label::builder().xalign(0.0).wrap(true).selectable(true).css_classes(["title-3"]).build(),
        tags: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption"]).build(),
        place: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build(),
        subscribe: gtk::Button::builder().label(tr("S'abonner")).css_classes(["suggested-action", "pill"]).build(),
        download: gtk::Button::builder().label(tr("Télécharger")).css_classes(["pill"]).build(),
        try_it: gtk::Button::builder().label(tr("Télécharger et essayer")).tooltip_text(tr("Une fois téléchargé, il est mis sur ton bureau et Wallora te demande si tu le gardes. Plusieurs à la fois : ils passent l'un après l'autre.")).css_classes(["pill"]).build(),
        shelf: gtk::MenuButton::builder().label(tr("Ranger dans une collection")).css_classes(["flat", "wallora-inline"]).halign(gtk::Align::Start).popover(&gtk::Popover::builder().child(&shelf_box).build()).build(),
        shelf_box,
        steam_page: gtk::Button::builder().label(tr("Voir la page sur Steam")).css_classes(["flat"]).halign(gtk::Align::Start).build(),
        note: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build(),
        fetch: Fetch::new(),
    };
    let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    // Workshop previews are square: without the clamp the picture takes half the panel's height.
    let picture = adw::Clamp::builder().orientation(gtk::Orientation::Vertical).maximum_size(200).tightening_threshold(200).child(&w.picture).build();
    for widget in [picture.upcast_ref::<gtk::Widget>(), w.title.upcast_ref(), w.tags.upcast_ref(), w.place.upcast_ref(), w.subscribe.upcast_ref(), w.download.upcast_ref(), w.try_it.upcast_ref(), w.fetch.root.upcast_ref(), w.shelf.upcast_ref(), w.steam_page.upcast_ref(), w.note.upcast_ref()] {
        panel.append(widget);
    }

    let pager = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).margin_top(6).margin_bottom(10).build();
    pager.append(&w.previous);
    pager.append(&w.page);
    pager.append(&w.next);
    // Filters on the left, the grid and its pages next to them.
    let filters_place = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideRight).reveal_child(w.filters.is_active()).build();
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    // Nothing to show: a page in the middle that says why, and a way to ask again.
    let again = gtk::Button::builder().label(tr("Réessayer")).halign(gtk::Align::Center).css_classes(["pill"]).build();
    w.empty.set_child(Some(&again));
    w.results.add_named(&scroller, Some("grid"));
    w.results.add_named(&w.empty, Some("empty"));
    list.append(&w.results);
    list.append(&pager);
    // No pages to turn when there is nothing to show.
    w.results.connect_visible_child_name_notify(move |r| pager.set_visible(r.visible_child_name().as_deref() == Some("grid")));
    let body = gtk::Box::builder().vexpand(true).margin_top(8).build();
    body.append(&filters_place);
    body.append(&list);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&controls);
    content.append(&w.status);
    content.append(&missing.revealer);
    content.append(&body);
    w.side.set_content(Some(&content));
    w.side.set_sidebar(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&panel).build()));
    w.root.add_named(&w.side, Some("grid"));
    {
        let hooks = hooks.clone();
        subscriptions.connect_clicked(move |b| (hooks.manage)(b.upcast_ref(), Vec::new()));
    }

    // --- behaviour ---
    // Asks Steam for the page on screen.
    let load: Rc<dyn Fn()> = {
        let (w, state, filter, missing) = (w.clone(), state.clone(), filter.clone(), missing.clone());
        Rc::new(move || {
            let (args, id) = {
                let mut s = state.borrow_mut();
                s.request += 1;
                (filter.borrow().args(&w.search.text(), s.page, &s.content.hidden_tags()), s.request)
            };
            w.status.set_label(&tr("Question posée à Steam…"));
            w.previous.set_sensitive(false);
            w.next.set_sensitive(false);
            let (w, state, missing) = (w.clone(), state.clone(), missing.clone());
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || steam::helper(&args)).await.unwrap_or_else(|_| Err(Failure::Other(tr("arrêt inattendu"))));
                if state.borrow().request != id {
                    return;
                }
                match result {
                    Ok(output) => fill(&w, &state, WorkshopPage::parse(&output)),
                    Err(failure) => {
                        w.status.set_label("");
                        missing.ask_if(&failure);
                        let message = failure.message();
                        // "Steam ne répond pas : lance Steam…": the title, then what to do.
                        let (title, why) = match message.split_once(&tr(" : ")) {
                            Some((title, why)) => (title.to_owned(), capitalised(why)),
                            None => (tr("Le Workshop n'a pas répondu"), message.clone()),
                        };
                        show_empty(&w, &title, &why);
                        let page = state.borrow().page;
                        w.previous.set_sensitive(page > 1);
                    }
                }
            });
        })
    };
    {
        let load = load.clone();
        again.connect_clicked(move |_| load());
    }
    {
        let load = load.clone();
        missing.on_fetched(move || load());
    }
    // A new search, order or type starts again at the first page.
    let restart: Rc<dyn Fn()> = {
        let (state, load) = (state.clone(), load.clone());
        Rc::new(move || {
            state.borrow_mut().page = 1;
            load();
        })
    };
    {
        let restart = restart.clone();
        w.search.connect_search_changed(move |_| restart());
    }
    {
        let (restart, filter) = (restart.clone(), filter.clone());
        w.sort.connect_selected_notify(move |sort| {
            filter.borrow_mut().sort = sort.selected() as usize;
            filter.borrow().save();
            restart();
        });
    }
    let rebuild_filters: Rc<RefCell<Option<Action>>> = Rc::default();
    {
        // The filters panel. Several boxes ticked in a row make one question to Steam, not one each.
        let show_count = {
            let (w, filter, state) = (w.clone(), filter.clone(), state.clone());
            move || {
                let changes = filter.borrow().changes(state.borrow().content.safe);
                w.filters.set_label(&if changes == 0 { tr("Filtres") } else { trf("Filtres ({0})", &[&changes.to_string()]) });
            }
        };
        show_count();
        let show_count = Rc::new(show_count);
        let waiting = Rc::new(std::cell::Cell::new(0u64));
        // Built again when the settings leave out other age ratings (see the page's `map`).
        let build_filters: Action = {
            let (state, filter, place, restart) = (state.clone(), filter.clone(), filters_place.clone(), restart.clone());
            Rc::new(move || {
                let content = state.borrow().content.clone();
                show_count();
                let (show_count, waiting, restart) = (show_count.clone(), waiting.clone(), restart.clone());
                place.set_child(Some(&filters::panel(&filter, content, move || {
                    show_count();
                    let turn = waiting.get() + 1;
                    waiting.set(turn);
                    let (waiting, restart) = (waiting.clone(), restart.clone());
                    glib::timeout_add_local_once(std::time::Duration::from_millis(450), move || {
                        if waiting.get() == turn {
                            restart();
                        }
                    });
                })));
            })
        };
        build_filters();
        *rebuild_filters.borrow_mut() = Some(build_filters);
        w.filters.connect_toggled(move |button| {
            filters_place.set_reveal_child(button.is_active());
            let mut cfg = settings::load();
            cfg.insert("workshopfilterpanel".into(), button.is_active().into());
            settings::save(&cfg);
        });
    }
    for (button, step) in [(&w.previous, -1i64), (&w.next, 1)] {
        let (state, load) = (state.clone(), load.clone());
        button.connect_clicked(move |_| {
            {
                let mut s = state.borrow_mut();
                s.page = (s.page as i64 + step).clamp(1, s.pages as i64) as u32;
            }
            load();
        });
    }
    {
        let (w2, state) = (w.clone(), state.clone());
        w.flow.connect_selected_children_changed(move |flow| {
            let at = flow.selected_children().into_iter().next().map(|c| c.index() as usize);
            state.borrow_mut().selected = at;
            show_picked(&w2, &state.borrow());
        });
    }
    {
        // Subscribe to the wallpaper picked.
        let (w2, state, hooks) = (w.clone(), state.clone(), hooks.clone());
        w.subscribe.connect_clicked(move |button| {
            let Some(item) = picked(&state.borrow()) else { return };
            button.set_sensitive(false);
            w2.note.set_label(&tr("Abonnement sur Steam…"));
            let (w3, state, hooks, missing) = (w2.clone(), state.clone(), hooks.clone(), missing.clone());
            glib::spawn_future_local(async move {
                let args = vec!["subscribe".to_owned(), item.id.clone()];
                let result = gio::spawn_blocking(move || steam::helper(&args)).await.unwrap_or_else(|_| Err(Failure::Other(tr("arrêt inattendu"))));
                let (done, note) = match &result {
                    Ok(output) | Err(Failure::Partial(output)) => {
                        let (done, failed) = workshop::parse_changes(output);
                        let note = match failed.first() {
                            Some((_, why)) => trf("Steam a refusé : {0}", &[&steam::reason(why)]),
                            None if done.is_empty() => tr("Steam n'a rien répondu."),
                            None => trf("Abonné à « {0} ». Pour l'avoir sur ce disque : « Télécharger ».", &[&item.title]),
                        };
                        (done, note)
                    }
                    Err(failure) => {
                        missing.ask_if(failure);
                        (Vec::new(), failure.message())
                    }
                };
                state.borrow_mut().subscribed.extend(done.iter().cloned());
                state.borrow_mut().subscribed_here.extend(done.iter().cloned());
                show_picked(&w3, &state.borrow());
                w3.note.set_label(&note);
                if !done.is_empty() {
                    (hooks.changed)(&done);
                }
            });
        });
    }
    {
        // Downloaded at once, as in Wallpaper Engine: no window, the wallpaper is in the library
        // right away and its card fills up (see `downloads`).
        let state = state.clone();
        w.download.connect_clicked(move |_| {
            if let Some(item) = picked(&state.borrow()) {
                let preview = [CARD_SIDE, PANEL_SIDE].iter().map(|side| preview_dir().join(format!("{}.{side}", item.id))).find(|p| p.is_file());
                downloads::get(&item.id, &item.title, preview, item.rating());
            }
        });
    }
    {
        // The same, then tried on the desktop once it has come (see `main::try_next`).
        let state = state.clone();
        w.try_it.connect_clicked(move |_| {
            if let Some(item) = picked(&state.borrow()) {
                let preview = [CARD_SIDE, PANEL_SIDE].iter().map(|side| preview_dir().join(format!("{}.{side}", item.id))).find(|p| p.is_file());
                downloads::get_and_try(&item.id, &item.title, preview, item.rating());
            }
        });
    }
    {
        let state = state.clone();
        w.fetch.cancel.connect_clicked(move |_| {
            if let Some(item) = picked(&state.borrow()) {
                downloads::cancel(&item.id);
            }
        });
    }
    {
        // What Steam asks (password, Steam Guard code, account name) is answered in the panel.
        let f = w.fetch.clone();
        let send = move || {
            let text = if f.secret.is_visible() { f.secret.text() } else { f.text.text() };
            f.secret.set_text("");
            f.text.set_text("");
            downloads::answer(&text);
        };
        let send = Rc::new(send);
        let s2 = send.clone();
        w.fetch.ok.connect_clicked(move |_| s2());
        let s3 = send.clone();
        w.fetch.secret.connect_activate(move |_| s3());
        w.fetch.text.connect_activate(move |_| send());
    }
    {
        let (w2, state) = (w.clone(), state.clone());
        downloads::watch(move || {
            BADGES.with(|b| {
                for (id, badge) in b.borrow().iter() {
                    badge.show(downloads::progress(id).as_ref());
                }
            });
            show_fetch(&w2, &state.borrow());
        });
    }
    {
        let state = state.clone();
        w.steam_page.connect_clicked(move |button| {
            let Some(item) = picked(&state.borrow()) else { return };
            let window = button.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(&format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", item.id)).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
        });
    }
    if let Some(popover) = w.shelf.popover() {
        // The collections: one line each, and the one that creates a collection.
        let (w2, state, hooks) = (w.clone(), state.clone(), hooks.clone());
        popover.connect_show(move |popover| fill_shelf(&w2, popover, &state, &hooks));
    }
    // A settings change can happen while this tab is already open. Drop the old request,
    // thumbnails and inspector immediately, even when Steam cannot answer the next query.
    let refresh: Action = {
        let w = w.clone();
        let seen = std::cell::Cell::new(false);
        Rc::new(move || {
            if !w.root.is_mapped() { return; }
            let content = settings::Content::load();
            let changed = {
                let mut s = state.borrow_mut();
                let mut subscribed = workshop::subscriptions();
                subscribed.extend(s.subscribed_here.iter().cloned());
                s.subscribed = subscribed;
                let changed = s.content != content;
                if changed {
                    s.content = content;
                    s.page = 1;
                    s.selected = None;
                    s.items.clear();
                    s.request += 1;
                }
                changed
            };
            if changed {
                w.flow.remove_all();
                show_panel_preview(&w.picture, "", None, false);
                for label in [&w.title, &w.tags, &w.note, &w.page] { label.set_label(""); }
                if let Some(rebuild) = rebuild_filters.borrow().clone() {
                    rebuild();
                }
            }
            if !seen.replace(true) || changed { load(); }
            show_picked(&w, &state.borrow());
        })
    };
    let on_map = refresh.clone();
    w.root.connect_map(move |_| on_map());
    (w.root.upcast(), refresh)
}

/// The wallpaper picked in the grid.
/// Asks, in the page, whether Wallora may fetch Valve's `libsteam_api.so` (its licence keeps it
/// out of Wallora; many Steam games carry a copy), or take a file the user picks.
#[derive(Clone)]
struct MissingSteamFiles {
    revealer: gtk::Revealer,
    result: gtk::Label,
    download: gtk::Button,
    fetch: gtk::Button,
    pick: gtk::Button,
}

impl MissingSteamFiles {
    fn new() -> Self {
        let revealer = gtk::Revealer::builder().reveal_child(!steam::api_library_present()).build();
        let block = gtk::Box::builder().spacing(12).margin_top(8).margin_start(12).margin_end(12).css_classes(["card"]).build();
        block.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").pixel_size(24).margin_start(12).valign(gtk::Align::Center).build());
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).hexpand(true).margin_top(10).margin_bottom(10).build();
        words.append(&gtk::Label::builder().label(tr("Il manque un fichier Steam pour le Workshop")).xalign(0.0).css_classes(["heading"]).build());
        words.append(&gtk::Label::builder()
            .label(tr("La bibliothèque de Valve (libsteam_api.so) ne peut pas être livrée avec Wallora. Wallora peut la télécharger depuis crates.io (paquet steamworks-sys, celui qui sert à construire Wallora ; 4,4 Mo, empreinte vérifiée, seul ce fichier est gardé) ou la prendre dans un de tes jeux Steam. On la récupère ?"))
            .xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
        let result = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
        words.append(&result);
        block.append(&words);
        let download = gtk::Button::builder().label(tr("Télécharger (4,4 Mo)")).css_classes(["suggested-action"]).valign(gtk::Align::Center).build();
        let fetch = gtk::Button::builder().label(tr("Depuis mes jeux Steam")).valign(gtk::Align::Center).build();
        let pick = gtk::Button::builder().label(tr("Choisir le fichier…")).valign(gtk::Align::Center).margin_end(12).build();
        block.append(&download);
        block.append(&fetch);
        block.append(&pick);
        revealer.set_child(Some(&block));
        Self { revealer, result, download, fetch, pick }
    }

    /// Shows the question again when Steam could not run for want of the library.
    fn ask_if(&self, failure: &Failure) {
        if matches!(failure, Failure::NoLibrary) {
            self.revealer.set_reveal_child(true);
        }
    }

    fn busy(&self, busy: bool, what: &str) {
        for b in [&self.download, &self.fetch, &self.pick] {
            b.set_sensitive(!busy);
        }
        self.result.set_label(what);
        self.result.set_visible(!what.is_empty());
    }

    fn done(&self, outcome: Result<(), String>, then: &Rc<dyn Fn()>) {
        self.busy(false, "");
        match outcome {
            Ok(()) => {
                self.result.set_visible(false);
                self.revealer.set_reveal_child(false);
                then();
            }
            Err(e) => {
                self.result.set_label(&trf("Échec : {0}", &[&e]));
                self.result.set_visible(true);
            }
        }
    }

    /// `then`: what to do once the library is in place (ask Steam again).
    fn on_fetched(&self, then: impl Fn() + 'static) {
        let then: Rc<dyn Fn()> = Rc::new(then);
        {
            let (this, then) = (self.clone(), then.clone());
            self.download.connect_clicked(move |_| {
                this.busy(true, &tr("Téléchargement et vérification…"));
                let (this, then) = (this.clone(), then.clone());
                glib::spawn_future_local(async move {
                    let outcome = gio::spawn_blocking(steam::download_api_library).await.unwrap_or_else(|_| Err(tr("arrêt inattendu")));
                    this.done(outcome, &then);
                });
            });
        }
        {
            let (this, then) = (self.clone(), then.clone());
            self.fetch.connect_clicked(move |_| {
                this.busy(true, &tr("Recherche dans les jeux Steam de ce PC…"));
                let (this, then) = (this.clone(), then.clone());
                glib::spawn_future_local(async move {
                    let outcome = gio::spawn_blocking(|| steam::fetch_api_library().map(|_| ())).await.unwrap_or_else(|_| Err(tr("arrêt inattendu")));
                    this.done(outcome, &then);
                });
            });
        }
        {
            let (this, then) = (self.clone(), then.clone());
            self.pick.connect_clicked(move |b| {
                let dialog = gtk::FileDialog::builder().title(tr("Choisir libsteam_api.so")).build();
                let window = b.root().and_downcast::<gtk::Window>();
                let (this, then) = (this.clone(), then.clone());
                dialog.open(window.as_ref(), gio::Cancellable::NONE, move |res| {
                    let Ok(file) = res else { return };
                    let Some(path) = file.path() else { return };
                    let outcome = steam::install_api_library(&path);
                    match &outcome {
                        Ok(()) => crate::journal::info(format!("Steam files: libsteam_api.so copied from {}", path.display())),
                        Err(e) => crate::journal::warn(format!("Steam files: {} refused: {e}", path.display())),
                    }
                    this.done(outcome, &then);
                });
            });
        }
    }
}

fn picked(s: &State) -> Option<WorkshopItem> {
    s.selected.and_then(|i| s.items.get(i)).filter(|(item, _)| s.content.lists_item(item)).map(|(item, _)| item.clone())
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Puts the page that says why the grid is empty in its place.
fn show_empty(w: &Widgets, title: &str, why: &str) {
    w.empty.set_title(title);
    w.empty.set_description(Some(why));
    w.results.set_visible_child_name("empty");
}

/// What the status line says of a page.
fn page_summary(total: u32, page: u32, pages: u32, hidden: &[&str]) -> String {
    if total == 0 {
        return tr("Aucun fond ne correspond.");
    }
    let mut text = trf("{0} {1} · page {2} sur {3}", &[&thousands(total), &tr(if total == 1 { "fond" } else { "fonds" }), &thousands(page), &thousands(pages)]);
    match hidden {
        [] => {}
        [one] if *one == "Mature" => text.push_str(&tr(" · contenu mature masqué (Réglages → Bibliothèque)")),
        [_] => text.push_str(&tr(" · contenu sensible masqué (Réglages → Bibliothèque)")),
        _ => text.push_str(&tr(" · contenu sensible et mature masqué (Réglages → Bibliothèque)")),
    }
    text
}

/// Puts a page of the Workshop on screen.
fn listed_page(mut page: WorkshopPage, content: &settings::Content) -> WorkshopPage {
    let count = page.items.len();
    page.items.retain(|(item, _)| content.lists_item(item));
    page.total = page.total.saturating_sub((count - page.items.len()) as u32);
    page
}

fn summary(total: u32, at: u32, pages: u32, content: &settings::Content) -> String {
    let hidden = content.hidden_tags();
    page_summary(total, at, pages, if content.safe { &[] } else { &hidden })
}

fn fill(w: &Widgets, state: &Rc<RefCell<State>>, page: WorkshopPage) {
    let page = listed_page(page, &state.borrow().content);
    let total = page.total;
    let (blur, summary, at, pages) = {
        let mut s = state.borrow_mut();
        s.pages = page.pages();
        s.page = s.page.min(s.pages);
        s.selected = None;
        (s.content.blurs(), summary(page.total, s.page, s.pages, &s.content), s.page, s.pages)
    };
    w.flow.remove_all();
    BADGES.with(|b| b.borrow_mut().clear());
    for (item, preview) in &page.items {
        w.flow.append(&card(item, preview.as_deref(), blur && item.rating() != Rating::Everyone));
    }
    state.borrow_mut().items = page.items;
    w.status.set_label(&summary);
    if total == 0 {
        show_empty(w, &tr("Aucun fond ne correspond"), &tr("Change la recherche ou les filtres."));
    } else {
        w.results.set_visible_child_name("grid");
    }
    w.page.set_label(&format!("{} / {}", thousands(at), thousands(pages)));
    w.previous.set_sensitive(at > 1);
    w.next.set_sensitive(at < pages);
    match w.flow.child_at_index(0) {
        Some(first) => w.flow.select_child(&first),
        None => w.side.set_show_sidebar(false),
    }
}

/// A wallpaper of the Workshop in the grid: the library's card, with a square preview shown
/// whole (Workshop previews are square; the library's card would cut off their top and bottom).
fn card(item: &WorkshopItem, preview: Option<&str>, blur: bool) -> gtk::Widget {
    let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).width_request(crate::CARD_W).height_request(CARD_PICTURE).css_classes(["wallora-thumb"]).overflow(gtk::Overflow::Hidden).build();
    show_preview(&picture, &item.id, preview, blur);
    let badge = downloads::Badge::new();
    badge.show(downloads::progress(&item.id).as_ref());
    let picture = downloads::over(&picture, &badge);
    BADGES.with(|b| b.borrow_mut().insert(item.id.clone(), badge));
    let title = gtk::Label::builder().label(&item.title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).css_classes(["wallora-card-title"]).tooltip_text(&item.title).build();
    let tags = gtk::Label::builder().label(tag_line(item)).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).css_classes(["dim-label", "caption"]).build();
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["wallora-card"]).build();
    b.append(&picture);
    b.append(&title);
    b.append(&tags);
    // Fixed card width, as in the library: without the clamp, the preview's own size makes the
    // grid two columns wide.
    adw::Clamp::builder().maximum_size(crate::CARD_W + 12).tightening_threshold(crate::CARD_W + 12).child(&b).build().upcast()
}

/// Shows the wallpaper picked in the side panel.
fn show_picked(w: &Widgets, s: &State) {
    let Some((item, preview)) = s.selected.and_then(|i| s.items.get(i)) else {
        w.side.set_show_sidebar(false);
        return;
    };
    w.side.set_show_sidebar(true);
    show_panel_preview(&w.picture, &item.id, preview.as_deref(), s.content.blurs() && item.rating() != Rating::Everyone);
    w.title.set_label(&item.title);
    w.tags.set_label(&item.tags.iter().map(|t| tr(filters::label(t).unwrap_or(t))).collect::<Vec<_>>().join(" · "));
    // The download folder is looked at again: a download may have ended since the window opened.
    let here = on_disk(&item.id);
    let subscribed = s.subscribed.contains(&item.id);
    w.place.set_label(&match (here, subscribed) {
        (true, true) => tr("Déjà sur ce disque · abonné"),
        (true, false) => tr("Déjà sur ce disque"),
        (false, true) => tr("Abonné · pas encore sur ce disque"),
        (false, false) => tr("Pas sur ce disque"),
    });
    w.subscribe.set_label(&if subscribed { tr("Abonné ✓") } else { tr("S'abonner") });
    w.subscribe.set_sensitive(!subscribed);
    w.download.set_visible(!here);
    w.try_it.set_visible(!here);
    w.note.set_label("");
    show_fetch(w, s);
}

/// The download part of the panel for the wallpaper picked.
fn show_fetch(w: &Widgets, s: &State) {
    let Some((item, _)) = s.selected.and_then(|i| s.items.get(i)) else { return };
    let here = on_disk(&item.id);
    let progress = downloads::progress(&item.id);
    let going = progress.as_ref().is_some_and(|p| !matches!(p, Progress::Failed(_)));
    w.download.set_visible(!here && !going);
    // On its way without the trial: it can still be asked to be tried once it has come.
    w.try_it.set_visible(!here && !downloads::is_trial(&item.id) && !matches!(progress, Some(Progress::Failed(_))));
    if let Some(Progress::Failed(_)) = progress {
        w.download.set_label(&tr("Réessayer le téléchargement"));
    } else {
        w.download.set_label(&tr("Télécharger"));
    }
    w.fetch.badge.show(progress.as_ref());
    w.fetch.cancel.set_visible(going);
    w.fetch.kicked.set_visible(going && steam::client_running() && downloads::by_steamcmd());
    // Steam's question concerns the run: shown on the wallpapers it holds.
    let question = downloads::question().filter(|_| progress.is_some());
    w.fetch.ask.set_visible(question.is_some());
    if let Some(q) = question {
        w.fetch.question.set_label(&downloads::question_text(q));
        w.fetch.secret.set_visible(q == Question::Password);
        w.fetch.text.set_visible(matches!(q, Question::Account | Question::GuardCode));
        w.fetch.ok.set_visible(q != Question::Phone);
    }
    w.fetch.root.set_visible(progress.is_some());
}

/// Fills the "Ranger dans une collection" menu for the wallpaper picked.
fn fill_shelf(w: &Widgets, popover: &gtk::Popover, state: &Rc<RefCell<State>>, hooks: &Hooks) {
    while let Some(c) = w.shelf_box.first_child() {
        w.shelf_box.remove(&c);
    }
    let Some(item) = picked(&state.borrow()) else { return };
    let all = collections::load();
    let here = on_disk(&item.id);
    let filed = move |name: &str| if here { trf("Rangé dans « {0} ».", &[name]) } else { trf("Rangé dans « {0} » : il y apparaîtra une fois téléchargé.", &[name]) };
    for c in &all {
        let shown = collections::display_name(&c.name);
        let line = crate::menu_line(&if c.ids.contains(&item.id) { format!("{shown} ✓") } else { shown });
        line.set_sensitive(!c.ids.contains(&item.id));
        let (name, id, w, popover, hooks, filed) = (c.name.clone(), item.id.clone(), w.clone(), popover.clone(), hooks.clone(), filed);
        line.connect_clicked(move |_| {
            popover.popdown();
            let mut all = collections::load();
            if collections::set_member(&mut all, &name, &id, true) {
                collections::save(&all);
            }
            w.note.set_label(&filed(&collections::display_name(&name)));
            (hooks.changed)(&[]);
        });
        w.shelf_box.append(&line);
    }
    let new = crate::menu_line(&tr("Nouvelle collection…"));
    let (id, w2, popover, hooks) = (item.id.clone(), w.clone(), popover.clone(), hooks.clone());
    new.connect_clicked(move |_| {
        popover.popdown();
        let (id, w3, hooks, filed) = (id.clone(), w2.clone(), hooks.clone(), filed);
        crate::ask_name(&w2.root, &tr("Nouvelle collection"), "", move |name| match crate::new_collection(&name, vec![id.clone()]) {
            Ok(name) => {
                w3.note.set_label(&filed(&collections::display_name(&name)));
                (hooks.changed)(&[]);
            }
            Err(e) => w3.note.set_label(&e.message()),
        });
    });
    w.shelf_box.append(&new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1\u{202f}000");
        assert_eq!(thousands(2713554), "2\u{202f}713\u{202f}554");
        assert_eq!(page_summary(0, 1, 1, &["Mature"]), "Aucun fond ne correspond.");
        assert_eq!(page_summary(1, 1, 1, &[]), "1 fond · page 1 sur 1");
        assert_eq!(page_summary(12416, 2, 249, &["Questionable", "Mature"]), "12\u{202f}416 fonds · page 2 sur 249 · contenu sensible et mature masqué (Réglages → Bibliothèque)");
        assert_eq!(page_summary(12416, 2, 249, &["Mature"]), "12\u{202f}416 fonds · page 2 sur 249 · contenu mature masqué (Réglages → Bibliothèque)");
    }

    #[test]
    fn safe_workshop_checks_the_answer_before_cards_and_previews() {
        let content = settings::Content { safe: true, show_sensitive: true, show_mature: true, excluded: ["4".into()].into(), ..Default::default() };
        let page = listed_page(WorkshopPage::parse(concat!(
            "total 5\nitem 1\twallpaper\t0\tScene,Everyone\tLandscape\n",
            "item 2\twallpaper\t0\tQuestionable\tTwo\nitem 3\twallpaper\t0\tMature\tThree\n",
            "item 4\twallpaper\t0\tEveryone\tFour\nitem 5\twallpaper\t0\tEveryone\tMature\n"
        )), &content);
        assert_eq!((page.total, page.items.len()), (1, 1));
        assert_eq!(page.items[0].0.id, "1");
        crate::i18n::both_languages(|| {
            for text in [summary(0, 1, 1, &content), summary(1, 1, 1, &content), tag_line(&page.items[0].0)] {
                assert!(settings::neutral(&text), "{text}");
            }
        });
    }

    #[test]
    fn tags_under_a_card() {
        let item = |tags: &[&str]| WorkshopItem { id: "1".into(), collection: false, children: 0, tags: tags.iter().map(|t| t.to_string()).collect(), title: "T".into() };
        assert_eq!(tag_line(&item(&["Scene", "Anime", "Wallpaper", "Audio responsive", "Customizable", "3840 x 2160", "Puppet Warp", "Everyone", "Approved"])), "Scène · Anime · Personnage animé");
        assert_eq!(tag_line(&item(&["Video", "Dynamic resolution", "Ultrawide Standard Definition", "Sci-Fi", "Mature"])), "Vidéo · Science-fiction · Mature");
        assert_eq!(tag_line(&item(&["Scene", "Questionable"])), "Scène · Sensible");
        assert_eq!(tag_line(&item(&[])), "");
    }

    #[test]
    fn partial_answers() {
        assert!(!is_whole(Some("bytes 0-131071/1009978"), 131072));
        assert!(is_whole(Some("bytes 0-40999/41000"), 41000));
        // No usable header: taken as whole rather than fetched twice.
        assert!(is_whole(None, 10));
        assert!(is_whole(Some("bytes 0-9/*"), 10));
    }

    #[test]
    fn a_cut_gif_still_shows_its_first_picture() {
        // A two-picture GIF built here, then cut inside its second picture.
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for shade in [200u8, 40] {
                let picture = image::RgbaImage::from_pixel(64, 64, image::Rgba([shade, shade, shade, 255]));
                encoder.encode_frame(image::Frame::new(picture)).unwrap();
            }
        }
        let dir = std::env::temp_dir().join(format!("wallora-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cut");
        std::fs::write(&path, &gif[..gif.len() - 20]).unwrap();
        let texture = preview_texture(&path, false).expect("first picture");
        assert_eq!((texture.width(), texture.height()), (64, 64));
        let mut pixels = vec![0u8; 64 * 64 * 4];
        texture.download(&mut pixels, 64 * 4);
        assert!(pixels[0] > 150, "the first picture is the light one, got {}", pixels[0]);
        // Not a picture at all: nothing, and no panic.
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(preview_texture(&path, false).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_preview_is_not_written_through_a_link() {
        let dir = std::env::temp_dir().join(format!("wallora-preview-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("1234");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        // A link left where the temporary file goes must not be written through.
        std::os::unix::fs::symlink(&victim, path.with_extension(format!("tmp{}", std::process::id()))).unwrap();
        write_preview(&path, b"picture").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "picture");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_redirect_must_stay_on_steam() {
        let base = "https://images.steamusercontent.com/ugc/948468464662159842/84EE1BDB38EC63BF161B9CAB31ABF505D4FD4A62/";
        // A destination on one of Steam's picture servers is followed.
        assert_eq!(redirect_address(base, "https://cdn.akamai.steamstatic.com/ugc/1/A/").as_deref(), Some("https://cdn.akamai.steamstatic.com/ugc/1/A/"));
        // Another site is refused.
        assert_eq!(redirect_address(base, "https://example.org/ugc/1/A/"), None);
        // A host that only looks like Steam's is refused too.
        assert_eq!(redirect_address(base, "https://steamusercontent.com.example.org/ugc/1/A/"), None);
        // A relative answer stays on the server that was asked.
        assert_eq!(redirect_address(base, "/ugc/1/B/").as_deref(), Some("https://images.steamusercontent.com/ugc/1/B/"));
    }

    #[test]
    fn previews_are_kept_by_number_only() {
        // No request is sent for something that is not a Workshop number or not a Steam picture.
        assert_eq!(fetch_preview("../../etc", "https://images.steamusercontent.com/ugc/1/A/", CARD_SIDE), None);
        assert_eq!(fetch_preview("", "https://images.steamusercontent.com/ugc/1/A/", CARD_SIDE), None);
        assert_eq!(fetch_preview("999999999999999999", "https://example.org/a.jpg", CARD_SIDE), None);
    }
}
