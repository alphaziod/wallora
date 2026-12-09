//! The external programs Wallora runs, and whether this machine has them.
//!
//! A `PATH` lookup only: no program is run to find out whether it is there. What a missing
//! program costs is written here in French; the application translates it with `tr()`.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;

/// One program Wallora runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    /// The name looked up in `PATH`.
    pub name: &'static str,
    /// Found as an executable file of one of the `PATH` folders.
    pub found: bool,
    /// Wallora cannot start a wallpaper without it.
    pub required: bool,
    /// What is lost without it, in French (the application translates it).
    pub loses: &'static str,
    /// The package that holds it, where it is known (`Arch : … · Fedora : … · Ubuntu : …`).
    pub packages: &'static str,
}

/// Every program Wallora runs: its name, whether Wallora cannot start without it, what is lost
/// without it, and the package that holds it. `sh` is not here: only the tests run it.
const PROGRAMS: [(&str, bool, &str, &str); 11] = [
    ("systemd-run", true, "Wallora ne peut pas lancer de fond", "Arch : systemd · Fedora : systemd · Ubuntu : systemd"),
    ("systemctl", true, "Wallora ne peut pas lancer ni arrêter de fond", "Arch : systemd · Fedora : systemd · Ubuntu : systemd"),
    ("ffmpeg", false, "les fonds vidéo et l'aperçu de la fenêtre de cadrage", "Arch : ffmpeg · Fedora : ffmpeg-free · Ubuntu : ffmpeg"),
    ("ffprobe", false, "les fonds vidéo (durée et taille de l'image)", "Arch : ffmpeg · Fedora : ffmpeg-free · Ubuntu : ffmpeg"),
    ("parec", false, "les fonds réactifs au son", "Arch : libpulse · Fedora : pulseaudio-utils · Ubuntu : pulseaudio-utils"),
    ("busctl", false, "l'extension GNOME, le curseur et la couleur d'accent", "Arch : systemd · Fedora : systemd · Ubuntu : systemd"),
    ("dbus-monitor", false, "le curseur et le suivi des écrans sous GNOME", "Arch : dbus · Fedora : dbus · Ubuntu : dbus"),
    ("gsettings", false, "la couleur d'accent et l'image de fond de GNOME", "Arch : glib2 · Fedora : glib2 · Ubuntu : libglib2.0-bin"),
    ("fc-match", false, "les polices système des fonds", "Arch : fontconfig · Fedora : fontconfig · Ubuntu : fontconfig"),
    ("kill", false, "l'arrêt des fonds restés en arrière-plan", "Arch : procps-ng · Fedora : procps-ng · Ubuntu : procps"),
    ("steamcmd", false, "les téléchargements du Workshop", "Ubuntu : steamcmd"),
];

/// Every program Wallora runs, with what this machine has.
pub fn programs() -> Vec<Program> {
    programs_in(std::env::var_os("PATH").as_deref())
}

/// Every program Wallora runs, looked up in `path`.
fn programs_in(path: Option<&OsStr>) -> Vec<Program> {
    PROGRAMS
        .iter()
        .map(|&(name, required, loses, packages)| Program { name, found: in_path(path, name), required, loses, packages })
        .collect()
}

/// The first program without which Wallora cannot start a wallpaper and that `path` does not
/// hold; `None` when both are there.
pub fn missing_required() -> Option<&'static str> {
    missing_required_in(std::env::var_os("PATH").as_deref())
}

fn missing_required_in(path: Option<&OsStr>) -> Option<&'static str> {
    PROGRAMS.iter().find(|&&(name, required, ..)| required && !in_path(path, name)).map(|&(name, ..)| name)
}

/// Whether `program` is an executable file of one of the folders of `path`. An unset or
/// empty `path` finds nothing, and an empty entry is not a folder to look into (it would be
/// the working directory).
pub fn in_path(path: Option<&OsStr>, program: &str) -> bool {
    let Some(path) = path else { return false };
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .any(|dir| std::fs::metadata(dir.join(program)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A folder of this test's own, removed when the test ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("wallora-programs-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        /// An empty file with `mode`.
        fn file(&self, name: &str, mode: u32) -> &Self {
            use std::os::unix::fs::PermissionsExt;
            let path = self.0.join(name);
            std::fs::write(&path, b"").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            self
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn os(&self) -> Option<&OsStr> {
            Some(self.0.as_os_str())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_program_that_is_there_is_found() {
        let dir = Dir::new("there");
        dir.file("ffmpeg", 0o755);
        assert!(in_path(dir.os(), "ffmpeg"), "an executable file of a PATH folder");
    }

    #[test]
    fn a_program_that_is_not_there_is_not_found() {
        let dir = Dir::new("absent");
        dir.file("ffmpeg", 0o755);
        assert!(!in_path(dir.os(), "parec"), "another program of the same folder");
        let empty = Dir::new("empty");
        assert!(!in_path(empty.os(), "ffmpeg"), "nothing at all");
    }

    #[test]
    fn a_file_that_is_not_executable_is_not_a_program() {
        let dir = Dir::new("noexec");
        dir.file("ffmpeg", 0o644);
        assert!(!in_path(dir.os(), "ffmpeg"), "a file nobody may run");
        // One execution bit is enough, whoever it belongs to.
        dir.file("parec", 0o500);
        assert!(in_path(dir.os(), "parec"), "an executable for its owner");
    }

    #[test]
    fn an_unset_path_finds_nothing() {
        assert!(!in_path(None, "ffmpeg"), "no PATH at all");
        assert!(!in_path(Some(OsStr::new("")), "ffmpeg"), "an empty PATH");
        // An empty entry between two real folders is not the working directory.
        let dir = Dir::new("blank");
        let with_blank = std::ffi::OsString::from(format!("{}::{}", dir.path().display(), dir.path().display()));
        assert!(!in_path(Some(&with_blank), "ffmpeg"), "nothing but empty entries");
    }

    #[test]
    fn a_program_of_any_folder_of_the_path_is_found() {
        let first = Dir::new("first");
        let second = Dir::new("second");
        second.file("parec", 0o755);
        let both = std::ffi::OsString::from(format!("{}:{}", first.path().display(), second.path().display()));
        assert!(in_path(Some(&both), "parec"), "the second folder of the PATH");
        assert!(!in_path(Some(&both), "ffmpeg"), "in neither");
    }

    #[test]
    fn a_folder_named_like_the_program_is_not_a_program() {
        let dir = Dir::new("folder");
        std::fs::create_dir_all(dir.path().join("ffmpeg")).unwrap();
        assert!(!in_path(dir.os(), "ffmpeg"), "a folder, not a file");
    }

    #[test]
    fn every_program_wallora_runs_is_listed_with_what_it_costs() {
        let all = programs_in(None);
        let names: Vec<&str> = all.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            ["systemd-run", "systemctl", "ffmpeg", "ffprobe", "parec", "busctl", "dbus-monitor", "gsettings", "fc-match", "kill", "steamcmd"],
            "{names:?}"
        );
        // Only the two systemd programs stop Wallora from starting a wallpaper.
        let required: Vec<&str> = all.iter().filter(|p| p.required).map(|p| p.name).collect();
        assert_eq!(required, ["systemd-run", "systemctl"], "{required:?}");
        for p in &all {
            assert!(!p.loses.trim().is_empty(), "{} says nothing of what is lost", p.name);
            assert!(!p.packages.trim().is_empty(), "{} names no package", p.name);
        }
    }

    #[test]
    fn a_machine_without_the_systemd_programs_cannot_start_a_wallpaper() {
        let nothing = Dir::new("no-systemd");
        assert_eq!(missing_required_in(nothing.os()), Some("systemd-run"), "the first one missing");
        // One of the two is enough to stop a launch.
        nothing.file("systemd-run", 0o755);
        assert_eq!(missing_required_in(nothing.os()), Some("systemctl"), "the other one");
        // Both there: nothing stops a launch.
        nothing.file("systemctl", 0o755);
        assert_eq!(missing_required_in(nothing.os()), None);
        // A program that is only a feature is never required.
        let dir = Dir::new("features");
        dir.file("systemd-run", 0o755).file("systemctl", 0o755).file("ffmpeg", 0o755);
        assert_eq!(missing_required_in(dir.os()), None);
        assert!(programs_in(dir.os()).iter().any(|p| p.name == "parec" && !p.found && !p.required), "parec is missing and only costs a feature");
    }
}
