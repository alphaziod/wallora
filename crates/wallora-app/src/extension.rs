//! Wallora's GNOME Shell extension, carried inside the app: a package (the AppImage) has no
//! install script, so the app puts the extension where the shell looks for it and turns it on.
//! The shell loads a new or changed extension only at the next login.

use std::path::{Path, PathBuf};
use wallora_desktop::gnome;

pub const UUID: &str = "wallora@wallora.github.io";

/// The extension's files, as built into the app.
const FILES: [(&str, &str); 3] = [
    ("metadata.json", include_str!("../../../gnome-extension/wallora@wallora.github.io/metadata.json")),
    ("extension.js", include_str!("../../../gnome-extension/wallora@wallora.github.io/extension.js")),
    ("accent.js", include_str!("../../../gnome-extension/wallora@wallora.github.io/accent.js")),
];

/// Where the extension stands on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not a GNOME session: nothing to offer.
    NotGnome,
    /// The extension's folder holds no extension.
    Missing,
    /// Another version than the app's is installed.
    Outdated,
    /// The app's version is installed (running, or waiting for the next login).
    Current,
}

/// The folder the shell reads user extensions from, as this program reaches it: the shell's
/// own data folder (`XDG_DATA_HOME`, else `~/.local/share`), through `/proc/<pid>/root` when
/// the shell runs in a container.
fn folder() -> Option<PathBuf> {
    let shown = shown_folder()?;
    Some(gnome::shell_root().join(shown.strip_prefix("/").unwrap_or(&shown)))
}

/// The same folder as the shell names it: the one to tell the user.
pub fn shown_folder() -> Option<PathBuf> {
    let data = gnome::shell_env("XDG_DATA_HOME").filter(|d| d.starts_with('/')).map(PathBuf::from).or_else(|| gnome::shell_home().map(|h| h.join(".local/share")))?;
    Some(data.join("gnome-shell/extensions").join(UUID))
}

/// Whether the shell runs the extension now (it answers on the session bus).
pub fn running() -> bool {
    gnome::bus().is_some_and(|b| gnome::shell_windows(&b, &mut Vec::new()).is_some())
}

/// The state of `dir` against the app's own files.
fn state_of(dir: &Path) -> State {
    if !dir.join("metadata.json").is_file() {
        return State::Missing;
    }
    let same = FILES.iter().all(|(name, text)| std::fs::read_to_string(dir.join(name)).is_ok_and(|t| t == *text));
    if same { State::Current } else { State::Outdated }
}

/// Where the extension stands. Reads a few small files: fine on the main thread.
pub fn state() -> State {
    if gnome::shell_pid().is_none() {
        return State::NotGnome;
    }
    folder().map_or(State::Missing, |d| state_of(&d))
}

pub fn warning(state: State) -> Option<String> {
    use crate::i18n::tr;
    match state {
        State::Missing => Some(tr("Extension GNOME manquante. Installe-la pour détecter les fenêtres Wayland.")),
        State::Outdated => Some(tr("Une mise à jour de l’extension GNOME est disponible.")),
        State::NotGnome | State::Current => None,
    }
}

/// Where the version replaced by the last install is kept (outside the shell's extensions
/// folder, which would try to load it).
pub fn backup_dir() -> PathBuf {
    wallora_library::data_dir().join("gnome-extension-before")
}

/// Copies every file of `from` into a fresh `to`.
fn copy_files(from: &Path, to: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        if path.is_file()
            && let Some(name) = path.file_name()
        {
            std::fs::copy(&path, to.join(name))?;
        }
    }
    Ok(())
}

/// Writes the app's files into `dir`, replacing what was there (files of an older version
/// that this one no longer has are removed).
fn write_into(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_file() && !FILES.iter().any(|(f, _)| *f == name) {
            std::fs::remove_file(&path)?;
        }
    }
    for (name, text) in FILES {
        crate::atomic::write_atomic(&dir.join(name), text.as_bytes())?;
    }
    Ok(())
}

/// `list` (a GVariant string array, as `gsettings get` prints it) with `uuid` added, or None
/// when it is there already.
fn with_uuid(list: &str, uuid: &str) -> Option<String> {
    let items: Vec<String> = list
        .trim()
        .trim_start_matches("@as")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if items.iter().any(|i| i == uuid) {
        return None;
    }
    let all: Vec<String> = items.into_iter().chain([uuid.to_string()]).map(|i| format!("'{i}'")).collect();
    Some(format!("[{}]", all.join(", ")))
}

fn install_files(dir: &Path, backup: &Path) -> std::io::Result<()> {
    if state_of(dir) == State::Outdated {
        copy_files(dir, backup)?;
    }
    write_into(dir)
}

/// Installs or updates the extension and turns it on (GNOME's `enabled-extensions`).
/// Blocking (it runs `gsettings`): off the main thread. Err: what went wrong, for the user.
pub fn install() -> Result<(), String> {
    let result = install_logged();
    match &result {
        Ok(()) => crate::journal::info("GNOME extension installed or updated (active after logging out and in)"),
        Err(e) => crate::journal::error(format!("GNOME extension not installed: {e}")),
    }
    result
}

fn install_logged() -> Result<(), String> {
    let dir = folder().ok_or_else(|| crate::i18n::tr("GNOME Shell est introuvable."))?;
    // Nothing is replaced without a copy: the version there before can be put back.
    install_files(&dir, &backup_dir()).map_err(|e| e.to_string())?;
    let bus = gnome::bus().ok_or_else(|| crate::i18n::tr("GNOME Shell est introuvable."))?;
    let root = gnome::shell_root();
    let list = gnome::shell_setting(&root, "enabled-extensions")
        .ok_or_else(|| crate::i18n::tr("Impossible de lire les extensions activées dans GNOME."))?;
    if let Some(new) = with_uuid(&list, UUID)
        && !gnome::set_shell_setting(&root, &bus, "enabled-extensions", &new)
    {
        return Err(crate::i18n::tr("l'extension est copiée, mais GNOME n'a pas accepté de l'activer."));
    }
    Ok(())
}

/// Puts back the version the last install replaced. Err: what went wrong, for the user.
pub fn restore_backup() -> Result<(), String> {
    let result = restore_logged();
    match &result {
        Ok(()) => crate::journal::info("GNOME extension: previous version restored (active after logging out and in)"),
        Err(e) => crate::journal::error(format!("GNOME extension not restored: {e}")),
    }
    result
}

fn restore_logged() -> Result<(), String> {
    let dir = folder().ok_or_else(|| crate::i18n::tr("GNOME Shell est introuvable."))?;
    let backup = backup_dir();
    if !backup.join("metadata.json").is_file() {
        return Err(crate::i18n::tr("aucune version précédente n'est gardée."));
    }
    copy_files(&backup, &dir).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_and_upgrade_follow_the_installed_files() {
        let root = std::env::temp_dir().join(format!("wallora-upgrade-{}", std::process::id()));
        let dir = root.join("extension");
        let backup = root.join("backup");
        assert!(warning(State::NotGnome).is_none());
        assert!(warning(state_of(&dir)).is_some());
        install_files(&dir, &backup).unwrap();
        assert!(warning(state_of(&dir)).is_none());
        assert!(!backup.exists());
        std::fs::write(dir.join("extension.js"), "previous").unwrap();
        std::fs::write(dir.join("old.js"), "extra").unwrap();
        assert!(warning(state_of(&dir)).is_some());
        install_files(&dir, &backup).unwrap();
        assert_eq!(state_of(&dir), State::Current);
        assert!(!dir.join("old.js").exists());
        copy_files(&backup, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("extension.js")).unwrap(), "previous");
        assert_eq!(std::fs::read_to_string(dir.join("old.js")).unwrap(), "extra");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_uuid_is_added_once() {
        assert_eq!(with_uuid("@as []", "a@b").as_deref(), Some("['a@b']"));
        assert_eq!(with_uuid("['x@y', 'z@w']", "a@b").as_deref(), Some("['x@y', 'z@w', 'a@b']"));
        assert_eq!(with_uuid("['x@y', 'a@b']", "a@b"), None);
    }

    #[test]
    fn a_folder_is_missing_then_current_then_outdated() {
        let dir = std::env::temp_dir().join(format!("wallora-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(state_of(&dir), State::Missing);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old-part.js"), "old").unwrap();
        write_into(&dir).unwrap();
        assert_eq!(state_of(&dir), State::Current);
        assert!(!dir.join("old-part.js").exists(), "a file the new version does not have is removed");
        std::fs::write(dir.join("extension.js"), "changed").unwrap();
        assert_eq!(state_of(&dir), State::Outdated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_file_of_the_extension_is_carried() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../gnome-extension").join(UUID);
        for entry in std::fs::read_dir(source).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(FILES.iter().any(|(f, _)| *f == name), "{name} is not in FILES: the installed extension would miss it");
        }
    }
}
