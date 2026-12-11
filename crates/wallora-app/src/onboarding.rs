//! The page shown the first time Wallora starts: a short look at the system (a spinner while it
//! looks), then what is ready and what is left, most important first, with a bar of what is done
//! and, for each step left, the button that does it or what to do by hand. Nothing is required
//! to go on: « Commencer » is always there.

use crate::i18n::{tr, trf};
use crate::{account, extension, settings, steam};
use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Where a new language (or anything else) is asked for.
const ISSUES: &str = "https://github.com/alphaziod/wallora/issues";

/// How long the spinner turns at least: the checks themselves take a few milliseconds, and a
/// page that flashes past reads as a glitch.
const LOOK_AT_LEAST: Duration = Duration::from_millis(1400);

/// One step, as the checks found it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    id: &'static str,
    title: String,
    done: bool,
    /// What the step is for, or what to do when it is not done.
    detail: String,
}

/// What was found about the system, gathered off the main thread.
#[derive(Clone, Debug, Default)]
struct Found {
    gpu: bool,
    missing_program: Option<&'static str>,
    gnome: Option<(extension::State, bool)>,
    we_assets: bool,
    steam_account: bool,
    steam_library: bool,
}

fn look() -> Found {
    let gpu = std::fs::read_dir("/dev/dri").is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("renderD")));
    let state = extension::state();
    Found {
        gpu,
        missing_program: wallora_desktop::programs::missing_required(),
        gnome: (state != extension::State::NotGnome).then(|| (state, extension::running())),
        we_assets: wallora_library::we_assets().is_some(),
        steam_account: !account::to_set_up(),
        steam_library: steam::api_library_present(),
    }
}

/// The steps, most important first: without the first two nothing plays; the GNOME extension
/// (GNOME only) makes it smooth; Wallpaper Engine's files are needed by scene wallpapers; the
/// Steam account downloads from the Workshop; Valve's library reads the Steam subscriptions.
fn steps(f: &Found) -> Vec<Step> {
    let mut out = vec![
        Step {
            id: "gpu",
            title: tr("Carte graphique"),
            done: f.gpu,
            detail: if f.gpu { tr("Trouvée : les fonds sont dessinés par elle.") } else { tr("Aucune trouvée : installe le pilote graphique de ta carte (Vulkan ou OpenGL).") },
        },
        Step {
            id: "programs",
            title: tr("Programmes du système"),
            done: f.missing_program.is_none(),
            detail: match f.missing_program {
                None => tr("Tout ce qu'il faut pour lancer un fond est là."),
                Some(p) => trf("{0} manque : Wallora en a besoin pour lancer un fond.", &[p]),
            },
        },
    ];
    if let Some((state, running)) = f.gnome {
        let done = state == extension::State::Current && running;
        out.push(Step {
            id: "extension",
            title: tr("Extension GNOME de Wallora"),
            done,
            detail: match (state, running) {
                (extension::State::Current, true) => tr("Installée et active : le fond est fluide et se met en pause sous les fenêtres."),
                (extension::State::Current, false) => tr("Installée : déconnecte-toi puis reconnecte-toi pour l'activer."),
                (extension::State::Outdated, _) => tr("Une autre version est installée : mets-la à jour."),
                _ => tr("Pas installée : sans elle, Wallora passe par Xwayland (moins fluide, sans pause sous les fenêtres)."),
            },
        });
    }
    out.extend([
        Step {
            id: "assets",
            title: tr("Wallpaper Engine"),
            done: f.we_assets,
            detail: if f.we_assets { tr("Trouvé : les fonds « scène » peuvent être dessinés.") } else { tr("Introuvable : installe Wallpaper Engine dans Steam (avec Proton). Les fonds « scène » en ont besoin ; les vidéos et images marchent sans. Ensuite, Réglages → « Copier dans Wallora » permet de le désinstaller.") },
        },
        Step {
            id: "account",
            title: tr("Compte Steam"),
            done: f.steam_account,
            detail: if f.steam_account { tr("Connecté : les téléchargements du Workshop marchent.") } else { tr("Pour télécharger des fonds depuis le Workshop. Tu peux le faire plus tard : Réglages → Steam.") },
        },
        Step {
            id: "steamlib",
            title: tr("Bibliothèque Steam de Valve"),
            done: f.steam_library,
            detail: if f.steam_library {
                tr("Trouvée : Wallora lit tes abonnements et collections Steam.")
            } else {
                trf(
                    "Pour lire tes abonnements et collections Steam. Sa licence ne permet pas de la livrer avec Wallora : « Télécharger » la prend sur crates.io (paquet steamworks-sys, celui qui sert à construire Wallora, empreinte vérifiée), « Chercher sur ce PC » dans un de tes jeux Steam. Elle est copiée dans {0}.",
                    &[&steam::user_api_dir().display().to_string()],
                )
            },
        },
    ]);
    out
}

/// The page. `done` runs when the user leaves it.
pub fn page(done: impl Fn() + 'static) -> gtk::Widget {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).build();
    column.append(&gtk::Label::builder().label(tr("Bienvenue dans Wallora")).xalign(0.0).css_classes(["title-1"]).build());
    let language = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    language.append(&settings::language_row());
    column.append(&language);
    // Only French and English for now: a request is how the next language gets picked.
    column.append(
        &gtk::Label::builder()
            .label(format!("{} <a href=\"{ISSUES}\">{ISSUES}</a>", gtk::glib::markup_escape_text(&tr("D'autres langues peuvent arriver. Tu veux la tienne ? Demande-la sur la page GitHub de Wallora : chaque demande la fait passer plus vite."))))
            .use_markup(true)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build(),
    );

    // The look at the system, then the steps.
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vhomogeneous(false).build();
    let looking = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(24).margin_bottom(24).build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(48).height_request(48).halign(gtk::Align::Center).build();
    looking.append(&spinner);
    looking.append(&gtk::Label::builder().label(tr("Wallora regarde ce qu'il faut sur ton système…")).css_classes(["dim-label"]).build());
    stack.add_named(&looking, Some("looking"));

    let ready = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    let bar = gtk::ProgressBar::builder().show_text(true).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    ready.append(&bar);
    ready.append(&list);
    stack.add_named(&ready, Some("ready"));
    column.append(&stack);

    let again = gtk::Button::builder().label(tr("Revérifier")).css_classes(["pill"]).build();
    let leave = gtk::Button::builder().label(tr("Commencer")).css_classes(["pill", "suggested-action"]).build();
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    buttons.append(&again);
    buttons.append(&leave);
    column.append(&buttons);
    leave.connect_clicked(move |_| done());

    let ui = Rc::new(Ui { stack, spinner, bar, list, again: again.clone(), shown: RefCell::new(Vec::new()) });
    check(&ui);
    {
        let ui = ui.clone();
        again.connect_clicked(move |_| check(&ui));
    }

    let clamp = adw::Clamp::builder().maximum_size(680).margin_top(32).margin_bottom(24).margin_start(12).margin_end(12).child(&column).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build().upcast()
}

struct Ui {
    stack: gtk::Stack,
    spinner: gtk::Spinner,
    bar: gtk::ProgressBar,
    list: gtk::ListBox,
    again: gtk::Button,
    /// The rows shown, removed before the next look.
    shown: RefCell<Vec<gtk::Widget>>,
}

/// Looks at the system (the spinner turns at least `LOOK_AT_LEAST`), then shows the steps.
fn check(ui: &Rc<Ui>) {
    ui.stack.set_visible_child_name("looking");
    ui.spinner.set_spinning(true);
    ui.again.set_sensitive(false);
    let ui = ui.clone();
    gtk::glib::spawn_future_local(async move {
        let found = gtk::gio::spawn_blocking(look);
        gtk::glib::timeout_future(LOOK_AT_LEAST).await;
        let found = found.await.unwrap_or_default();
        show(&ui, &steps(&found));
        ui.spinner.set_spinning(false);
        ui.again.set_sensitive(true);
        ui.stack.set_visible_child_name("ready");
    });
}

fn show(ui: &Rc<Ui>, steps: &[Step]) {
    for w in ui.shown.borrow_mut().drain(..) {
        ui.list.remove(&w);
    }
    let done = steps.iter().filter(|s| s.done).count();
    ui.bar.set_fraction(done as f64 / steps.len().max(1) as f64);
    ui.bar.set_text(Some(&trf("{0} étapes prêtes sur {1}", &[&done.to_string(), &steps.len().to_string()])));
    for (i, step) in steps.iter().enumerate() {
        let title = format!("{}. {}", i + 1, step.title);
        let icon = gtk::Image::from_icon_name(if step.done { "object-select-symbolic" } else { "dialog-warning-symbolic" });
        icon.add_css_class(if step.done { "success" } else { "warning" });
        // Only the account step has something to unfold (the login); the others are plain rows.
        let row: gtk::Widget = if !step.done && step.id == "account" {
            let row = adw::ExpanderRow::builder().title(&title).subtitle(&step.detail).expanded(true).build();
            row.add_prefix(&icon);
            row.add_row(&account::content());
            row.upcast()
        } else {
            let row = adw::ActionRow::builder().title(&title).subtitle(&step.detail).build();
            row.add_prefix(&icon);
            if !step.done {
                add_action(ui, &row, step.id);
            }
            row.upcast()
        };
        ui.list.append(&row);
        ui.shown.borrow_mut().push(row);
    }
}

/// The button of a step left, when the app can do it.
fn add_action(ui: &Rc<Ui>, row: &adw::ActionRow, id: &str) {
    let button = |label: String| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    match id {
        "extension" => {
            let b = button(tr("Installer"));
            let ui = ui.clone();
            let row2 = row.clone();
            b.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (ui, row) = (ui.clone(), row2.clone());
                gtk::glib::spawn_future_local(async move {
                    match gtk::gio::spawn_blocking(extension::install).await.unwrap_or_else(|_| Err(String::new())) {
                        Ok(()) => check(&ui),
                        Err(e) => row.set_subtitle(&trf("Échec : {0}", &[&e])),
                    }
                });
            });
            row.add_suffix(&b);
        }
        "steamlib" => {
            let download = button(tr("Télécharger (4,4 Mo)"));
            {
                let (ui, row) = (ui.clone(), row.clone());
                download.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    let (ui, row, b) = (ui.clone(), row.clone(), b.clone());
                    gtk::glib::spawn_future_local(async move {
                        match gtk::gio::spawn_blocking(steam::download_api_library).await.unwrap_or_else(|_| Err(String::new())) {
                            Ok(()) => check(&ui),
                            Err(e) => {
                                row.set_subtitle(&trf("Échec : {0}", &[&e]));
                                b.set_sensitive(true);
                            }
                        }
                    });
                });
            }
            let find = button(tr("Chercher sur ce PC"));
            let pick = button(tr("Choisir le fichier…"));
            {
                let (ui, row) = (ui.clone(), row.clone());
                find.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    let (ui, row, b) = (ui.clone(), row.clone(), b.clone());
                    gtk::glib::spawn_future_local(async move {
                        let res = gtk::gio::spawn_blocking(|| steam::fetch_api_library().map(|_| ()))
                            .await
                            .unwrap_or_else(|_| Err(String::new()));
                        match res {
                            Ok(()) => check(&ui),
                            Err(e) => {
                                row.set_subtitle(&trf("Échec : {0}", &[&e]));
                                b.set_sensitive(true);
                            }
                        }
                    });
                });
            }
            {
                let (ui, row) = (ui.clone(), row.clone());
                pick.connect_clicked(move |b| {
                    let dialog = gtk::FileDialog::builder().title(tr("Choisir libsteam_api.so")).build();
                    let (ui, row) = (ui.clone(), row.clone());
                    let window = b.root().and_downcast::<gtk::Window>();
                    dialog.open(window.as_ref(), gtk::gio::Cancellable::NONE, move |res| {
                        let Ok(file) = res else { return };
                        let Some(path) = file.path() else { return };
                        match steam::install_api_library(&path) {
                            Ok(()) => check(&ui),
                            Err(e) => row.set_subtitle(&trf("Échec : {0}", &[&e])),
                        }
                    });
                });
            }
            row.add_suffix(&pick);
            row.add_suffix(&find);
            row.add_suffix(&download);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(done: bool) -> Found {
        Found {
            gpu: done,
            missing_program: if done { None } else { Some("example") },
            gnome: Some((if done { extension::State::Current } else { extension::State::Missing }, done)),
            we_assets: done,
            steam_account: done,
            steam_library: done,
        }
    }

    #[test]
    fn the_steps_come_most_important_first() {
        let ids: Vec<&str> = steps(&all(false)).iter().map(|s| s.id).collect();
        assert_eq!(ids, ["gpu", "programs", "extension", "assets", "account", "steamlib"]);
        assert!(steps(&all(false)).iter().all(|s| !s.done));
        assert!(steps(&all(true)).iter().all(|s| s.done));
    }

    #[test]
    fn outside_gnome_there_is_no_extension_step() {
        let f = Found { gnome: None, ..all(true) };
        assert!(steps(&f).iter().all(|s| s.id != "extension"));
    }

    #[test]
    fn an_extension_waiting_for_a_login_is_not_done() {
        let f = Found { gnome: Some((extension::State::Current, false)), ..all(true) };
        assert!(!steps(&f).iter().find(|s| s.id == "extension").unwrap().done);
    }
}
