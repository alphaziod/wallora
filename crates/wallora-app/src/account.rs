//! The Steam account: logging in to Steam once, so that downloads no longer ask for the password.
//! Shown once when Wallora is first started, then found in the settings ("Réglages → Steam").
//!
//! Wallora never keeps the password: it is typed here, handed to steamcmd (Valve's tool) on its
//! input when steamcmd asks for it, and forgotten. What stays on the disk is the session key
//! Steam gives steamcmd, in a folder only the user's own account can read. When steamcmd is not
//! installed, the page shows how to install it instead.

use crate::i18n::{tr, trf};
use crate::steam::{Download, Step};
use crate::workshop::{login_outcome, refusal};
use crate::{settings, steamcmd_guide};
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use wallora_library::steam::{self as workshop, SteamcmdEvent};

/// A login being made.
struct Run {
    download: Rc<Download>,
    /// The password typed, until steamcmd asks for it.
    password: Option<String>,
    logged_in: bool,
    refused: Option<String>,
}

#[derive(Clone)]
struct Widgets {
    /// "install", "login" or "session".
    states: gtk::Stack,
    account: gtk::Entry,
    password: gtk::PasswordEntry,
    code_box: gtk::Box,
    code: gtk::Entry,
    login: gtk::Button,
    cancel: gtk::Button,
    status: gtk::Label,
    who: gtk::Label,
    session_status: gtk::Label,
}

/// Which of the three states the page shows.
fn state_name(installed: bool, saved: bool) -> &'static str {
    match (installed, saved) {
        (false, _) => "install",
        (true, true) => "session",
        (true, false) => "login",
    }
}

/// What stops a login from starting, if anything.
fn missing_field(account: &str, password: &str) -> Option<&'static str> {
    if account.trim().is_empty() {
        Some("Écris ton nom de compte Steam.")
    } else if password.is_empty() {
        Some("Écris ton mot de passe Steam.")
    } else {
        None
    }
}

fn field_title(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(["caption", "dim-label"]).build()
}

fn panel() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).css_classes(["wallora-panel"]).build()
}

/// Whether there is something left to set up: steamcmd to install, or a login to make.
pub fn to_set_up() -> bool {
    !(workshop::steamcmd().is_some() && workshop::saved_login())
}

/// The page shown when Wallora is first started. `done` runs when the user leaves it.
pub fn first_launch(done: impl Fn() + 'static) -> gtk::Widget {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).build();
    column.append(&gtk::Label::builder().label(tr("Bienvenue dans Wallora")).xalign(0.0).css_classes(["title-1"]).build());
    column.append(
        &gtk::Label::builder()
            .label(tr("Tes fonds déjà téléchargés par Steam sont dans la bibliothèque. Pour en télécharger d'autres depuis le Workshop, connecte ton compte Steam. Tu peux le faire plus tard : Réglages → Steam."))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    let language = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    language.append(&settings::language_row());
    column.append(&language);
    column.append(&content());
    let leave = gtk::Button::builder().label(tr("Continuer vers la bibliothèque")).css_classes(["pill"]).halign(gtk::Align::End).build();
    leave.connect_clicked(move |_| done());
    column.append(&leave);
    let clamp = adw::Clamp::builder().maximum_size(620).margin_top(32).margin_bottom(24).margin_start(12).margin_end(12).child(&column).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build().upcast()
}

/// The Steam account itself: how to install steamcmd, the login, or the session kept.
pub fn content() -> gtk::Box {
    let saved_account = settings::load().get("steamaccount").and_then(|v| v.as_str()).unwrap_or("").to_owned();
    let w = Widgets {
        states: gtk::Stack::builder().vhomogeneous(false).transition_type(gtk::StackTransitionType::Crossfade).build(),
        account: gtk::Entry::builder().text(&saved_account).activates_default(false).build(),
        password: gtk::PasswordEntry::builder().show_peek_icon(true).build(),
        code_box: gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).visible(false).build(),
        code: gtk::Entry::builder().hexpand(true).placeholder_text(tr("Code reçu par e-mail ou affiché par l'application Steam")).build(),
        login: gtk::Button::builder().label(tr("Se connecter")).css_classes(["suggested-action", "pill"]).halign(gtk::Align::Start).build(),
        cancel: gtk::Button::builder().label(tr("Annuler")).css_classes(["pill"]).halign(gtk::Align::Start).visible(false).build(),
        status: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build(),
        who: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["title-3"]).build(),
        session_status: gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build(),
    };
    let run: Rc<RefCell<Option<Run>>> = Rc::new(RefCell::new(None));

    // --- not logged in ---
    let login_panel = panel();
    login_panel.append(&gtk::Label::builder().label(tr("Connexion à Steam")).xalign(0.0).css_classes(["title-3"]).build());
    login_panel.append(&gtk::Label::builder().label(tr("Une seule fois : ensuite les téléchargements du Workshop ne redemandent plus ton mot de passe. Ton compte doit posséder Wallpaper Engine.")).xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
    login_panel.append(&field_title(&tr("Nom de compte Steam")));
    login_panel.append(&w.account);
    login_panel.append(&field_title(&tr("Mot de passe")));
    login_panel.append(&w.password);
    let send_code = gtk::Button::builder().label(tr("Valider le code")).css_classes(["suggested-action"]).build();
    let code_line = gtk::Box::builder().spacing(8).build();
    code_line.append(&w.code);
    code_line.append(&send_code);
    w.code_box.append(&field_title(&tr("Code Steam Guard")));
    w.code_box.append(&code_line);
    login_panel.append(&w.code_box);
    let buttons = gtk::Box::builder().spacing(8).margin_top(6).build();
    buttons.append(&w.login);
    buttons.append(&w.cancel);
    login_panel.append(&buttons);
    login_panel.append(&w.status);
    w.states.add_named(&login_panel, Some("login"));

    // --- a session is kept ---
    let session_panel = panel();
    session_panel.append(&w.who);
    session_panel.append(&gtk::Label::builder().label(tr("Session gardée : les téléchargements du Workshop ne redemandent pas ton mot de passe.")).xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
    let logout = gtk::Button::builder().label(tr("Se déconnecter")).css_classes(["pill"]).halign(gtk::Align::Start).margin_top(6).build();
    session_panel.append(&logout);
    session_panel.append(&w.session_status);
    w.states.add_named(&session_panel, Some("session"));

    // --- steamcmd is missing ---
    let install_panel = panel();
    {
        let w2 = w.clone();
        install_panel.append(&steamcmd_guide::widget(move || {
            refresh(&w2);
            w2.status.set_label(&tr("steamcmd est installé. Tu peux te connecter."));
        }));
    }
    w.states.add_named(&install_panel, Some("install"));

    // --- together ---
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).build();
    all.append(&w.states);
    all.append(
        &gtk::Label::builder()
            .label(tr("Wallora n'enregistre jamais ton mot de passe. Il le donne une fois à steamcmd, l'outil de téléchargement de Valve. Steam remet alors à steamcmd une clé de session : c'est elle qui reste sur ce disque, dans un dossier que seul ton compte utilisateur peut lire. « Se déconnecter » l'efface."))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );

    // --- behaviour ---
    if let Err(e) = workshop::secure_home(&workshop::steamcmd_home()) {
        eprintln!("steamcmd's folder could not be closed to other accounts: {e}");
    }
    refresh(&w);
    {
        // Something may have changed elsewhere (a download that logged in, steamcmd installed).
        let (w2, run) = (w.clone(), run.clone());
        all.connect_map(move |_| {
            if run.borrow().is_none() {
                refresh(&w2);
            }
        });
    }
    {
        let (w2, run) = (w.clone(), run.clone());
        w.login.connect_clicked(move |_| start(&w2, &run));
        let login = w.login.clone();
        w.password.connect_activate(move |_| login.emit_clicked());
        let password = w.password.clone();
        w.account.connect_activate(move |_| {
            password.grab_focus();
        });
    }
    {
        let (w2, run) = (w.clone(), run.clone());
        w.cancel.connect_clicked(move |_| {
            if let Some(r) = run.borrow_mut().take() {
                r.download.cancel();
            }
            idle(&w2, &tr("Connexion annulée."));
        });
    }
    {
        let (w2, run) = (w.clone(), run.clone());
        send_code.connect_clicked(move |_| {
            let code = w2.code.text().trim().to_owned();
            if code.is_empty() {
                return;
            }
            if let Some(r) = run.borrow().as_ref() {
                r.download.answer(&code);
                w2.code.set_text("");
                w2.code_box.set_visible(false);
                w2.status.set_label(&tr("Connexion à Steam…"));
            }
        });
        let send = send_code.clone();
        w.code.connect_activate(move |_| send.emit_clicked());
    }
    {
        let w2 = w.clone();
        logout.connect_clicked(move |button| {
            let dialog = adw::AlertDialog::new(Some(&tr("Se déconnecter de Steam ?")), Some(&tr("La session gardée par steamcmd est effacée de cet ordinateur. Ton mot de passe sera redemandé à la prochaine connexion.")));
            let (cancel, forget) = (tr("Annuler"), tr("Se déconnecter"));
            dialog.add_responses(&[("cancel", cancel.as_str()), ("forget", forget.as_str())]);
            dialog.set_response_appearance("forget", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let w3 = w2.clone();
            dialog.connect_response(None, move |_, response| {
                if response != "forget" {
                    return;
                }
                match workshop::forget_login(&workshop::steamcmd_home()) {
                    Ok(()) => {
                        refresh(&w3);
                        w3.status.set_label(&tr("Session effacée de cet ordinateur."));
                    }
                    Err(e) => w3.session_status.set_label(&trf("La session n'a pas pu être effacée : {0}", &[&e.to_string()])),
                }
            });
            dialog.present(Some(button));
        });
    }
    all
}

/// Shows the state that matches what is on the disk.
fn refresh(w: &Widgets) {
    w.states.set_visible_child_name(state_name(workshop::steamcmd().is_some(), workshop::saved_login()));
    let account = settings::load().get("steamaccount").and_then(|v| v.as_str()).unwrap_or("").to_owned();
    w.who.set_label(&if account.is_empty() { tr("Connecté à Steam") } else { trf("Connecté : {0}", &[&account]) });
    w.session_status.set_label("");
}

/// No login is being made any more: the form is usable again.
fn idle(w: &Widgets, text: &str) {
    w.login.set_sensitive(true);
    w.account.set_sensitive(true);
    w.password.set_sensitive(true);
    w.cancel.set_visible(false);
    w.code_box.set_visible(false);
    w.code.set_text("");
    w.status.set_label(text);
}

/// Logs in with steamcmd, and nothing else.
fn start(w: &Widgets, run: &Rc<RefCell<Option<Run>>>) {
    if run.borrow().is_some() {
        return;
    }
    let (account, password) = (w.account.text().trim().to_owned(), w.password.text().to_string());
    if let Some(why) = missing_field(&account, &password) {
        w.status.set_label(&tr(why));
        if account.is_empty() { w.account.grab_focus() } else { w.password.grab_focus() };
        return;
    }
    let mut cfg = settings::load();
    cfg.insert("steamaccount".into(), account.clone().into());
    settings::save(&cfg);

    let download = match Download::start(&account, &[], 0) {
        Ok(d) => Rc::new(d),
        Err(why) => {
            w.status.set_label(&trf("steamcmd n'a pas pu démarrer : {0}", &[why.as_str()]));
            return;
        }
    };
    // The password leaves the screen at once; it is kept only until steamcmd asks for it.
    w.password.set_text("");
    *run.borrow_mut() = Some(Run { download: download.clone(), password: Some(password), logged_in: false, refused: None });
    w.login.set_sensitive(false);
    w.account.set_sensitive(false);
    w.password.set_sensitive(false);
    w.cancel.set_visible(true);
    w.status.set_label(&tr("Connexion à Steam… (la première fois, steamcmd se met d'abord à jour : une minute ou deux)"));

    let (w, run) = (w.clone(), run.clone());
    glib::timeout_add_local(Duration::from_millis(150), move || {
        // Cancelled: nothing left to follow.
        if !run.borrow().as_ref().is_some_and(|r| Rc::ptr_eq(&r.download, &download)) {
            return glib::ControlFlow::Break;
        }
        for step in download.take() {
            match step {
                Step::Event(SteamcmdEvent::WantsPassword) => {
                    let password = run.borrow_mut().as_mut().and_then(|r| r.password.take());
                    match password {
                        Some(password) => download.answer(&password),
                        None => {
                            // Asked a second time: the one typed was not taken.
                            if let Some(r) = run.borrow_mut().take() {
                                r.download.cancel();
                            }
                            idle(&w, &tr("Steam redemande le mot de passe : il n'a pas été accepté. Réessaie."));
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                Step::Event(SteamcmdEvent::WantsGuardCode) => {
                    w.status.set_label(&tr("Steam demande un code Steam Guard."));
                    w.code_box.set_visible(true);
                    w.code.grab_focus();
                }
                Step::Event(SteamcmdEvent::WantsPhoneApproval) => w.status.set_label(&tr("Valide la connexion dans l'application Steam de ton téléphone.")),
                Step::Event(SteamcmdEvent::LoggedIn) => {
                    if let Some(r) = run.borrow_mut().as_mut() {
                        r.logged_in = true;
                    }
                    w.status.set_label(&tr("Connecté. steamcmd enregistre la session…"));
                }
                Step::Event(SteamcmdEvent::LoginRefused(why)) => {
                    if let Some(r) = run.borrow_mut().as_mut() {
                        r.refused = Some(refusal(&why));
                    }
                }
                Step::Event(_) => {}
                Step::Finished(_) => {
                    let Some(r) = run.borrow_mut().take() else { return glib::ControlFlow::Break };
                    if let Err(e) = workshop::secure_home(&workshop::steamcmd_home()) {
                        eprintln!("steamcmd's folder could not be closed to other accounts: {e}");
                    }
                    let saved = workshop::saved_login();
                    let text = login_outcome(r.refused.as_deref(), r.logged_in, saved);
                    idle(&w, &text);
                    refresh(&w);
                    w.session_status.set_label(&if saved && r.logged_in { tr("Connexion réussie.") } else { String::new() });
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

    #[test]
    fn page_states_and_form() {
        assert_eq!(state_name(false, false), "install");
        // A session without steamcmd cannot be used: installing comes first.
        assert_eq!(state_name(false, true), "install");
        assert_eq!(state_name(true, true), "session");
        assert_eq!(state_name(true, false), "login");
        assert_eq!(missing_field("  ", "x"), Some("Écris ton nom de compte Steam."));
        // An empty password is never sent to Steam.
        assert_eq!(missing_field("moi", ""), Some("Écris ton mot de passe Steam."));
        assert_eq!(missing_field("moi", "secret"), None);
    }
}
