//! Starting the wallpaper with the session: an autostart entry (freedesktop's
//! `$XDG_CONFIG_HOME/autostart`) that runs `wallora-app --apply`, which plays the wallpaper
//! applied last.
//!
//! The entry goes where the desktop reads it: under GNOME, the shell's own
//! `XDG_CONFIG_HOME` (a session may keep its settings apart from the app's), else the app's.

use crate::i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// The entry's file name.
pub(crate) const SHORTCUTS: &str = "io.github.wallora.Wallora-shortcuts.desktop";
pub(crate) const FILE: &str = "io.github.wallora.Wallora-autostart.desktop";

/// The desktop's own configuration folder: under GNOME, the shell's `XDG_CONFIG_HOME` (a
/// session may keep its settings apart from the app's), else the app's. The desktop's
/// programs read their autostart entries and their GTK styles there.
pub fn desktop_config_home() -> Option<PathBuf> {
    let shell = wallora_desktop::gnome::shell_env("XDG_CONFIG_HOME").filter(|p| p.starts_with('/'));
    if let Some(config) = shell {
        let root = wallora_desktop::gnome::shell_root();
        return Some(root.join(config.trim_start_matches('/')));
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    config.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// The folder the desktop reads its autostart entries from.
fn dir() -> Option<PathBuf> {
    Some(desktop_config_home()?.join("autostart"))
}

/// Whether the wallpaper starts with the session.
pub fn enabled() -> bool {
    dir().is_some_and(|d| d.join(FILE).is_file())
}

/// The program the entry runs: the AppImage itself when the app runs from one (the path
/// inside it changes at every start), else this program.
pub(crate) fn program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| crate::update_install::own_exe().ok())
}

/// The app's own folders, given to the entry: the desktop starts it with the session's
/// environment, and a session that keeps its settings apart (its own `XDG_CONFIG_HOME`, as
/// GNOME's) would make `--apply` look for the last wallpaper in a folder the app never wrote.
pub(crate) fn app_folders() -> [(&'static str, PathBuf); 3] {
    [
        ("XDG_CONFIG_HOME", crate::launch::config_base()),
        ("XDG_DATA_HOME", crate::launch::data_base()),
        ("XDG_CACHE_HOME", crate::launch::cache_base()),
    ]
}

/// The entry's text: `program --apply` with the app's `folders`.
pub(crate) fn entry(program: &Path, folders: &[(&str, PathBuf)]) -> String {
    let mut exec = String::from("env");
    for (var, dir) in folders {
        exec.push(' ');
        exec.push_str(&exec_quoted(&format!("{var}={}", dir.display())));
    }
    format!(
        "[Desktop Entry]\nType=Application\nName=Wallora\nComment={}\nExec={exec} {} --apply\nIcon=io.github.wallora.Wallora\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        tr("Lance le fond d'écran animé appliqué en dernier"),
        exec_quoted(&program.to_string_lossy())
    )
}

/// A text as one argument of an `Exec` key: in double quotes, with `"`, `` ` ``, `$` and `\`
/// escaped, and `%` doubled (the desktop entry specification).
pub(crate) fn exec_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                // The value is read as a string first: the backslash itself is escaped too.
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// X11 shortcuts have their own entry even when the wallpaper does not start at login.
pub fn shortcuts(on: bool) -> Result<(), String> {
    let dir = dir().ok_or_else(|| tr("Dossier de démarrage automatique introuvable."))?;
    let path = dir.join(SHORTCUTS);
    if !on {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let program = program().ok_or_else(|| tr("Programme Wallora introuvable."))?;
    let text = entry(&program, &app_folders()).replace(" --apply\n", " --x11-hotkeys\n")
        .replace("Name=Wallora\n", "Name=Wallora X11\n");
    crate::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())
}

/// Turns starting with the session on or off. Says what went wrong, for the user.
pub fn set(on: bool) -> Result<(), String> {
    let dir = dir().ok_or_else(|| tr("Dossier de démarrage automatique introuvable."))?;
    let path = dir.join(FILE);
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(trf("{0} : {1}", &[&path.display().to_string(), &e.to_string()])),
            _ => Ok(()),
        };
    }
    let program = program().ok_or_else(|| tr("Programme Wallora introuvable."))?;
    std::fs::create_dir_all(&dir).map_err(|e| trf("{0} : {1}", &[&dir.display().to_string(), &e.to_string()]))?;
    crate::atomic::write_atomic(&path, entry(&program, &app_folders()).as_bytes()).map_err(|e| trf("{0} : {1}", &[&path.display().to_string(), &e.to_string()]))
}

/// When the wallpaper starts with the session, writes the entry again if it no longer runs
/// this program with the app's folders (an older entry, a program moved). The app's window
/// calls it at start: never `--apply`, which runs with the session's environment.
pub fn refresh() {
    let (Some(dir), Some(program)) = (dir(), program()) else { return };
    let path = dir.join(FILE);
    let Ok(now) = std::fs::read_to_string(&path) else { return };
    let wanted = entry(&program, &app_folders());
    if now != wanted
        && let Err(e) = crate::atomic::write_atomic(&path, wanted.as_bytes())
    {
        problem!("autostart entry not updated ({}): {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_the_program_with_apply_whatever_its_path() {
        let folders = [("XDG_CONFIG_HOME", PathBuf::from("/srv/u/.config")), ("XDG_DATA_HOME", PathBuf::from("/srv/u/my data"))];
        let text = entry(Path::new("/opt/a b/Wallora 100%.AppImage"), &folders);
        assert!(text.contains("Exec=env \"XDG_CONFIG_HOME=/srv/u/.config\" \"XDG_DATA_HOME=/srv/u/my data\" \"/opt/a b/Wallora 100%%.AppImage\" --apply\n"), "{text}");
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
        assert_eq!(exec_quoted("/x/$y\"z"), "\"/x/\\\\$y\\\\\"z\"");
    }
}
