//! Starting the wallpaper with the session: an autostart entry (freedesktop's
//! `$XDG_CONFIG_HOME/autostart`) that runs `wallora-app --apply`, which plays the wallpaper
//! applied last.
//!
//! The entry goes where the desktop reads it: under GNOME, the shell's own
//! `XDG_CONFIG_HOME` (a session may keep its settings apart from the app's), else the app's.

use crate::i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// The entry's file name.
const FILE: &str = "io.github.wallora.Wallora-autostart.desktop";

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
fn program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::current_exe().ok())
}

/// The entry's text.
fn entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Wallora\nComment={}\nExec={} --apply\nIcon=io.github.wallora.Wallora\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        tr("Lance le fond d'écran animé appliqué en dernier"),
        exec_quoted(program)
    )
}

/// A path as one argument of an `Exec` key: in double quotes, with `"`, `` ` ``, `$` and `\`
/// escaped, and `%` doubled (the desktop entry specification).
fn exec_quoted(path: &Path) -> String {
    let mut out = String::from("\"");
    for c in path.to_string_lossy().chars() {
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
    crate::atomic::write_atomic(&path, entry(&program).as_bytes()).map_err(|e| trf("{0} : {1}", &[&path.display().to_string(), &e.to_string()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_the_program_with_apply_whatever_its_path() {
        let text = entry(Path::new("/opt/a b/Wallora 100%.AppImage"));
        assert!(text.contains("Exec=\"/opt/a b/Wallora 100%%.AppImage\" --apply\n"), "{text}");
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
        assert_eq!(exec_quoted(Path::new("/x/$y\"z")), "\"/x/\\\\$y\\\\\"z\"");
    }
}
