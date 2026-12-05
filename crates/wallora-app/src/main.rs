//! Wallora — the application: the wallpaper library, a wallpaper's details, applying it.
//!
//! Step 1 (2026-12-04): library grid with previews and search, details panel, apply / stop.
//! Step 2: the wallpaper's own settings, applied live (see `props`).
//! Applying goes through the `wallora-gnome` launcher for now (GNOME extension or X11 fallback).

mod props;
mod launch;
mod settings;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use wallora_library::{Source, Wallpaper};

const APP_ID: &str = "io.github.wallora.Wallora";
const CARD_W: i32 = 228;
const CARD_H: i32 = 128;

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
flowboxchild:selected .wallora-card { background: #1b1d22; box-shadow: inset 0 0 0 1px #5ab0f2; }
flowboxchild:selected, flowboxchild:hover { background: none; }
.wallora-thumb { border-radius: 6px; background: #08090b; }
.wallora-card-title { font-weight: 600; }
.wallora-bar { padding: 8px 14px; background: #0c0d10; border-top: 1px solid #1f2126; }
.wallora-inspector-thumb { border-radius: 6px; background: #08090b; }
";

fn main() -> glib::ExitCode {
    // A GTK_THEME from the desktop (e.g. a gruvbox theme) replaces libadwaita's stylesheet and its
    // colour variables, which Wallora's own palette is built on: the app then looks grey and washed out.
    if std::env::var_os("GTK_THEME").is_some() {
        // SAFETY: first thing in main, before GTK or any other thread starts.
        unsafe { std::env::remove_var("GTK_THEME") };
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = launch::command_line(&args) {
        return glib::ExitCode::from(code as u8);
    }
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("display"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name("io.github.wallora.Wallora");
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    });
    app.connect_activate(build);
    app.run()
}

/// A one-line failure for the bottom bar: what failed, the first line of why, and where the log is.
fn failed(what: &str, why: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let log = launch::log_path().display().to_string().replacen(&home, "~", 1);
    format!("{what} : {} (journal : {log})", why.lines().next().unwrap_or(""))
}

struct Ui {
    library: Vec<Wallpaper>,
    selected: Option<usize>,
    search: String,
    /// Showing the test base instead of the user's library (temporary menu).
    test: bool,
}

#[derive(Clone)]
struct Inspector {
    picture: gtk::Picture,
    title: gtk::Label,
    copy: gtk::Button,
    meta: gtk::Label,
    tags: gtk::Label,
    folder: gtk::Label,
    apply: gtk::Button,
    note: gtk::Label,
    props: gtk::Box,
}

#[derive(Clone)]
struct Bar {
    label: gtk::Label,
    restart: gtk::Button,
    stop: gtk::Button,
}

fn build(app: &adw::Application) {
    let library = wallora_library::scan();
    let ui = Rc::new(RefCell::new(Ui { library, selected: None, search: String::new(), test: false }));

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
    for (i, w) in ui.borrow().library.iter().enumerate() {
        flow.append(&card(w, i));
    }
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&flow).build();

    let empty = adw::StatusPage::builder()
        .icon_name(APP_ID)
        .title("Aucun fond trouvé")
        .description(
            "Wallora lit les fonds Wallpaper Engine téléchargés par Steam et ceux qu'il télécharge lui-même. \
             Abonne-toi à des fonds sur le Workshop, ou ajoute-les ici bientôt.",
        )
        .vexpand(true)
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&scroller, Some("grid"));
    stack.add_named(&empty, Some("empty"));
    stack.set_visible_child_name(if ui.borrow().library.is_empty() { "empty" } else { "grid" });

    // --- search ---
    let search = gtk::SearchEntry::builder().placeholder_text("Rechercher un fond ou un tag").hexpand(true).build();
    let count = gtk::Label::builder().css_classes(["dim-label", "caption"]).build();
    let search_row = gtk::Box::builder()
        .spacing(12)
        .margin_top(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    let title = gtk::Label::builder().label("Bibliothèque").css_classes(["title-2"]).build();
    search_row.append(&title);
    // Temporary: the test base, when `testlibrary` names one in config.json.
    let test_count = wallora_library::scan_test().len();
    let which = gtk::DropDown::from_strings(&["Ma bibliothèque", &format!("Base de test ({test_count})")]);
    which.set_tooltip_text(Some("Base de test : les fonds gardés pour vérifier le moteur (menu temporaire)"));
    which.set_visible(test_count > 0);
    search_row.append(&which);
    search_row.append(&search);
    search_row.append(&count);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&search_row);
    content.append(&stack);

    // --- inspector ---
    let inspector = inspector();
    {
        // « Titre (numéro) » dans le presse-papiers, prêt à coller.
        let (title, folder) = (inspector.title.clone(), inspector.folder.clone());
        inspector.copy.connect_clicked(move |b| {
            let id = Path::new(folder.text().as_str()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            b.clipboard().set_text(&format!("{} ({id})", title.text()));
            b.set_label("Copié ✓");
            let b = b.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || b.set_label("Copier le nom et le numéro"));
        });
    }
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
        restart: gtk::Button::builder().label("Relancer").tooltip_text("Redémarre le fond en cours (pour voir les derniers changements du moteur ou des réglages)").build(),
        stop: gtk::Button::builder().label("Arrêter").build(),
    };
    let bar_box = gtk::Box::builder().spacing(12).css_classes(["wallora-bar"]).build();
    bar_box.append(&bar.label);
    bar_box.append(&bar.restart);
    bar_box.append(&bar.stop);

    // Brand, as in Saya Studio: the icon, then the name in warm orange.
    let brand = gtk::Box::builder().spacing(8).build();
    let logo = gtk::Image::builder().icon_name(APP_ID).pixel_size(26).css_classes(["wallora-logo"]).build();
    brand.append(&logo);
    brand.append(&gtk::Label::builder().label("Wallora").css_classes(["wallora-brand"]).build());
    let header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new("", ""))
        .build();
    header.pack_start(&brand);
    let toggle = gtk::ToggleButton::builder()
        .icon_name("view-dual-symbolic")
        .tooltip_text("Détails du fond")
        .active(true)
        .build();
    toggle.bind_property("active", &split, "show-sidebar").sync_create().bidirectional().build();
    header.pack_end(&toggle);
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Relire la bibliothèque").build();
    header.pack_start(&refresh);
    let prefs = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Réglages (qualité, images par seconde, pauses)").build();
    header.pack_end(&prefs);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&split));
    toolbar.add_bottom_bar(&bar_box);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Wallora")
        .default_width(1280)
        .default_height(800)
        .content(&toolbar)
        .build();

    // --- behaviour ---
    let update_count = {
        let ui = ui.clone();
        let count = count.clone();
        move |shown: usize| {
            let total = ui.borrow().library.len();
            count.set_label(&if shown == total { format!("{total} fonds") } else { format!("{shown} / {total} fonds") });
        }
    };
    update_count(ui.borrow().library.len());

    {
        let ui = ui.clone();
        flow.set_filter_func(move |child| {
            let ui = ui.borrow();
            let Some(w) = ui.library.get(child.index() as usize) else { return true };
            let q = &ui.search;
            q.is_empty()
                || w.title.to_lowercase().contains(q)
                || w.tags.iter().any(|t| t.to_lowercase().contains(q))
                || w.id.contains(q)
        });
    }
    {
        let ui = ui.clone();
        let flow = flow.clone();
        let update_count = update_count.clone();
        search.connect_search_changed(move |s| {
            ui.borrow_mut().search = s.text().to_lowercase();
            flow.invalidate_filter();
            let shown = {
                let ui = ui.borrow();
                ui.library
                    .iter()
                    .filter(|w| {
                        let q = &ui.search;
                        q.is_empty()
                            || w.title.to_lowercase().contains(q)
                            || w.tags.iter().any(|t| t.to_lowercase().contains(q))
                            || w.id.contains(q)
                    })
                    .count()
            };
            update_count(shown);
        });
    }
    {
        let ui = ui.clone();
        let inspector = inspector.clone();
        flow.connect_selected_children_changed(move |f| {
            let Some(child) = f.selected_children().into_iter().next() else { return };
            let i = child.index() as usize;
            ui.borrow_mut().selected = Some(i);
            if let Some(w) = ui.borrow().library.get(i) {
                show(&inspector, w);
            }
        });
    }
    {
        let ui = ui.clone();
        let bar = bar.clone();
        inspector.apply.connect_clicked(move |b| {
            let Some(w) = ui.borrow().selected.and_then(|i| ui.borrow().library.get(i).cloned()) else { return };
            b.set_sensitive(false);
            bar.label.set_label(&format!("Lancement de « {} »…", w.title));
            let b = b.clone();
            let bar = bar.clone();
            glib::spawn_future_local(async move {
                let dir = w.dir.clone();
                let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err("le lanceur a planté".into()));
                b.set_sensitive(true);
                match res {
                    Ok(_) => set_playing(&bar, Some(&w.title)),
                    Err(e) => bar.label.set_label(&failed(&format!("« {} » n'a pas pu démarrer", w.title), &e)),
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
            bar.label.set_label("Relance du fond…");
            glib::spawn_future_local(async move {
                let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err("le lanceur a planté".into()));
                b.set_sensitive(true);
                bar.label.set_label(&res.map_or_else(|e| failed("Le fond n'a pas pu redémarrer", &e), |_| "Fond relancé.".into()));
            });
        });
    }
    {
        let bar = bar.clone();
        prefs.connect_clicked(move |b| {
            let bar = bar.clone();
            // New settings take effect by restarting the wallpaper playing now (with no gap).
            settings::open(b, move || {
                let Some(dir) = launch::playing() else { return };
                bar.label.set_label("Réglages appliqués : relance du fond…");
                let bar = bar.clone();
                glib::spawn_future_local(async move {
                    let res = gio::spawn_blocking(move || launch::apply(&dir)).await.unwrap_or_else(|_| Err("le lanceur a planté".into()));
                    bar.label.set_label(&res.map_or_else(|e| failed("Le fond n'a pas pu redémarrer", &e), |_| "Réglages appliqués.".into()));
                });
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
                set_playing(&bar, None);
            });
        });
    }
    let ui_for_menu = ui.clone();
    {
        let ui = ui.clone();
        let flow = flow.clone();
        let stack = stack.clone();
        let update_count = update_count.clone();
        let reload = move || {
            let library = if ui.borrow().test { wallora_library::scan_test() } else { wallora_library::scan() };
            while let Some(c) = flow.first_child() {
                flow.remove(&c);
            }
            for (i, w) in library.iter().enumerate() {
                flow.append(&card(w, i));
            }
            stack.set_visible_child_name(if library.is_empty() { "empty" } else { "grid" });
            let n = library.len();
            let mut ui = ui.borrow_mut();
            ui.library = library;
            ui.selected = None;
            drop(ui);
            update_count(n);
        };
        let reload = Rc::new(reload);
        {
            let reload = reload.clone();
            refresh.connect_clicked(move |_| reload());
        }
        {
            let ui = ui_for_menu.clone();
            which.connect_selected_notify(move |d| {
                ui.borrow_mut().test = d.selected() == 1;
                reload();
            });
        }
    }

    // Initial state: what is playing, and that wallpaper selected.
    let playing = launch::playing();
    let title_playing = playing
        .as_ref()
        .and_then(|p| ui.borrow().library.iter().find(|w| same_dir(&w.dir, p)).map(|w| w.title.clone()))
        .or_else(|| playing.as_ref().map(|p| p.display().to_string()));
    set_playing(&bar, title_playing.as_deref());
    let start = playing
        .as_ref()
        .and_then(|p| ui.borrow().library.iter().position(|w| same_dir(&w.dir, p)))
        .unwrap_or(0);
    if let Some(child) = flow.child_at_index(start as i32) {
        flow.select_child(&child);
    }

    window.present();
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().is_some_and(|a| b.canonicalize().ok().is_some_and(|b| a == b))
}

fn set_playing(bar: &Bar, title: Option<&str>) {
    match title {
        Some(t) => {
            bar.label.set_markup(&format!("Lecture en cours : <b>{}</b>", glib::markup_escape_text(t)));
            bar.stop.set_sensitive(true);
            bar.restart.set_sensitive(true);
        }
        None => {
            bar.label.set_label("Aucun fond animé en cours");
            bar.stop.set_sensitive(false);
            bar.restart.set_sensitive(false);
        }
    }
}

fn source_label(s: Source) -> &'static str {
    match s {
        Source::Steam => "Steam",
        Source::Wallora => "Wallora",
        Source::Local => "Local",
        Source::Test => "Base de test",
    }
}

/// Loads a preview off the main thread into `picture`.
/// An animated preview's middle frame: many start with a fade from black (a black first frame).
fn gif_middle(path: &Path) -> Option<gdk::Texture> {
    use image::AnimationDecoder;
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) {
        return None;
    }
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let frames = image::codecs::gif::GifDecoder::new(file).ok()?.into_frames().collect_frames().ok()?;
    let frame = frames.get(frames.len() / 2)?.buffer();
    let (w, h) = frame.dimensions();
    let bytes = glib::Bytes::from(frame.as_raw());
    Some(gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast())
}

fn load_preview(picture: &gtk::Picture, path: Option<PathBuf>) {
    picture.set_paintable(None::<&gdk::Paintable>);
    let Some(path) = path else { return };
    let picture = picture.downgrade();
    glib::spawn_future_local(async move {
        let p = path.clone();
        let tex = gio::spawn_blocking(move || gif_middle(&p).or_else(|| gdk::Texture::from_filename(&p).ok())).await.ok().flatten();
        if let (Some(picture), Some(tex)) = (picture.upgrade(), tex) {
            picture.set_paintable(Some(&tex));
        }
    });
}

fn card(w: &Wallpaper, _index: usize) -> gtk::Widget {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .width_request(CARD_W)
        .height_request(CARD_H)
        .css_classes(["wallora-thumb"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    load_preview(&picture, w.preview.clone());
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
        .label(format!("{} · {}", w.kind.label(), source_label(w.source)))
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["wallora-card"]).build();
    b.append(&picture);
    b.append(&title);
    b.append(&meta);
    if !w.kind.supported() {
        b.set_opacity(0.55);
    }
    // Fixed card width: without the clamp, the preview's own size makes the grid two columns wide.
    adw::Clamp::builder().maximum_size(CARD_W + 12).tightening_threshold(CARD_W + 12).child(&b).build().upcast()
}

fn inspector() -> Inspector {
    Inspector {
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
            .label("Copier le nom et le numéro")
            .tooltip_text("Pour signaler un fond qui s'affiche mal")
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
        apply: gtk::Button::builder().label("Appliquer").css_classes(["suggested-action", "pill"]).build(),
        note: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build(),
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
    b.append(&i.title);
    b.append(&i.copy);
    b.append(&i.meta);
    b.append(&i.tags);
    b.append(&i.apply);
    b.append(&i.note);
    b.append(&i.props);
    b.append(&i.folder);
    b
}

fn show(i: &Inspector, w: &Wallpaper) {
    load_preview(&i.picture, w.preview.clone());
    i.title.set_label(&w.title);
    let mut meta = format!("{} · {}", w.kind.label(), source_label(w.source));
    if let Some(r) = &w.rating {
        meta.push_str(&format!(" · {r}"));
    }
    i.meta.set_label(&meta);
    i.tags.set_label(&w.tags.join(" · "));
    i.tags.set_visible(!w.tags.is_empty());
    i.folder.set_label(&w.dir.display().to_string());
    let ok = w.kind.supported();
    i.apply.set_sensitive(ok);
    let reason = wallora_library::unsupported_reason(w);
    i.note.set_label(reason.unwrap_or(""));
    i.note.set_visible(reason.is_some());
    props::fill(&i.props, w);
}
