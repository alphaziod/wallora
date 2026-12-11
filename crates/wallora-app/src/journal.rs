//! Wallora's own journal: one plain line per thing that happened, from every Wallora program
//! (the window, the rotation timer, the shortcuts), in `~/.local/state/wallora/journal.log`.
//!
//! `2026-12-11 14:32:05  rotation  INFO   DP-1 → Ocean (1234567890), rotation`
//!
//! The wallpaper's own player keeps its log apart (`~/.cache/wallora/current.log`): this one
//! says what Wallora decided and why. The home folder is written as `~`. Above 1 MB the file
//! becomes `journal.old.log` (the one before is dropped), so it never grows without end.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

static SOURCE: OnceLock<&'static str> = OnceLock::new();

/// Which Wallora program writes: `app`, `rotation`, `shortcut`, `x11-keys`, `command`.
/// Set once, first thing in `main`; later calls are ignored.
pub fn set_source(source: &'static str) {
    let _ = SOURCE.set(source);
}

fn source() -> &'static str {
    SOURCE.get().copied().unwrap_or("app")
}

/// `$XDG_STATE_HOME/wallora`, or `~/.local/state/wallora`.
pub fn dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".local/state"))
        .join("wallora")
}

pub fn path() -> PathBuf {
    dir().join("journal.log")
}

pub fn old_path() -> PathBuf {
    dir().join("journal.old.log")
}

pub fn info(message: impl AsRef<str>) {
    write(Level::Info, message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write(Level::Warn, message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write(Level::Error, message.as_ref());
}

/// Writes one line. Never fails the caller: a journal that cannot be written is skipped.
pub fn write(level: Level, message: &str) {
    if cfg!(test) {
        return;
    }
    let line = line(&now(), source(), level, message, std::env::var("HOME").ok().as_deref());
    let _ = append(&path(), &old_path(), &line);
}

/// The line as written: date, program, level, then the message on one line, home as `~`.
fn line(time: &str, source: &str, level: Level, message: &str, home: Option<&str>) -> String {
    let mut text = message.trim().replace(['\n', '\r'], " ⏎ ");
    if let Some(home) = home.filter(|h| h.len() > 1) {
        text = text.replace(home, "~");
    }
    format!("{time}  {source:<8}  {}  {text}\n", level.tag())
}

/// Appends in one `write` call (lines from several programs do not mix), after moving a full
/// journal aside.
fn append(path: &Path, old: &Path, line: &str) -> std::io::Result<()> {
    if !path.is_absolute() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LIMIT) {
        std::fs::rename(path, old)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

fn now() -> String {
    gtk::glib::DateTime::now_local()
        .ok()
        .and_then(|t| t.format("%Y-%m-%d %H:%M:%S").ok())
        .map_or_else(|| "????-??-?? ??:??:??".to_owned(), |s| s.to_string())
}

/// A wallpaper as people know it: its title and Workshop number, else its folder name.
pub fn wallpaper(dir: &Path) -> String {
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let title = std::fs::read(dir.join("project.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["title"].as_str().map(|t| t.trim().to_owned()))
        .filter(|t| !t.is_empty());
    match title {
        Some(title) => format!("{title} ({id})"),
        None => id,
    }
}

/// Writes panics to the journal too (then the usual message on stderr).
pub fn catch_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let what = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        error(format!("crash{place}: {what}"));
        previous(info);
    }));
}

/// The last `n` lines, oldest first, taken from the old journal too when the current one is short.
pub fn tail(n: usize) -> Vec<String> {
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let current = read(path());
    let mut lines: Vec<String> = current.lines().map(str::to_owned).collect();
    if lines.len() < n {
        let older = read(old_path());
        let mut all: Vec<String> = older.lines().map(str::to_owned).collect();
        all.append(&mut lines);
        lines = all;
    }
    let skip = lines.len().saturating_sub(n);
    lines.split_off(skip)
}

/// Whether a journal line is a warning or an error.
pub fn is_problem(line: &str) -> bool {
    line.contains("  WARN   ") || line.contains("  ERROR  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_event_with_home_hidden() {
        let l = line("2026-12-11 14:32:05", "rotation", Level::Warn, "  no file\n/srv/someone/x\n", Some("/srv/someone"));
        assert_eq!(l, "2026-12-11 14:32:05  rotation  WARN   no file ⏎ ~/x\n");
        assert!(is_problem(&l));
        assert!(!is_problem(&line("t", "app", Level::Info, "a WARN b", None)));
    }

    #[test]
    fn a_full_journal_moves_aside() {
        let dir = std::env::temp_dir().join(format!("wallora-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (path, old) = (dir.join("journal.log"), dir.join("journal.old.log"));
        append(&path, &old, "first\n").unwrap();
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&vec![b'x'; LIMIT as usize]).unwrap();
        append(&path, &old, "after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
        assert!(std::fs::read_to_string(&old).unwrap().starts_with("first\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wallpaper_is_named_by_title_and_number() {
        let dir = std::env::temp_dir().join(format!("wallora-journal-w{}", std::process::id())).join("123");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(wallpaper(&dir), "123");
        std::fs::write(dir.join("project.json"), r#"{"title":" Ocean "}"#).unwrap();
        assert_eq!(wallpaper(&dir), "Ocean (123)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
