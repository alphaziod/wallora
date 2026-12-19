//! Publish only complete files. Keep the displaced files in the same directories until
//! every launcher and player is in place, so undo needs no further copies or free space.
use crate::{autostart, launch, update::{ASSET, previous_of}};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn destination() -> PathBuf {
    launch::data_base().join("wallora/app").join(ASSET)
}

const ICONS: [(&str, &[u8]); 2] = [
    ("48x48", include_bytes!("../../../data/icons/hicolor/48x48/apps/io.github.wallora.Wallora.png")),
    ("256x256", include_bytes!("../../../data/icons/hicolor/256x256/apps/io.github.wallora.Wallora.png")),
];

/// Gives the user's menu entry its icon when it has none. Done at start, not by the update:
/// an update is run by the version before, and those up to 0.21a wrote the entry alone.
pub fn ensure_icon() {
    if let Err(e) = ensure_icon_in(&launch::data_base()) {
        problem!("menu icon: {e}");
    }
}

fn ensure_icon_in(data: &Path) -> io::Result<()> {
    if !data.join("applications/io.github.wallora.Wallora.desktop").try_exists()? {
        return Ok(());
    }
    let theme = data.join("icons/hicolor");
    let mut changes = vec![];
    for (size, png) in ICONS {
        let icon = theme.join(size).join("apps/io.github.wallora.Wallora.png");
        if !icon.try_exists()? {
            changes.push(Change::bytes(&icon, png)?);
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    publish(changes)?;
    // An icon cache older than the theme's folder is ignored: without this, the menu would
    // trust a cache that does not list the new icon.
    File::open(theme)?.set_modified(std::time::SystemTime::now())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> io::Result<Self> {
        fs::create_dir_all(parent)?;
        for n in 0..256 {
            let path = parent.join(format!(".wallora-update-{}-{n}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("no temporary folder available"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Change {
    target: PathBuf,
    scratch: Scratch,
    applied: bool,
}

impl Change {
    fn new(target: &Path) -> io::Result<Self> {
        let scratch = Scratch::new(target.parent().ok_or_else(|| io::Error::other("missing parent"))?)?;
        if target.try_exists()? {
            if !target.is_file() {
                return Err(io::Error::other(format!("{}: not a file", target.display())));
            }
            fs::hard_link(target, scratch.0.join("old"))?;
        }
        Ok(Self { target: target.into(), scratch, applied: false })
    }

    fn staged(&self) -> PathBuf {
        self.scratch.0.join("new")
    }

    fn text(target: &Path, text: &str) -> io::Result<Self> {
        Self::bytes(target, text.as_bytes())
    }

    fn bytes(target: &Path, bytes: &[u8]) -> io::Result<Self> {
        let change = Self::new(target)?;
        let mut file = File::create_new(change.staged())?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(change)
    }

    fn executable(target: &Path, source: &Path) -> io::Result<Self> {
        let change = Self::new(target)?;
        fs::copy(source, change.staged())?;
        let file = File::open(change.staged())?;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
        file.sync_all()?;
        Ok(change)
    }

    fn apply(&mut self) -> io::Result<()> {
        fs::rename(self.staged(), &self.target)?;
        self.applied = true;
        File::open(self.target.parent().unwrap())?.sync_all()
    }

    fn undo(&self) -> io::Result<()> {
        if self.scratch.0.join("old").try_exists()? {
            fs::rename(self.scratch.0.join("old"), &self.target)
        } else {
            fs::remove_file(&self.target)
        }
    }
}

fn publish(mut changes: Vec<Change>) -> io::Result<()> {
    for change in &mut changes {
        if let Err(error) = change.apply() {
            for saved in changes.into_iter().rev().filter(|c| c.applied) {
                if let Err(e) = saved.undo() {
                    problem!("update: restore {} from {}: {e}", saved.target.display(), saved.scratch.0.display());
                    std::mem::forget(saved.scratch);
                }
            }
            return Err(error);
        }
    }
    Ok(())
}

pub struct Install {
    app: PathBuf,
    _lock: File,
    work: Scratch,
}

impl Install {
    pub fn new(app: PathBuf) -> io::Result<Self> {
        let work = Scratch::new(app.parent().unwrap())?;
        let lock = File::open(app.parent().unwrap())?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(Self { app, work, _lock: lock })
    }

    pub fn download(&self) -> PathBuf {
        self.work.0.join(ASSET)
    }

    pub fn finish(&self, image: Option<PathBuf>, back: bool) -> io::Result<()> {
        let data = launch::data_base();
        let startup = autostart::desktop_config_home().map(|d| d.join("autostart"));
        let source = match image {
            Some(path) => path,
            None => own_exe()?,
        };
        let native = std::env::var_os("APPIMAGE").is_none();
        self.replace(&source, native, back, &data, startup.as_deref())
    }

    fn replace(&self, source: &Path, native: bool, back: bool, data: &Path, startup: Option<&Path>) -> io::Result<()> {
        let app = &self.app;
        let dir = app.parent().unwrap();
        let previous = previous_of(app);
        let mut changes = vec![];
        let new = Change::new(app)?;
        if back {
            fs::hard_link(&previous, new.staged())?;
        } else {
            fs::rename(self.download(), new.staged())?;
        }
        // A native binary locates helpers relative to current_exe(). Retain the matching
        // set even if a later build replaces the original checkout's target directory.
        if native && source != app {
            for name in ["wallora-view", "wallora-wayland", "wallora-snapshot", "wallora-report", "wallora-steam", "wallora-play", "wallora-inspect"] {
                let helper = source.with_file_name(name);
                if helper.try_exists()? {
                    changes.push(Change::executable(&dir.join(name), &helper)?);
                }
            }
        }
        let old = Change::new(&previous)?;
        if source == app {
            fs::hard_link(source, old.staged())?;
            changes.push(old);
        } else {
            changes.push(Change::executable(&previous, source)?);
        }
        let bin = data.join("wallora/bin");
        let mut extracted = None;
        for player in ["wallora-view", "wallora-wayland"] {
            let to = bin.join(player);
            if !to.try_exists()? { continue; }
            let from = if back && !is_image(&new.staged())? {
                dir.join(player)
            } else {
                // AppImage packs both players as links to the same executable.
                if extracted.is_none() {
                    let result = Command::new(new.staged()).current_dir(&self.work.0)
                        .args(["--appimage-extract", "usr/bin/wallora-engine"])
                        .env_remove("APPIMAGE_EXTRACT_AND_RUN").output()?;
                    if !result.status.success() {
                        return Err(io::Error::other("could not unpack the players"));
                    }
                    extracted = Some(self.work.0.join("squashfs-root/usr/bin/wallora-engine"));
                }
                extracted.clone().unwrap()
            };
            changes.push(Change::executable(&to, &from)?);
            changes.push(Change::text(&to.with_extension("stamp"), "")?);
        }
        changes.push(new);
        let desktop = data.join("applications/io.github.wallora.Wallora.desktop");
        let template = include_str!("../../../data/io.github.wallora.Wallora.desktop");
        let text = template.replace("Exec=wallora\n", &format!("Exec={}\n", autostart::exec_quoted(&app.to_string_lossy())));
        changes.push(Change::text(&desktop, &text)?);
        if let Some(startup) = startup {
            for (file, arg) in [(autostart::FILE, "--apply"), (autostart::SHORTCUTS, "--x11-hotkeys")] {
                let path = startup.join(file);
                if path.try_exists()? {
                    let text = autostart::entry(app, &autostart::app_folders()).replace(" --apply\n", &format!(" {arg}\n"));
                    changes.push(Change::text(&path, &text)?);
                }
            }
        }
        publish(changes)
    }
}

/// The program's own file, also when a new build or package took its place while it ran: Linux
/// then names the old one « … (deleted) », which no file has.
pub(crate) fn own_exe() -> io::Result<PathBuf> {
    std::env::current_exe().map(in_place)
}

fn in_place(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map(PathBuf::from) {
        Some(new) if !exe.exists() && new.is_file() => new,
        _ => exe,
    }
}

fn is_image(path: &Path) -> io::Result<bool> {
    use std::io::Read;
    let mut header = [0; 11];
    File::open(path)?.read_exact(&mut header)?;
    Ok(&header[8..10] == b"AI")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_install_and_two_rollbacks_keep_the_launchers_and_helpers() {
        let temp = Scratch::new(&std::env::temp_dir()).unwrap();
        let data = temp.0.join("data 100%");
        let startup = temp.0.join("autostart");
        fs::create_dir(&startup).unwrap();
        fs::write(startup.join(autostart::FILE), "old").unwrap();
        let app = data.join("wallora/app").join(ASSET);
        let source = temp.0.join("native");
        fs::write(&source, "old").unwrap();
        fs::write(temp.0.join("wallora-view"), "old player").unwrap();
        let tx = Install::new(app.clone()).unwrap();
        assert!(Install::new(app.clone()).is_err());
        fs::write(tx.download(), "new").unwrap();
        tx.replace(&source, true, false, &data, Some(&startup)).unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"old");
        assert_eq!(fs::read(app.with_file_name("wallora-view")).unwrap(), b"old player");
        assert_eq!(fs::read(&app).unwrap(), b"new");
        assert_eq!(fs::read(previous_of(&app)).unwrap(), b"old");
        let exec = autostart::exec_quoted(&app.to_string_lossy());
        assert!(fs::read_to_string(data.join("applications/io.github.wallora.Wallora.desktop")).unwrap().contains(&format!("Exec={exec}\n")));
        assert!(fs::read_to_string(startup.join(autostart::FILE)).unwrap().contains(&format!("{exec} --apply")));
        assert!(!startup.join(autostart::SHORTCUTS).exists());
        for expected in [b"old", b"new"] {
            tx.replace(&app, false, true, &data, Some(&startup)).unwrap();
            assert_eq!(fs::read(&app).unwrap(), expected);
        }
        fs::write(tx.download(), "next").unwrap();
        tx.replace(&app, false, false, &data, None).unwrap();
        assert_eq!(fs::read(&app).unwrap(), b"next");
        assert_eq!(fs::read(previous_of(&app)).unwrap(), b"new");
    }

    #[test]
    fn the_menu_entry_gets_its_icon_once_and_only_when_it_is_missing() {
        let data = Scratch::new(&std::env::temp_dir()).unwrap();
        let icon = data.0.join("icons/hicolor/256x256/apps/io.github.wallora.Wallora.png");
        ensure_icon_in(&data.0).unwrap();
        assert!(!icon.exists(), "no menu entry of the user's: nothing is added");
        fs::create_dir(data.0.join("applications")).unwrap();
        fs::write(data.0.join("applications/io.github.wallora.Wallora.desktop"), "").unwrap();
        ensure_icon_in(&data.0).unwrap();
        assert!(fs::read(&icon).unwrap().starts_with(b"\x89PNG"));
        fs::write(&icon, "the user's own").unwrap();
        ensure_icon_in(&data.0).unwrap();
        assert_eq!(fs::read(&icon).unwrap(), b"the user's own");
    }

    #[test]
    fn a_program_replaced_while_it_runs_is_found_again() {
        let temp = Scratch::new(&std::env::temp_dir()).unwrap();
        let exe = temp.0.join("wallora-app");
        let gone = temp.0.join("wallora-app (deleted)");
        assert_eq!(in_place(gone.clone()), gone, "nothing took its place");
        fs::write(&exe, "new").unwrap();
        assert_eq!(in_place(gone), exe);
        assert_eq!(in_place(exe.clone()), exe);
    }

    #[test]
    fn a_late_failure_restores_every_published_file() {
        let temp = Scratch::new(&std::env::temp_dir()).unwrap();
        let app = temp.0.join(ASSET);
        let launcher = temp.0.join("desktop");
        fs::write(&app, "old").unwrap();
        let files = vec![Change::text(&app, "new").unwrap(), Change::text(&launcher, "new").unwrap(), Change::new(&previous_of(&app)).unwrap()];
        assert!(publish(files).is_err());
        assert_eq!(fs::read(&app).unwrap(), b"old");
        assert!(!launcher.exists());
    }
}
