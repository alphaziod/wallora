//! « Signaler un problème » : the diagnostic report of one wallpaper, shown in full before it is copied.
//!
//! The players keep the report of their last run in `~/.cache/wallora/reports/<id>.json` (with the
//! real screens and where each layer landed on them). Without one, `wallora-report` computes it
//! offscreen. Either way the text comes from `wallora-report`, which scrubs it again.

use adw::prelude::*;
use crate::i18n::{tr, trf};
use gtk::{gio, glib};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

#[derive(Clone)]
pub struct Report {
    title: gtk::Label,
    source: gtk::Label,
    text: gtk::TextView,
    copy: gtk::Button,
    copy_name: gtk::Button,
    spinner: adw::Spinner,
    /// Name and number of the wallpaper shown, for « Copier le nom et le numéro ».
    name: Rc<std::cell::RefCell<String>>,
    /// Ignores a slow report once another wallpaper is asked for.
    asked: Rc<Cell<u64>>,
}

/// Where the players keep the report of their last run (same rule as `wallora-report`).
fn saved(id: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".cache")))?;
    Some(dir.join("wallora/reports").join(format!("{id}.json"))).filter(|p| p.is_file())
}

fn copied(button: &gtk::Button, text: &str, label: String) {
    button.clipboard().set_text(text);
    button.set_label(&tr("Copié ✓"));
    let button = button.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || button.set_label(&label));
}

const COPY: &str = "Copier le rapport";
const COPY_NAME: &str = "Copier le nom et le numéro";
/// How much of Wallora's journal a report ends with.
const JOURNAL_LINES: usize = 40;

/// The words a report's end of journal is written with, taken on the GTK thread.
struct JournalWords {
    heading: String,
    other: String,
    collection: String,
}

impl JournalWords {
    fn now() -> Self {
        Self {
            heading: tr("— Fin du journal de Wallora ({0} lignes) —"),
            other: tr("[autre fond]"),
            collection: tr("[collection]"),
        }
    }
}

/// The last lines of Wallora's journal, the wallpapers not reported and the collections hidden.
fn journal_end(reported: &[String], words: &JournalWords) -> String {
    let lines = crate::journal::tail(JOURNAL_LINES);
    if lines.is_empty() {
        return String::new();
    }
    let others: Vec<(String, String)> = wallora_library::scan()
        .into_iter()
        .filter(|w| !reported.contains(&w.id))
        .map(|w| (crate::journal::wallpaper(&w.dir), w.id))
        .collect();
    let collections: Vec<String> = crate::collections::load().into_iter().map(|c| c.name).collect();
    let lines = crate::journal::for_report(&lines, &others, &collections, (&words.other, &words.collection));
    format!("\n\n{}\n{}\n", words.heading.replace("{0}", &lines.len().to_string()), lines.join("\n"))
}

/// The page, and what fills it. `back` returns to the library.
pub fn page(back: impl Fn() + 'static) -> (gtk::Widget, Report) {
    let r = Report {
        title: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-1"]).build(),
        source: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build(),
        text: gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .top_margin(10)
            .bottom_margin(10)
            .left_margin(12)
            .right_margin(12)
            .css_classes(["card"])
            .build(),
        copy: gtk::Button::builder().label(tr(COPY)).css_classes(["suggested-action", "pill"]).sensitive(false).build(),
        copy_name: gtk::Button::builder().label(tr(COPY_NAME)).css_classes(["pill"]).build(),
        spinner: adw::Spinner::builder().visible(false).build(),
        name: Rc::default(),
        asked: Rc::default(),
    };
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    let back_button = gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name("go-previous-symbolic").label(tr("Bibliothèque")).build()).css_classes(["flat"]).halign(gtk::Align::Start).build();
    back_button.connect_clicked(move |_| back());
    column.append(&back_button);
    column.append(&gtk::Label::builder().label(tr("Signaler un problème")).xalign(0.0).css_classes(["dim-label", "caption-heading"]).build());
    column.append(&r.title);
    column.append(
        &gtk::Label::builder()
            .label(tr("Ce rapport dit où chaque calque est posé sur tes écrans et ce que le moteur a vu (shaders refusés, fichiers manquants, erreurs de scripts). Copie-le dans ton signalement avec ce qui s'affiche mal. La fin du journal de Wallora est ajoutée en bas. Il ne contient ni ton nom, ni celui de la machine, ni ton compte Steam, ni la liste de tes fonds ou de tes collections. Relis-le quand même : les noms des fonds et des calques viennent de leurs auteurs."))
            .xalign(0.0)
            .wrap(true)
            .build(),
    );
    let source_row = gtk::Box::builder().spacing(8).build();
    source_row.append(&r.spinner);
    source_row.append(&r.source);
    column.append(&source_row);
    let buttons = gtk::Box::builder().spacing(8).build();
    buttons.append(&r.copy);
    buttons.append(&r.copy_name);
    column.append(&buttons);
    column.append(&gtk::ScrolledWindow::builder().child(&r.text).vexpand(true).min_content_height(320).build());
    {
        let text = r.text.clone();
        r.copy.connect_clicked(move |b| {
            let buffer = text.buffer();
            copied(b, &buffer.text(&buffer.start_iter(), &buffer.end_iter(), false), tr(COPY));
        });
        let name = r.name.clone();
        r.copy_name.connect_clicked(move |b| copied(b, &name.borrow(), tr(COPY_NAME)));
    }
    let clamp = adw::Clamp::builder().maximum_size(900).margin_top(18).margin_bottom(18).margin_start(12).margin_end(12).child(&column).build();
    (clamp.upcast(), r)
}

impl Report {
    /// Fills the page for these wallpapers (folder, title): one report, the machine written once.
    /// `wallora-report` reads each folder and takes, from the players' last run of it, where
    /// its layers landed on the real screens and how fast it went.
    pub fn show(&self, wallpapers: &[(PathBuf, String)]) {
        let id = |dir: &Path| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let names: Vec<String> = wallpapers.iter().map(|(dir, title)| format!("{title} ({})", id(dir))).collect();
        match wallpapers {
            [(_, title)] => self.title.set_label(title),
            _ => self.title.set_label(&trf("{0} fonds à signaler", &[&wallpapers.len().to_string()])),
        }
        *self.name.borrow_mut() = names.join("\n");
        self.text.buffer().set_text("");
        self.copy.set_sensitive(false);
        self.spinner.set_visible(true);
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        let played = wallpapers.iter().filter(|(dir, _)| saved(&id(dir)).is_some()).count();
        let from = match (wallpapers.len(), played) {
            (1, 1) => tr("Avec tes écrans et la vitesse mesurée lors de la dernière lecture de ce fond."),
            (1, _) => tr("Ce fond n'a pas encore tourné depuis l'arrivée des rapports : il manque tes écrans et la vitesse. Applique-le une minute puis reviens ici."),
            (n, p) if p == n => tr("Avec tes écrans et la vitesse mesurée pour chaque fond."),
            (n, p) => trf("{0} fonds sur {1} ont tourné depuis l'arrivée des rapports : pour les autres, il manque tes écrans et la vitesse (applique-les une minute chacun pour les ajouter).", &[&p.to_string(), &n.to_string()]),
        };
        let mut args: Vec<std::ffi::OsString> = wallpapers.iter().map(|(dir, _)| dir.clone().into_os_string()).collect();
        args.push("--text".into());
        self.source.set_label(&tr("Préparation du rapport…"));
        let this = self.clone();
        let reported: Vec<String> = wallpapers.iter().map(|(dir, _)| id(dir)).collect();
        let words = JournalWords::now();
        glib::spawn_future_local(async move {
            let program = crate::launch::bin("wallora-report");
            let output = gio::spawn_blocking(move || {
                Command::new(program).args(args).output().map(|mut out| {
                    out.stdout.extend_from_slice(journal_end(&reported, &words).as_bytes());
                    out
                })
            })
            .await;
            if this.asked.get() != asked {
                return;
            }
            this.spinner.set_visible(false);
            match output {
                Ok(Ok(out)) if out.status.success() => {
                    let text = String::from_utf8_lossy(&out.stdout);
                    if crate::settings::Content::load().safe {
                        this.text.buffer().set_text(&text.lines().filter(|line| crate::settings::neutral(line)).collect::<Vec<_>>().join("\n"));
                    } else {
                        this.text.buffer().set_text(&text);
                    }
                    this.copy.set_sensitive(true);
                    this.source.set_label(&from);
                }
                Ok(Ok(out)) => {
                    let error = String::from_utf8_lossy(&out.stderr);
                    let unknown = tr("erreur inconnue");
                    let last = error.lines().rfind(|l| !l.trim().is_empty() && !l.starts_with("WARNING")).unwrap_or(unknown.as_str());
                    this.source.set_label(&trf("Le rapport n'a pas pu être fait : {0}. « Copier le nom et le numéro » reste possible.", &[last]));
                }
                _ => this.source.set_label(&tr("wallora-report est introuvable à côté de l'appli. « Copier le nom et le numéro » reste possible.")),
            }
        });
    }
}
