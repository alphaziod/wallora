//! How to install steamcmd, Valve's download tool, on the user's system: the commands to copy,
//! the user's own system first.

use adw::prelude::*;
use crate::i18n::{tr, trf};

/// Valve's own archive, for systems without a package.
const MANUAL: &str = "mkdir -p ~/.local/share/steamcmd\nd=$(mktemp -d) && curl -sqL -o \"$d/steamcmd_linux.tar.gz\" \"https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz\" && echo \"cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c  $d/steamcmd_linux.tar.gz\" | sha256sum -c - && tar zxf \"$d/steamcmd_linux.tar.gz\" -C ~/.local/share/steamcmd";

/// The commands that install steamcmd on a family of systems.
pub struct Guide {
    pub name: &'static str,
    /// The `ID` / `ID_LIKE` words of `/etc/os-release` this guide is for (none: any other system).
    ids: &'static [&'static str],
    pub commands: &'static str,
    pub note: &'static str,
}

pub const GUIDES: [Guide; 7] = [
    Guide {
        name: "Arch Linux, EndeavourOS, CachyOS, Manjaro",
        ids: &["arch", "endeavouros", "cachyos", "manjaro", "garuda", "artix"],
        commands: "yay -S steamcmd",
        note: "Paquet de l'AUR (avec paru : « paru -S steamcmd »). Il a besoin du dépôt [multilib] : active-le dans /etc/pacman.conf s'il ne l'est pas.",
    },
    Guide {
        name: "Ubuntu, Linux Mint, Pop!_OS",
        ids: &["ubuntu", "linuxmint", "pop", "neon", "zorin", "elementary"],
        commands: "sudo add-apt-repository multiverse\nsudo dpkg --add-architecture i386\nsudo apt update\nsudo apt install steamcmd",
        note: "Le paquet est dans le dépôt « multiverse ». L'installation affiche la licence de Steam à accepter.",
    },
    Guide {
        name: "Debian",
        ids: &["debian"],
        commands: "sudo dpkg --add-architecture i386\nsudo apt update\nsudo apt install steamcmd",
        note: "Le paquet est dans la section « non-free » : elle doit figurer dans tes sources APT (/etc/apt/sources.list ou /etc/apt/sources.list.d/debian.sources).",
    },
    Guide {
        name: "Fedora, RHEL, Rocky, AlmaLinux",
        ids: &["fedora", "rhel", "centos", "rocky", "almalinux", "nobara"],
        commands: "sudo dnf install glibc.i686 libstdc++.i686\nmkdir -p ~/.local/share/steamcmd\nd=$(mktemp -d) && curl -sqL -o \"$d/steamcmd_linux.tar.gz\" \"https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz\" && echo \"cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c  $d/steamcmd_linux.tar.gz\" | sha256sum -c - && tar zxf \"$d/steamcmd_linux.tar.gz\" -C ~/.local/share/steamcmd",
        note: "Pas de paquet steamcmd : on installe les bibliothèques 32 bits, puis l'archive de Valve dans le dossier où Wallora la cherche.",
    },
    Guide {
        name: "NixOS",
        ids: &["nixos"],
        commands: "# /etc/nixos/configuration.nix\nnixpkgs.config.allowUnfree = true;\nenvironment.systemPackages = [ pkgs.steamcmd ];\n\nsudo nixos-rebuild switch",
        note: "steamcmd est un paquet non libre de nixpkgs : il faut l'autoriser, puis reconstruire le système.",
    },
    Guide { name: "Gentoo", ids: &["gentoo"], commands: "sudo emerge --ask games-server/steamcmd", note: "" },
    Guide {
        name: "Autre système (archive de Valve)",
        ids: &[],
        commands: MANUAL,
        note: "L'archive officielle de Valve, dans le dossier où Wallora la cherche : elle n'est décompressée que si son empreinte SHA-256 est celle attendue. steamcmd est un programme 32 bits : il lui faut glibc et libstdc++ en 32 bits (le nom des paquets dépend du système).",
    },
];

/// The value of `key` in the text of `/etc/os-release` (quotes removed).
fn os_field(os_release: &str, key: &str) -> Option<String> {
    os_release.lines().find_map(|line| {
        let value = line.strip_prefix(key)?.strip_prefix('=')?;
        Some(value.trim().trim_matches(['"', '\'']).to_owned())
    })
}

/// Which guide suits the system `/etc/os-release` describes: by its own name first, then by the
/// family it says it is like; the archive when nothing matches.
pub fn guide_for(os_release: &str) -> usize {
    let own = os_field(os_release, "ID").unwrap_or_default().to_lowercase();
    let like = os_field(os_release, "ID_LIKE").unwrap_or_default().to_lowercase();
    let find = |word: &str| GUIDES.iter().position(|g| g.ids.contains(&word));
    find(&own).or_else(|| like.split_whitespace().find_map(find)).unwrap_or(GUIDES.len() - 1)
}

/// The commands of a guide, ready to select or copy.
fn commands(guide: &Guide) -> gtk::Box {
    let text = gtk::Label::builder().label(guide.commands).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::Char).selectable(true).hexpand(true).css_classes(["monospace"]).build();
    let copy = gtk::Button::builder().label(tr("Copier")).valign(gtk::Align::Start).build();
    let text_to_copy = guide.commands;
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(text_to_copy);
        b.set_label(&tr("Copié ✓"));
        let b = b.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || b.set_label(&tr("Copier")));
    });
    let line = gtk::Box::builder().spacing(12).margin_top(10).margin_bottom(10).margin_start(12).margin_end(12).build();
    line.append(&text);
    line.append(&copy);
    line
}

/// The guide: the commands for the user's system, the check, then the other systems.
/// `on_found` runs when "Vérifier" finds steamcmd.
pub fn widget(on_found: impl Fn() + 'static) -> gtk::Box {
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mine = guide_for(&os_release);
    let system = os_field(&os_release, "PRETTY_NAME").or_else(|| os_field(&os_release, "NAME")).unwrap_or_else(|| tr("non reconnu"));
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).build();

    let group = adw::PreferencesGroup::builder()
        .title(trf("Installer steamcmd sur {0}", &[&gtk::glib::markup_escape_text(&system)]))
        .description(tr("steamcmd est l'outil officiel de Valve pour télécharger les fonds du Workshop. Copie ces commandes dans un terminal, puis reviens ici."))
        .build();
    group.add(&adw::PreferencesRow::builder().activatable(false).child(&commands(&GUIDES[mine])).build());
    if !GUIDES[mine].note.is_empty() {
        group.add(&adw::ActionRow::builder().title(tr(GUIDES[mine].name)).subtitle(tr(GUIDES[mine].note)).build());
    }
    let check = adw::ActionRow::builder().title(tr("Une fois installé")).subtitle(tr("Wallora cherche steamcmd dans ~/.local/share/steamcmd, puis parmi les programmes du système.")).build();
    let verify = gtk::Button::builder().label(tr("Vérifier")).valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
    check.add_suffix(&verify);
    group.add(&check);
    all.append(&group);

    let group = adw::PreferencesGroup::builder().title(tr("Autres systèmes")).build();
    for (_, guide) in GUIDES.iter().enumerate().filter(|(i, _)| *i != mine) {
        let expander = adw::ExpanderRow::builder().title(tr(guide.name)).subtitle(tr(guide.note)).build();
        expander.add_row(&adw::PreferencesRow::builder().activatable(false).child(&commands(guide)).build());
        group.add(&expander);
    }
    all.append(&group);

    verify.connect_clicked(move |_| match wallora_library::steam::steamcmd() {
        Some(_) => {
            check.set_title(&tr("steamcmd est installé"));
            check.set_subtitle("");
            on_found();
        }
        None => {
            check.set_title(&tr("steamcmd n'est pas encore trouvé"));
            check.set_subtitle(&tr("Vérifie que les commandes se sont terminées sans erreur, puis réessaie."));
        }
    });
    all
}

/// Opens the guide in a window over `parent`; it closes when steamcmd is found.
pub fn open(parent: &impl IsA<gtk::Widget>, on_found: impl Fn() + 'static) {
    let dialog = adw::Dialog::builder().title(tr("Installer steamcmd")).content_width(640).content_height(620).build();
    let closing = dialog.clone();
    let guide = widget(move || {
        on_found();
        closing.close();
    });
    let clamp = adw::Clamp::builder().maximum_size(600).margin_top(12).margin_bottom(24).margin_start(12).margin_end(12).child(&guide).build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build()));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_for(os_release: &str) -> &'static str {
        GUIDES[guide_for(os_release)].name
    }

    #[test]
    fn the_right_guide_for_each_system() {
        assert!(name_for("NAME=\"EndeavourOS\"\nID=endeavouros\nID_LIKE=arch\n").starts_with("Arch Linux"));
        assert!(name_for("ID=arch\n").starts_with("Arch Linux"));
        assert!(name_for("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n").starts_with("Ubuntu"));
        // A derivative known only by its family.
        assert!(name_for("ID=tuxedo\nID_LIKE=\"ubuntu debian\"\n").starts_with("Ubuntu"));
        assert_eq!(name_for("ID=debian\n"), "Debian");
        assert_eq!(name_for("ID=raspbian\nID_LIKE=debian\n"), "Debian");
        assert!(name_for("ID=fedora\n").starts_with("Fedora"));
        assert!(name_for("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n").starts_with("Fedora"));
        assert_eq!(name_for("ID=nixos\n"), "NixOS");
        assert_eq!(name_for("ID=gentoo\n"), "Gentoo");
        // Unknown, or no file at all: Valve's archive.
        assert!(name_for("ID=void\n").starts_with("Autre système"));
        assert!(name_for("").starts_with("Autre système"));
        // "ID" is not mistaken for "ID_LIKE" or "VERSION_ID".
        assert!(name_for("VERSION_ID=\"12\"\nID_LIKE=arch\nID=mystery\n").starts_with("Arch Linux"));
    }

    /// The archive the guides download is unpacked and then run: each guide that fetches it
    /// checks it against the digest Wallora pins before unpacking anything.
    #[test]
    fn the_guides_check_valves_archive() {
        let digest = wallora_library::steam::STEAMCMD_ARCHIVE_SHA256;
        let mut checked = 0;
        for guide in &GUIDES {
            if guide.commands.contains("steamcmd_linux.tar.gz") {
                assert!(guide.commands.contains(digest), "{}", guide.name);
                assert!(guide.commands.contains("sha256sum -c"), "{}", guide.name);
                // The digest is checked before the archive is unpacked, not after.
                assert!(guide.commands.find("sha256sum -c") < guide.commands.find("tar zxf"), "{}", guide.name);
                // The archive is downloaded in a folder of its own, never at a name another
                // account could have taken in a shared temporary folder.
                assert!(!guide.commands.contains("/tmp/"), "{}", guide.name);
                assert!(guide.commands.contains("mktemp -d"), "{}", guide.name);
                checked += 1;
            }
        }
        assert_eq!(checked, 2);
        assert!(MANUAL.contains(wallora_library::steam::STEAMCMD_ARCHIVE_URL));
    }

    #[test]
    fn guides_are_usable() {
        for guide in &GUIDES {
            assert!(!guide.commands.trim().is_empty(), "{}", guide.name);
            // Nothing that deletes, and the only address is Valve's own archive.
            assert!(!guide.commands.contains("rm "), "{}", guide.name);
            for word in guide.commands.split(['"', ' ', '\n']).filter(|w| w.contains("://")) {
                assert_eq!(word, "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz", "{}", guide.name);
            }
        }
        assert_eq!(GUIDES.iter().filter(|g| g.ids.is_empty()).count(), 1);
        assert!(GUIDES.last().unwrap().ids.is_empty());
    }
}
