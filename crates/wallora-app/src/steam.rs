//! Running Wallora's two links to Steam: `wallora-steam` (asks the Steam client: subscriptions,
//! collections) and steamcmd (downloads Workshop items into Wallora's own folder).
//!
//! Both are separate programs: a missing or failing one leaves the application standing, with a
//! sentence saying what to do.

use crate::i18n::{tr, trf};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use wallora_library::steam::{SteamcmdEvent, SteamcmdReader};

// ---------- wallora-steam ----------

/// Why `wallora-steam` could not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The program is not installed.
    NoHelper,
    /// Valve's `libsteam_api.so` is in none of the places looked at (see `api_dirs`).
    NoLibrary,
    /// Steam is not running, not logged in, or the account does not own Wallpaper Engine.
    NoSteam,
    /// Steam did not answer in time.
    NoAnswer,
    /// Some items failed; the program's output says which.
    Partial(String),
    Other(String),
}

impl Failure {
    /// A sentence for the interface.
    pub fn message(&self) -> String {
        match self {
            Failure::NoHelper => tr("Le lien avec Steam (wallora-steam) n'est pas installé à côté de Wallora."),
            Failure::NoLibrary => trf("La bibliothèque Steam de Valve (libsteam_api.so) n'est pas installée : sa licence ne permet pas de la livrer avec Wallora. Le bouton « Télécharger » en haut de la page Workshop la récupère (elle va dans {0}). Les téléchargements du Workshop marchent sans elle.", &[&user_api_dir().display().to_string()]),
            Failure::NoSteam => tr("Steam ne répond pas : lance Steam, connecte-toi avec le compte qui possède Wallpaper Engine, puis réessaie."),
            Failure::NoAnswer => tr("Steam n'a pas répondu à temps. Réessaie dans un instant."),
            Failure::Partial(_) => tr("Steam a refusé une partie de la demande."),
            Failure::Other(why) => trf("Le lien avec Steam a échoué : {0}", &[why]),
        }
    }

    /// From the program's exit status (see `wallora-steam`'s own documentation).
    fn of(status: Option<i32>, stdout: String, stderr: &str) -> Result<String, Failure> {
        match status {
            Some(0) => Ok(stdout),
            Some(1) => Err(Failure::NoSteam),
            Some(3) => Err(Failure::Partial(stdout)),
            Some(4) => Err(Failure::NoAnswer),
            // The loader's status when libsteam_api.so is missing.
            Some(127) => Err(Failure::NoLibrary),
            _ => Err(Failure::Other(match stderr.lines().rfind(|l| !l.trim().is_empty()) {
                Some(line) => line.trim().to_owned(),
                None => tr("arrêt inattendu"),
            })),
        }
    }
}

/// `wallora-steam`, installed next to this program, else on `PATH` (a package that puts the
/// two programs in different folders).
fn helper_path() -> PathBuf {
    let next = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("wallora-steam")));
    next.clone()
        .filter(|p| p.is_file())
        .or_else(|| std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|dir| dir.join("wallora-steam")).find(|p| p.is_file())))
        .or(next)
        .unwrap_or_else(|| PathBuf::from("wallora-steam"))
}

/// Where the user puts Valve's `libsteam_api.so`: its licence keeps it out of Wallora's own
/// packages (the AppImage), so it is not next to the program there.
pub fn user_api_dir() -> PathBuf {
    wallora_library::data_dir().join("steam-api")
}

/// The folders `wallora-steam` finds Valve's library in: next to it (a build from source), then
/// the user's own folder.
fn api_dirs() -> Vec<PathBuf> {
    helper_path().parent().map(PathBuf::from).into_iter().chain([user_api_dir()]).collect()
}

/// Whether Valve's library is in one of the folders `wallora-steam` finds it in.
pub fn api_library_present() -> bool {
    api_dirs().iter().any(|d| d.join("libsteam_api.so").is_file())
}

/// Whether `path` is a 64-bit x86-64 ELF file (the build `wallora-steam` can load).
fn is_x86_64_elf(path: &std::path::Path) -> bool {
    let mut head = [0u8; 20];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok()
        && head[..4] == *b"\x7fELF"
        && head[4] == 2
        && u16::from_le_bytes([head[18], head[19]]) == 62
}

/// A 64-bit `libsteam_api.so` shipped by one of the Steam games of this machine (many Linux
/// games carry one), looked for a few folders deep in every Steam library.
pub fn find_api_library() -> Option<PathBuf> {
    find_api_library_in(&wallora_library::steam_libraries())
}

fn find_api_library_in(libraries: &[PathBuf]) -> Option<PathBuf> {
    fn walk(dir: &std::path::Path, depth: u32) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut dirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_file() && entry.file_name() == "libsteam_api.so" && is_x86_64_elf(&path) {
                return Some(path);
            }
            if kind.is_dir() && depth > 0 {
                dirs.push(path);
            }
        }
        dirs.into_iter().find_map(|d| walk(&d, depth - 1))
    }
    libraries.iter().find_map(|l| walk(&l.join("steamapps/common"), 5))
}

/// Copies `from` into the user's own folder (`user_api_dir`). Err: what went wrong, for the user.
pub fn install_api_library(from: &std::path::Path) -> Result<(), String> {
    if !is_x86_64_elf(from) {
        return Err(tr("ce fichier n'est pas la version 64 bits de libsteam_api.so."));
    }
    let dir = user_api_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::copy(from, dir.join("libsteam_api.so")).map(|_| ()).map_err(|e| e.to_string())
}

/// `wallora-steam` is built with the steamworks-sys crate, which carries Valve's library. The
/// same archive on crates.io, pinned by its checksum (the one in Cargo.lock), gives exactly the
/// library `wallora-steam` expects; only that one file is taken out of it.
const SDK_CRATE_URL: &str = "https://static.crates.io/crates/steamworks-sys/steamworks-sys-0.11.0.crate";
const SDK_CRATE_SHA256: &str = "7ef6b00f8fe8eaaaff22cb9b70822a48c1a5d772bc682c202a57c0b438175845";
const SDK_MEMBER: &str = "steamworks-sys-0.11.0/lib/steam/redistributable_bin/linux64/libsteam_api.so";
const LIBRARY_SHA256: &str = "b50b9d313eb554792216762f5cc0b972cfae14149f720440e0f0d6c4563c951f";
/// The archive is 4.4 MB; anything much bigger is not it.
const SDK_CRATE_MAX: u64 = 16 << 20;

/// Downloads Valve's library, only when it is missing. Ok also when it was already there.
pub fn download_api_library() -> Result<(), String> {
    if api_library_present() {
        return Ok(());
    }
    let dir = user_api_dir();
    let result = download_api_library_into(&dir);
    match &result {
        Ok(()) => crate::journal::info(format!("Steam files: libsteam_api.so downloaded from crates.io (steamworks-sys 0.11.0), checksums good, into {}", dir.display())),
        Err(e) => crate::journal::error(format!("Steam files: download failed: {e}")),
    }
    result
}

fn download_api_library_into(dir: &std::path::Path) -> Result<(), String> {
    let work = dir.with_file_name("steam-api.download");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut answer = crate::update::agent().get(SDK_CRATE_URL).call().map_err(|e| trf("crates.io ne répond pas : {0}", &[&e.to_string()]))?;
        if !answer.status().is_success() {
            return Err(trf("crates.io a répondu {0}", &[&answer.status().to_string()]));
        }
        let bytes = answer.body_mut().with_config().limit(SDK_CRATE_MAX).read_to_vec().map_err(|e| e.to_string())?;
        let archive = work.join("steamworks-sys.crate");
        std::fs::write(&archive, bytes).map_err(|e| e.to_string())?;
        install_from_crate(&archive, dir, &work)
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Checks the archive, takes the one library out of it (to memory: no path of the archive is
/// ever written), checks it, then puts it in `dir`. `work`: a scratch folder next to `dir`.
fn install_from_crate(archive: &std::path::Path, dir: &std::path::Path, work: &std::path::Path) -> Result<(), String> {
    if crate::update::sha256_of(archive)? != SDK_CRATE_SHA256 {
        return Err(tr("le fichier téléchargé n'est pas celui attendu (empreinte différente) : rien n'a été installé."));
    }
    let out = std::process::Command::new("tar")
        .arg("-xzOf").arg(archive).arg("--").arg(SDK_MEMBER)
        .output().map_err(|e| format!("tar: {e}"))?;
    if !out.status.success() {
        return Err(format!("tar: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let library = work.join("libsteam_api.so");
    std::fs::write(&library, &out.stdout).map_err(|e| e.to_string())?;
    if crate::update::sha256_of(&library)? != LIBRARY_SHA256 || !is_x86_64_elf(&library) {
        return Err(tr("la bibliothèque extraite n'est pas celle attendue : rien n'a été installé."));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Same file system: the library appears whole or not at all.
    std::fs::rename(&library, dir.join("libsteam_api.so")).map_err(|e| e.to_string())
}

/// Finds Valve's library in one of this machine's Steam games and copies it into the user's
/// own folder. Ok: where it was taken from. Err: what went wrong, for the user.
pub fn fetch_api_library() -> Result<PathBuf, String> {
    let result = match find_api_library() {
        Some(from) => install_api_library(&from).map(|()| from),
        None => Err(tr("aucun jeu Steam de ce PC n'en a une version 64 bits : prends-la dans le SDK Steamworks.")),
    };
    match &result {
        Ok(from) => crate::journal::info(format!("Steam files: libsteam_api.so copied from {}", from.display())),
        Err(e) => crate::journal::warn(format!("Steam files: libsteam_api.so not fetched: {e}")),
    }
    result
}

/// Runs `wallora-steam ARGS…` and returns what it printed. Blocking: call it off the main thread.
pub fn helper(args: &[String]) -> Result<String, Failure> {
    let dirs = api_dirs();
    if !dirs.iter().any(|d| d.join("libsteam_api.so").is_file()) {
        return Err(Failure::NoLibrary);
    }
    // The loader looks next to the program first (its run path), then in these folders.
    let mut path = std::env::join_paths(&dirs).unwrap_or_default();
    if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|p| !p.is_empty()) {
        path.push(":");
        path.push(old);
    }
    let output = match Command::new(helper_path()).args(args).env("LD_LIBRARY_PATH", path).stdin(Stdio::null()).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Failure::NoHelper),
        Err(e) => return Err(Failure::Other(e.to_string())),
    };
    Failure::of(output.status.code(), String::from_utf8_lossy(&output.stdout).into_owned(), &String::from_utf8_lossy(&output.stderr))
}

/// What a line of `wallora-steam download` means. An installed wallpaper not subscribed to is
/// copied into Wallora's own folder first (blocking: called from the reading thread).
fn client_step(line: &str) -> Option<Step> {
    let mut words = line.splitn(3, ' ');
    match (words.next()?, words.next(), words.next()) {
        ("offline", None, None) => Some(Step::Offline),
        ("progress", Some(id), Some(rest)) => {
            let (done, total) = rest.split_once(' ')?;
            Some(Step::Progress(id.to_owned(), done.parse().ok()?, total.trim().parse().ok()?))
        }
        ("installed", Some(id), Some(folder)) => Some(match keep(id, std::path::Path::new(folder.trim())) {
            Ok(()) => Step::Event(SteamcmdEvent::Downloaded(id.to_owned())),
            Err(e) => Step::Event(SteamcmdEvent::DownloadFailed(id.to_owned(), e)),
        }),
        ("fail", Some(id), why) => Some(Step::Event(SteamcmdEvent::DownloadFailed(id.to_owned(), why.unwrap_or("").to_owned()))),
        _ => None,
    }
}

/// Makes sure the wallpaper Steam installed in `folder` stays: subscribed, Steam keeps it (and
/// the library reads Steam's folders); otherwise it is moved into Wallora's own folder, and Steam
/// keeps no copy of it (a second copy took the disk twice, and « Non » to a trial deleted only
/// one of them).
fn keep(id: &str, folder: &std::path::Path) -> Result<(), String> {
    keep_in(id, folder, &wallora_library::wallora_workshop_dir(), &steam_workshop_dirs(), &wallora_library::steam::subscriptions())
}

/// `keep`, with Wallora's folder, Steam's workshop folders and the subscriptions given.
fn keep_in(id: &str, folder: &std::path::Path, wallora_dir: &std::path::Path, steam_dirs: &[std::path::PathBuf], subscribed: &std::collections::HashSet<String>) -> Result<(), String> {
    if !id.bytes().all(|b| b.is_ascii_digit()) || id.is_empty() {
        return Err(tr("identifiant invalide"));
    }
    if subscribed.contains(id) {
        return Ok(());
    }
    let to = wallora_dir.join(id);
    let at_steam = steam_copy(id, folder, steam_dirs);
    if !to.is_dir() {
        let part = to.with_extension("part");
        let _ = std::fs::remove_dir_all(&part);
        let _ = std::fs::create_dir_all(wallora_dir);
        // Moved out of Steam's folder when it is on the same disk, else copied.
        let moved = at_steam.is_some() && std::fs::rename(folder, &part).is_ok();
        let made = if moved { Ok(()) } else { copy_tree(folder, &part) };
        if let Err(e) = made.and_then(|_| std::fs::rename(&part, &to)) {
            if moved {
                let _ = std::fs::rename(&part, folder);
            } else {
                let _ = std::fs::remove_dir_all(&part);
            }
            return Err(e.to_string());
        }
    }
    if let Some(copy) = at_steam.filter(|c| c.exists()) {
        match std::fs::remove_dir_all(&copy) {
            Ok(()) => crate::journal::info(format!("{id}: Steam's copy deleted, Wallora keeps its own")),
            Err(e) => crate::journal::warn(format!("{id}: Steam's copy {} not deleted: {e}", copy.display())),
        }
    }
    Ok(())
}

/// Steam's workshop folders of Wallpaper Engine, one per Steam library.
fn steam_workshop_dirs() -> Vec<std::path::PathBuf> {
    wallora_library::folders().into_iter().filter(|(_, s)| *s == wallora_library::Source::Steam).map(|(d, _)| d).collect()
}

/// `folder`, when it is a copy Steam keeps of the wallpaper `id`: a real folder (not a link)
/// named by the number, directly in one of Steam's workshop folders.
fn steam_copy(id: &str, folder: &std::path::Path, steam_dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    let real = folder.symlink_metadata().is_ok_and(|m| m.is_dir());
    let named = folder.file_name().is_some_and(|n| n == id);
    let parent = folder.parent()?.canonicalize().ok()?;
    let in_steam = steam_dirs.iter().any(|d| d.canonicalize().is_ok_and(|d| d == parent));
    (real && named && in_steam).then(|| folder.to_path_buf())
}

/// Copies a folder and everything in it; links are left out.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Steam's reason for refusing a change, said so the user can act on it.
pub fn reason(why: &str) -> String {
    if why.contains("network connection to steam") {
        // Seen on 2026-12-13: steamcmd logged in with the same account, Steam answered
        // « Session Replaced » to the client, which does not reconnect by itself.
        return tr("Steam est hors ligne. Après un téléchargement, c'est normal : steamcmd utilise ton compte et Steam se déconnecte. Dans Steam : menu Steam → Passer en ligne (ou relance Steam).");
    }
    why.to_owned()
}

/// Whether the Steam client runs (`~/.steam/steam.pid` names a live process).
pub fn client_running() -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    std::fs::read_to_string(home.join(".steam/steam.pid")).ok().and_then(|t| t.trim().parse::<u32>().ok()).is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
}

// ---------- steamcmd ----------

/// What a running download reports, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Event(SteamcmdEvent),
    /// steamcmd ended, with its exit status when it has one.
    Finished(Option<i32>),
    /// The Steam client is downloading `id`: bytes done and in all.
    Progress(String, u64, u64),
    /// The Steam client is not logged on: it downloaded nothing.
    Offline,
}

/// A steamcmd download in progress. Dropping it stops steamcmd.
pub struct Download {
    child: Arc<Mutex<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    steps: Arc<Mutex<VecDeque<Step>>>,
}

impl Download {
    /// Starts steamcmd for `ids` as `account`, `throttle` in kilobits per second (0: no limit).
    /// Its input stays open: with no saved login it then waits for the password (see `answer`)
    /// instead of trying an empty one, which Steam counts as a failed login.
    pub fn start(account: &str, ids: &[String], throttle: u32) -> Result<Self, String> {
        let program = wallora_library::steam::steamcmd().ok_or_else(|| tr("steamcmd n'est pas installé"))?;
        std::fs::create_dir_all(wallora_library::steam::steamcmd_install_dir()).map_err(|e| e.to_string())?;
        Self::start_with(Command::new(program), &wallora_library::steam::steamcmd_home(), account, ids, throttle)
    }

    /// `home`: the home folder steamcmd runs with (see `wallora_library::steam::steamcmd_home`).
    fn start_with(mut command: Command, home: &std::path::Path, account: &str, ids: &[String], throttle: u32) -> Result<Self, String> {
        // The account goes on steamcmd's command line: a name that is not one could be read
        // as a command, so it is refused before anything starts.
        if !wallora_library::steam::plausible_account(account) {
            return Err(tr("le nom de compte n'est pas un nom de compte Steam : ni espace, ni signe +, et il ne commence ni par +, ni par -, ni par @."));
        }
        // The session steamcmd keeps there must not be readable by the machine's other accounts.
        wallora_library::steam::secure_home(home).map_err(|e| e.to_string())?;
        let mut child = command
            .args(wallora_library::steam::steamcmd_download_args(account, ids, throttle)?)
            .env("HOME", home)
            // Its own process group: steamcmd is a script that starts the real program, and
            // stopping it must stop both (see `cancel`).
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().ok_or_else(|| tr("steamcmd sans sortie"))?;
        let child = Arc::new(Mutex::new(child));
        let steps = Arc::new(Mutex::new(VecDeque::new()));
        let (child_for_thread, steps_for_thread) = (child.clone(), steps.clone());
        std::thread::spawn(move || {
            let mut reader = SteamcmdReader::new();
            let mut buffer = [0u8; 4096];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let events = reader.feed(&buffer[..n]);
                        if !events.is_empty() {
                            steps_for_thread.lock().unwrap_or_else(|p| p.into_inner()).extend(events.into_iter().map(Step::Event));
                        }
                    }
                }
            }
            let status = child_for_thread.lock().unwrap_or_else(|p| p.into_inner()).wait().ok().and_then(|s| s.code());
            steps_for_thread.lock().unwrap_or_else(|p| p.into_inner()).push_back(Step::Finished(status));
        });
        Ok(Download { child, stdin: Mutex::new(stdin), steps })
    }

    /// Has the running Steam client download `ids` (`wallora-steam download`), as Wallpaper Engine
    /// does: unlike steamcmd, which logs in with the same account and so logs the client out,
    /// nothing else is touched. A wallpaper not subscribed to is copied into Wallora's own folder:
    /// Steam may clear it from its cache later.
    pub fn start_client(ids: &[String]) -> Result<Self, String> {
        let dirs = api_dirs();
        let mut path = std::env::join_paths(&dirs).unwrap_or_default();
        if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|p| !p.is_empty()) {
            path.push(":");
            path.push(old);
        }
        let mut child = Command::new(helper_path())
            .arg("download")
            .args(ids)
            .env("LD_LIBRARY_PATH", path)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| tr("wallora-steam sans sortie"))?;
        let child = Arc::new(Mutex::new(child));
        let steps = Arc::new(Mutex::new(VecDeque::new()));
        let (child_for_thread, steps_for_thread) = (child.clone(), steps.clone());
        std::thread::spawn(move || {
            use std::io::BufRead;
            let push = |step| steps_for_thread.lock().unwrap_or_else(|p| p.into_inner()).push_back(step);
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(step) = client_step(&line) {
                    push(step);
                }
            }
            let status = child_for_thread.lock().unwrap_or_else(|p| p.into_inner()).wait().ok().and_then(|s| s.code());
            push(Step::Finished(status));
        });
        Ok(Download { child, stdin: Mutex::new(None), steps })
    }

    /// What happened since the last call.
    pub fn take(&self) -> Vec<Step> {
        self.steps.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect()
    }

    /// Gives steamcmd the line it is waiting for (the password, a Steam Guard code). The text goes
    /// to steamcmd's input only: never on a command line, never in a file or a log.
    pub fn answer(&self, text: &str) {
        if let Some(stdin) = self.stdin.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            let _ = stdin.write_all(text.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush());
        }
    }

    /// Stops steamcmd now.
    pub fn cancel(&self) {
        // The whole group is killed (the script and the program it started), and before the input
        // is closed: a steamcmd that waits for the password and sees its input close tries an
        // empty password, which Steam counts as a failed login.
        // (The reading thread holds the child only while it waits for its end: nothing to kill then.)
        if let Ok(mut child) = self.child.try_lock() {
            if let Ok(group) = i32::try_from(child.id()) {
                // SAFETY: plain system call; the group is the one created for this child at spawn.
                unsafe { libc::kill(-group, libc::SIGKILL) };
            }
            let _ = child.kill();
        }
        self.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_wallpaper_kept_leaves_no_copy_at_steam() {
        let root = std::env::temp_dir().join(format!("wallora-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (steam, wallora) = (root.join("steam/431960"), root.join("wallora/431960"));
        let folder = steam.join("42");
        std::fs::create_dir_all(folder.join("materials")).unwrap();
        std::fs::write(folder.join("project.json"), "{}").unwrap();
        std::fs::write(folder.join("materials/a.tex"), "x").unwrap();
        let none = std::collections::HashSet::new();
        keep_in("42", &folder, &wallora, std::slice::from_ref(&steam), &none).unwrap();
        assert!(wallora.join("42/materials/a.tex").is_file());
        assert!(!folder.exists(), "Steam keeps no copy");

        // Already in Wallora's folder: Steam's new copy is deleted, Wallora's left as it is.
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.json"), "{}").unwrap();
        keep_in("42", &folder, &wallora, std::slice::from_ref(&steam), &none).unwrap();
        assert!(!folder.exists());
        assert!(wallora.join("42/materials/a.tex").is_file());

        // Subscribed: Steam's copy is the only one, it stays.
        let other = steam.join("7");
        std::fs::create_dir_all(&other).unwrap();
        let subscribed = std::collections::HashSet::from(["7".to_owned()]);
        keep_in("7", &other, &wallora, std::slice::from_ref(&steam), &subscribed).unwrap();
        assert!(other.is_dir());
        assert!(!wallora.join("7").exists());

        // A folder outside Steam's workshop folders is never deleted.
        let elsewhere = root.join("elsewhere/9");
        std::fs::create_dir_all(&elsewhere).unwrap();
        keep_in("9", &elsewhere, &wallora, std::slice::from_ref(&steam), &none).unwrap();
        assert!(wallora.join("9").is_dir());
        assert!(elsewhere.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn lines_of_the_steam_client_download() {
        assert_eq!(client_step("offline"), Some(Step::Offline));
        assert_eq!(client_step("progress 12 300 900"), Some(Step::Progress("12".into(), 300, 900)));
        assert_eq!(client_step("fail 12 Steam did not download it"), Some(Step::Event(SteamcmdEvent::DownloadFailed("12".into(), "Steam did not download it".into()))));
        assert_eq!(client_step("progress 12 x 900"), None);
        assert_eq!(client_step("something else"), None);
    }

    #[test]
    fn only_a_64_bit_x86_library_is_taken() {
        let dir = std::env::temp_dir().join(format!("wallora-elf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let head = |class: u8, machine: u16| {
            let mut h = vec![0x7f, b'E', b'L', b'F', class];
            h.resize(18, 0);
            h.extend(machine.to_le_bytes());
            h.resize(64, 0);
            h
        };
        let (x64, x86, arm) = (dir.join("a.so"), dir.join("b.so"), dir.join("c.so"));
        std::fs::write(&x64, head(2, 62)).unwrap();
        std::fs::write(&x86, head(1, 3)).unwrap();
        std::fs::write(&arm, head(2, 183)).unwrap();
        assert!(is_x86_64_elf(&x64));
        assert!(!is_x86_64_elf(&x86), "the 32-bit one games like Borderlands 2 carry");
        assert!(!is_x86_64_elf(&arm));
        assert!(install_api_library(&x86).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
    use std::time::{Duration, Instant};

    #[test]
    fn exit_statuses() {
        assert_eq!(Failure::of(Some(0), "ok 1\n".into(), ""), Ok("ok 1\n".into()));
        assert_eq!(Failure::of(Some(1), String::new(), "steam unavailable"), Err(Failure::NoSteam));
        assert_eq!(Failure::of(Some(3), "fail 2 denied\n".into(), ""), Err(Failure::Partial("fail 2 denied\n".into())));
        assert_eq!(Failure::of(Some(4), String::new(), ""), Err(Failure::NoAnswer));
        assert_eq!(Failure::of(Some(127), String::new(), "error while loading shared libraries"), Err(Failure::NoLibrary));
        assert_eq!(Failure::of(Some(2), String::new(), "usage: wallora-steam …\n\n"), Err(Failure::Other("usage: wallora-steam …".into())));
        assert_eq!(Failure::of(None, String::new(), ""), Err(Failure::Other("arrêt inattendu".into())));
        assert!(Failure::NoSteam.message().contains("lance Steam"));
    }

    /// All the steps of a download, until steamcmd ends (10 s at most).
    fn run(download: &Download, mut on_step: impl FnMut(&Step)) -> Vec<Step> {
        let mut all = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            for step in download.take() {
                on_step(&step);
                let done = matches!(step, Step::Finished(_));
                all.push(step);
                if done {
                    return all;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("steamcmd stand-in did not end: {all:?}");
    }

    /// A stand-in for steamcmd, built like the real one: a script that starts the program proper
    /// as a child. The program asks for the password and a code (no line break after its
    /// questions), notes that it got an answer (`attempt-seen`: the real one would log in then),
    /// checks what it is given, then "downloads".
    fn stand_in(dir: &std::path::Path) -> Command {
        std::fs::write(
            dir.join("program.sh"),
            "#!/bin/sh\nprintf 'Loading Steam API...OK\\nCached credentials not found.\\n\\npassword: '\nread -r password\n: > \"$(dirname \"$0\")/attempt-seen\"\n\
             if [ \"$password\" != 'right one' ]; then printf \"\\nLogging in user 'x' [U:1:0] to Steam Public...ERROR (Invalid Password)\\n\"; exit 5; fi\n\
             printf '\\nSteam Guard code:'\nread -r code\n[ \"$code\" = 'ABCDE' ] || exit 6\n\
             printf '\\nOK\\nWaiting for user info...OK\\n'\n\
             printf 'Success. Downloaded item 12 to \"/x/12\" (10 bytes) \\nERROR! Download item 34 failed (Failure).\\n'\n\
             printf '%s\\n' \"$HOME\" > \"$(dirname \"$0\")/home-seen\"\nprintf '%s ' \"$@\" > \"$(dirname \"$0\")/args-seen\"\n",
        )
        .unwrap();
        let script = dir.join("steamcmd-stand-in.sh");
        std::fs::write(&script, "#!/bin/sh\nsh \"$(dirname \"$0\")/program.sh\" \"$@\"\n").unwrap();
        let mut command = Command::new("sh");
        command.arg(&script);
        command
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wallora-steam-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_download_asks_for_the_password_then_the_code() {
        use SteamcmdEvent::*;
        let dir = temp("login");
        let download = Download::start_with(stand_in(&dir), &dir.join("home"), "someone", &["12".into(), "34".into()], 0).unwrap();
        let steps = run(&download, |step| match step {
            Step::Event(WantsPassword) => download.answer("right one"),
            Step::Event(WantsGuardCode) => download.answer("ABCDE"),
            _ => {}
        });
        assert_eq!(
            steps,
            [
                Step::Event(NoSavedLogin),
                Step::Event(WantsPassword),
                Step::Event(WantsGuardCode),
                Step::Event(LoggedIn),
                Step::Event(Downloaded("12".into())),
                Step::Event(DownloadFailed("34".into(), "Failure".into())),
                Step::Finished(Some(0)),
            ]
        );
        // steamcmd ran with the home folder it was given, and the password was never an argument.
        assert_eq!(std::fs::read_to_string(dir.join("home-seen")).unwrap().trim(), dir.join("home").display().to_string());
        let args = std::fs::read_to_string(dir.join("args-seen")).unwrap();
        assert!(args.contains("+login someone ") && args.contains("+workshop_download_item 431960 34") && !args.contains("right one"), "{args}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The account goes on steamcmd's command line: a name that could be read as a
    /// command is refused, and steamcmd does not start.
    #[test]
    fn an_account_that_is_not_a_name_is_refused() {
        let dir = temp("account");
        let why = match Download::start_with(stand_in(&dir), &dir.join("home"), "+quit", &["12".into()], 0) {
            Ok(_) => panic!("the account was accepted"),
            Err(why) => why,
        };
        assert!(why.contains("nom de compte Steam"), "{why}");
        assert!(!dir.join("args-seen").exists(), "steamcmd was started anyway");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wrong_password_is_reported() {
        let dir = temp("wrong");
        let download = Download::start_with(stand_in(&dir), &dir.join("home"), "someone", &["12".into()], 0).unwrap();
        let steps = run(&download, |step| {
            if *step == Step::Event(SteamcmdEvent::WantsPassword) {
                download.answer("wrong one");
            }
        });
        assert!(steps.contains(&Step::Event(SteamcmdEvent::LoginRefused("Invalid Password".into()))), "{steps:?}");
        assert_eq!(steps.last(), Some(&Step::Finished(Some(5))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_stops_a_download_that_waits_for_the_password() {
        let dir = temp("cancel");
        let download = Download::start_with(stand_in(&dir), &dir.join("home"), "someone", &["12".into()], 0).unwrap();
        let steps = run(&download, |step| {
            if *step == Step::Event(SteamcmdEvent::WantsPassword) {
                download.cancel();
            }
        });
        // It ended without trying to log in: neither accepted nor refused.
        assert!(!steps.iter().any(|s| matches!(s, Step::Event(SteamcmdEvent::LoggedIn | SteamcmdEvent::LoginRefused(_)))), "{steps:?}");
        assert!(matches!(steps.last(), Some(Step::Finished(_))));
        // The program started by the script died with it: left alive, it would have seen its input
        // close and taken that for an (empty) password.
        std::thread::sleep(Duration::from_millis(300));
        assert!(!dir.join("attempt-seen").exists(), "the program behind the script outlived the cancel");
        assert!(!dir.join("args-seen").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn valve_library_is_found_in_a_game_and_a_32_bit_copy_is_skipped() {
        let root = std::env::temp_dir().join(format!("wallora-steamlib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let elf = |class: u8| {
            let mut head = vec![0u8; 64];
            head[..4].copy_from_slice(b"\x7fELF");
            head[4] = class;
            head[18..20].copy_from_slice(&62u16.to_le_bytes());
            head
        };
        let old = root.join("steamapps/common/Old Game/bin");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("libsteam_api.so"), elf(1)).unwrap();
        assert_eq!(find_api_library_in(std::slice::from_ref(&root)), None, "a 32-bit copy cannot be loaded");
        let good = root.join("steamapps/common/Game/linux64");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(good.join("libsteam_api.so"), elf(2)).unwrap();
        assert_eq!(find_api_library_in(std::slice::from_ref(&root)), Some(good.join("libsteam_api.so")));
        assert_eq!(find_api_library_in(&[]), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pinned archive is the one Cargo builds `wallora-steam` with: a version bump in
    /// Cargo.lock must come with new pins here.
    #[test]
    fn the_pinned_archive_is_the_one_in_cargo_lock() {
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap();
        let block = lock.split("[[package]]").find(|b| b.contains("name = \"steamworks-sys\"")).expect("steamworks-sys in Cargo.lock");
        assert!(block.contains("version = \"0.11.0\""), "{block}");
        assert!(block.contains(&format!("checksum = \"{SDK_CRATE_SHA256}\"")), "{block}");
        assert!(SDK_CRATE_URL.ends_with("/steamworks-sys-0.11.0.crate") && SDK_MEMBER.starts_with("steamworks-sys-0.11.0/"));
    }

    /// With the archive Cargo already downloaded (no network): the real one installs the
    /// library, a changed one installs nothing.
    #[test]
    fn only_the_pinned_archive_installs_the_library() {
        let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".cargo")));
        let found = home.and_then(|h| std::fs::read_dir(h.join("registry/cache")).ok()).into_iter().flatten().flatten()
            .map(|d| d.path().join("steamworks-sys-0.11.0.crate")).find(|p| p.is_file());
        let Some(archive) = found else {
            eprintln!("steamworks-sys-0.11.0.crate not in Cargo's cache: skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("wallora-sdk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, work) = (root.join("steam-api"), root.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let changed = work.join("changed.crate");
        let mut bytes = std::fs::read(&archive).unwrap();
        bytes.push(0);
        std::fs::write(&changed, bytes).unwrap();
        assert!(install_from_crate(&changed, &dir, &work).is_err());
        assert!(!dir.join("libsteam_api.so").exists(), "nothing installed from a changed archive");
        install_from_crate(&archive, &dir, &work).unwrap();
        assert_eq!(crate::update::sha256_of(&dir.join("libsteam_api.so")).unwrap(), LIBRARY_SHA256);
        let _ = std::fs::remove_dir_all(&root);
    }
}
