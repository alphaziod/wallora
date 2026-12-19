//! Starting and stopping the wallpaper. The player is chosen for the desktop running:
//!
//! - GNOME with the Wallora extension: `wallora-view --gnome` on GNOME's Wayland socket;
//! - GNOME without it: `wallora-view --desktop`, an X11 desktop window on GNOME's Xwayland;
//! - another Wayland compositor (niri, Sway, Hyprland, KDE): `wallora-wayland` (layer-shell);
//! - X11: `wallora-view --desktop`.
//!
//! A user service or detached player outlives the app. Two slots take turns
//! (`wallora`, `wallora-b`): the new wallpaper starts while the old one still shows, and the old
//! one stops once the new one's first frame is on screen (GNOME extension with relay, and X11,
//! where the new windows are mapped above the old ones only once they have an image).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use crate::i18n::{tr, trf};
use wallora_desktop::gnome;
use wallora_desktop::marker::Marker;

pub(crate) mod detached;

const UNITS: [&str; 2] = ["wallora", "wallora-b"];

/// The extension owns its bus name a few seconds after GNOME Shell starts: wait for it at most
/// this long (checked every poll), and only while the shell itself is still starting. A shell
/// that has been up for a while without the extension simply does not have it.
const EXTENSION_GRACE_POLL: Duration = Duration::from_millis(500);
const EXTENSION_GRACE_LIMIT: Duration = Duration::from_secs(12);
const SHELL_START_GRACE: f64 = 30.0;

/// Whether to keep waiting for the extension: only while the shell is young, and no longer
/// than the grace limit. With an unknown shell age nothing waits (the previous behaviour).
fn wait_while_shell_starts(shell_age: Option<f64>, waited: Duration) -> bool {
    waited < EXTENSION_GRACE_LIMIT && shell_age.is_some_and(|a| a < SHELL_START_GRACE)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// `$XDG_CONFIG_HOME`, or `~/.config`: the config folder the app itself uses. The player must
/// read the same settings and saved properties: a unit inherits the session's environment, and
/// an isolated session (its own `XDG_CONFIG_HOME`/`DCONF_PROFILE`) would otherwise leave the
/// player watching an empty folder while the app writes the real one.
pub(crate) fn config_base() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".config"))
}

/// `$XDG_DATA_HOME`, or `~/.local/share`: same reasoning as `config_base`.
pub(crate) fn data_base() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".local/share"))
}
pub(crate) fn cache_base() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".cache"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback)).join("wallora")
}

/// The log of the wallpaper playing now (a link to its service's log).
pub fn log_path() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("current.log")
}

fn last_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("wallpaper")
}

/// The wallpaper applied last (also read from the name the first versions used).
pub fn last() -> Option<PathBuf> {
    let old = xdg("XDG_CONFIG_HOME", ".config").join("dernier-fond");
    let text = std::fs::read_to_string(last_file()).or_else(|_| std::fs::read_to_string(old)).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| p.is_dir())
}

/// A program installed next to this one.
pub(crate) fn bin(name: &str) -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).unwrap_or_else(|| PathBuf::from(name))
}

/// A player program, as a service runs it. The service outlives the app, and from an AppImage
/// the app's own folder exists only while the app runs (it is the AppImage's mount): there the
/// players, which need nothing but the C library, are copied once per version into
/// `$XDG_DATA_HOME/wallora/bin` and run from there.
fn player_bin(name: &str) -> PathBuf {
    let inside = bin(name);
    if std::env::var_os("APPIMAGE").is_none() {
        return inside;
    }
    stable_copy(&inside, &data_base().join("wallora/bin")).unwrap_or(inside)
}

/// `from` copied into `dir`, unless the copy there is already of the same file (same size and
/// time, kept in a stamp next to it). A copy replaces the old one in one rename: a player still
/// running the old one keeps it.
fn stable_copy(from: &Path, dir: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let meta = from.metadata().ok()?;
    let stamp = format!("{} {:?}", meta.len(), meta.modified().ok()?);
    let name = from.file_name()?;
    let to = dir.join(name);
    let stamp_file = dir.join(format!("{}.stamp", name.to_string_lossy()));
    if to.is_file() && std::fs::read_to_string(&stamp_file).is_ok_and(|s| s == stamp) {
        return Some(to);
    }
    std::fs::create_dir_all(dir).ok()?;
    let part = dir.join(format!(".{}.part", name.to_string_lossy()));
    std::fs::copy(from, &part).ok()?;
    std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).ok()?;
    std::fs::rename(&part, &to).ok()?;
    std::fs::write(&stamp_file, stamp).ok()?;
    Some(to)
}

fn forced() -> bool {
    std::env::var_os("WALLORA_NO_SYSTEMD").as_deref() == Some(std::ffi::OsStr::new("1"))
}

/// A session may have the tools installed but no answering user bus. All queries here
/// return a single property or no output. Never wait indefinitely for the manager.
fn bounded(cmd: &mut Command, limit: Duration) -> Option<std::process::Output> {
    use std::process::Stdio;
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let started = Instant::now();
    loop {
        if child.try_wait().ok()?.is_some() { return child.wait_with_output().ok(); }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn systemctl(args: &[&str]) -> Option<String> {
    if forced() { return None; }
    let out = bounded(Command::new("systemctl").arg("--user").args(args), Duration::from_secs(2))?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub(crate) fn has_manager() -> bool {
    !forced() && wallora_desktop::programs::in_path(std::env::var_os("PATH").as_deref(), "systemd-run")
        && systemctl(&["show", "--property=Version", "--value"]).is_some()
}

pub(crate) fn active(unit: &str) -> bool {
    detached::active(unit) || systemctl(&["is-active", "--quiet", &format!("{unit}.service")]).is_some()
}

/// An interrupted client may already have submitted its job. Do not start a second
/// player if the manager accepted it before the timeout.
pub(crate) fn managed_start(cmd: &mut Command, unit: &str) -> bool {
    bounded(cmd, Duration::from_secs(4)).is_some_and(|out| out.status.success())
        || unit_state(unit, true) == UnitState::Running
}

/// What the systemd manager knows of a wallpaper unit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UnitState {
    /// The manager does not know it: its name is free for `systemd-run`.
    Free,
    /// Known, but not running.
    Stopped,
    /// Running, or on its way there.
    Running,
}

/// The state of `unit` as the manager sees it. A unit it still knows cannot be started again
/// by `systemd-run` ("A unit with this name already exists"), whether it runs or not.
fn unit_state(unit: &str, managed: bool) -> UnitState {
    if detached::active(unit) {
        return UnitState::Running;
    }
    if !managed { return UnitState::Free; }
    let name = format!("{unit}.service");
    let show = |property: &str| systemctl(&["show", "-p", property, "--value", &name]);
    if show("LoadState").as_deref() != Some("loaded") {
        return UnitState::Free;
    }
    match show("ActiveState").as_deref() {
        Some("active") | Some("activating") | Some("reloading") => UnitState::Running,
        _ => UnitState::Stopped,
    }
}

/// The unit to start, and the unit the wallpaper plays now: `systemd-run` refuses a name the
/// manager already knows, so the unit to start is one it does not know, or one that is freed
/// before it starts.
fn pick_unit(states: [UnitState; 2]) -> (usize, Option<usize>) {
    let playing = states.iter().position(|s| *s == UnitState::Running);
    let target = match playing {
        Some(0) => 1,
        Some(_) => 0,
        // Nothing runs: the first unit the manager does not know takes the wallpaper.
        None => states.iter().position(|s| *s == UnitState::Free).unwrap_or(0),
    };
    (target, playing)
}

/// Frees the unit's name: the manager must not know it any more for `systemd-run` to take it
/// ("A unit with this name already exists"). The unit that plays is never the one freed.
fn free_unit(unit: &str) {
    if unit_state(unit, true) == UnitState::Free {
        return;
    }
    let _ = systemctl(&["stop", &format!("{unit}.service")]);
    let _ = systemctl(&["reset-failed", &format!("{unit}.service")]);
}

/// The wallpaper playing now, if any.
pub fn playing() -> Option<PathBuf> {
    UNITS.iter().any(|u| active(u)).then(last).flatten()
}

enum Desktop {
    Gnome { socket: PathBuf, bus: String, relay: bool },
    GnomeXwayland { display: String, auth: PathBuf },
    Wayland(String),
    X11(String),
}

impl Desktop {
    fn detect() -> Result<Self, String> {
        if gnome::shell_pid().is_some() {
            // At login the extension owns its bus name a few seconds after the shell: without
            // waiting, the wallpaper would take the X11 fallback instead of the extension's.
            let t0 = Instant::now();
            loop {
                if let Some(bus) = gnome::bus()
                    && gnome::shell_windows(&bus, &mut Vec::new()).is_some()
                {
                    let socket = gnome::wayland_socket().ok_or_else(|| tr("GNOME tourne mais sa connexion Wayland est introuvable."))?;
                    let relay = gnome::extension_relays(&bus);
                    return Ok(Self::Gnome { socket, bus, relay });
                }
                if !wait_while_shell_starts(gnome::shell_age(), t0.elapsed()) {
                    break;
                }
                std::thread::sleep(EXTENSION_GRACE_POLL);
            }
            let (display, auth) = gnome::xwayland().ok_or_else(|| tr("GNOME tourne sans l'extension Wallora, et son Xwayland est introuvable : installe l'extension (Réglages → Bureau)."))?;
            return Ok(Self::GnomeXwayland { display, auth });
        }
        if let Ok(w) = std::env::var("WAYLAND_DISPLAY")
            && !w.is_empty()
        {
            return Ok(Self::Wayland(w));
        }
        match std::env::var("DISPLAY") {
            Ok(d) if !d.is_empty() => Ok(Self::X11(d)),
            _ => Err(tr("Aucun bureau graphique trouvé (ni GNOME, ni Wayland, ni X11).")),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Gnome { .. } => tr("GNOME, Wayland natif (extension Wallora)"),
            Self::GnomeXwayland { .. } => tr("GNOME sans l'extension Wallora (moins fluide, sans pause) : Réglages → Bureau pour l'installer"),
            Self::Wayland(_) => tr("Wayland (layer-shell)"),
            Self::X11(_) => tr("X11"),
        }
    }

    /// The player, its mode flag and the environment it needs.
    fn player(&self) -> (PathBuf, Option<&'static str>, Vec<String>) {
        let view = player_bin("wallora-view");
        match self {
            Self::Gnome { socket, .. } => (view, Some("--gnome"), vec![format!("WAYLAND_DISPLAY={}", socket.display()), "DISPLAY=".into()]),
            Self::GnomeXwayland { display, auth } => {
                (view, Some("--desktop"), vec![format!("DISPLAY={display}"), format!("XAUTHORITY={}", auth.display()), "WAYLAND_DISPLAY=".into()])
            }
            Self::Wayland(w) => {
                let mut env = vec![format!("WAYLAND_DISPLAY={w}")];
                env.extend(compositor_env());
                (player_bin("wallora-wayland"), None, env)
            }
            Self::X11(d) => {
                let mut env = vec![format!("DISPLAY={d}"), "WAYLAND_DISPLAY=".into()];
                env.extend(std::env::var("XAUTHORITY").ok().map(|a| format!("XAUTHORITY={a}")));
                (view, Some("--desktop"), env)
            }
        }
    }
}

/// Keep the session's window query available to both systemd units.
pub(crate) fn compositor_env() -> impl Iterator<Item = String> {
    ["NIRI_SOCKET", "SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE", "XDG_CURRENT_DESKTOP",
     "XDG_SESSION_DESKTOP", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]
        .into_iter().filter_map(|k| std::env::var(k).ok().map(|value| format!("{k}={value}")))
}

/// What a wallpaper unit is started with: the desktop's own variables, and the app's own config,
/// data and cache folders — a unit inherits the session's environment otherwise, and read other
/// folders than the app (the split that kept saved properties from the player).
pub(crate) fn unit_env(env: &[String]) -> Vec<String> {
    env.iter()
        .map(|e| format!("--setenv={e}"))
        .chain([
            format!("--setenv=XDG_CONFIG_HOME={}", config_base().display()),
            format!("--setenv=XDG_DATA_HOME={}", data_base().display()),
            format!("--setenv=XDG_CACHE_HOME={}", cache_base().display()),
            format!("--setenv=XDG_STATE_HOME={}", crate::journal::dir().parent().unwrap_or(Path::new("/")).display()),
        ])
        .collect()
}

/// One launch at a time: quick clicks in the app started several wallpapers. A lock that
/// cannot be taken stops the launch: two wallpapers must never start at once.
fn lock(dir: &Path) -> Result<std::fs::File, String> {
    lock_in(dir).ok_or_else(|| tr(LOCK_UNAVAILABLE))
}

/// How long a launch waits for the one before it: 60 s in steps of 50 ms, more than the
/// longest launch.
const LOCK_WAIT_STEPS: u32 = 1200;

/// No graphics device the player can use.
const NO_GPU: &str = "Aucune carte graphique utilisable (ni Vulkan ni OpenGL) n'a été trouvée : installe le pilote graphique de ta carte (Arch : vulkan-radeon, vulkan-intel ou nvidia-utils · Fedora : mesa-vulkan-drivers · Ubuntu : mesa-vulkan-drivers).";
/// A Wayland compositor without layer-shell.
const NO_LAYER_SHELL: &str = "Ce bureau Wayland ne sait pas afficher de fond d'écran (il n'a pas layer-shell). Sous GNOME, active l'extension Wallora ; sinon, ouvre une session X11 ou un bureau qui a layer-shell (KDE, Sway, Hyprland, niri).";

/// What the user is told when the launch lock cannot be taken.
const LOCK_UNAVAILABLE: &str = "Le verrou de lancement est indisponible : aucun fond ne peut être lancé.";

/// The folder the launch lock lives in: the session's own runtime folder, else (a session
/// without one: `startx`, `su`, a container) a folder of the user's own cache. A shared
/// temporary folder is not used: another account could hold the file there and make every
/// launch wait.
fn lock_dir() -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let private = |p: &Path| p.is_absolute() && std::fs::symlink_metadata(p).is_ok_and(|m| {
        // SAFETY: geteuid has no preconditions.
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0
    });
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| private(p)) {
        return Some(dir);
    }
    let dir = cache_base().join("wallora/runtime");
    if !dir.is_absolute() { return None; }
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok()?;
    private(&dir).then_some(dir)
}

pub(crate) fn open_lock(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

fn lock_in(dir: &Path) -> Option<std::fs::File> {
    let f = open_lock(&dir.join("wallora-launch.lock")).ok()?;
    // A launch takes up to half a minute (first image, still, copies): the next one waits
    // for it, else it was refused and the wallpaper chosen last was lost, and « Arrêter »
    // went on without the lock and the launch then brought the wallpaper back. The wait is
    // bounded all the same: a lock is let go when its process ends, but one that hangs must
    // not keep every launch waiting for ever.
    for _ in 0..LOCK_WAIT_STEPS {
        if f.try_lock().is_ok() {
            return Some(f);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

/// The wallpaper folder a player process plays: the first argument of its command line.
fn player_dir(pid: u32) -> Option<PathBuf> {
    player_dir_of(&std::fs::read(format!("/proc/{pid}/cmdline")).ok()?)
}

/// The wallpaper folder a command line plays: only a player's own command line gives one, as
/// a pid recycled by another program would send the fallback to another program's folder.
fn player_dir_of(cmdline: &[u8]) -> Option<PathBuf> {
    let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
    let exe = Path::new(std::str::from_utf8(args.first()?).ok()?);
    if !is_player(exe, &args) {
        return None;
    }
    dir_of(cmdline)
}

/// The first argument of a command line (`/proc/<pid>/cmdline`, NUL separated), when it is not
/// an option.
fn dir_of(cmdline: &[u8]) -> Option<PathBuf> {
    cmdline
        .split(|&b| b == 0)
        .nth(1)
        .and_then(|a| std::str::from_utf8(a).ok())
        .filter(|a| !a.is_empty() && !a.starts_with('-'))
        .map(PathBuf::from)
}

/// Whether a command line is a Wallora player running as a wallpaper: the viewer in GNOME or
/// desktop mode, or the Wayland player with a wallpaper folder. One-off calls
/// (`--restore-background`, `--has-gnome-extension`) are not wallpapers.
fn is_player(exe: &Path, args: &[&[u8]]) -> bool {
    // The name is what counts, not the path: another installation's player (a package next to
    // a local build, the dev copy next to the installed one) is still a wallpaper to stop.
    let name = exe.file_name().and_then(|n| n.to_str());
    let viewer = name == Some("wallora-view") && args.iter().any(|a| *a == b"--gnome" || *a == b"--desktop");
    let wayland = name == Some("wallora-wayland") && args.len() > 1;
    viewer || wayland
}

/// Wallora players running as wallpapers (not one-off calls like `--has-gnome-extension`).
fn players() -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let args: Vec<&[u8]> = cmd.split(|&b| b == 0).collect();
            let exe = Path::new(std::str::from_utf8(args.first()?).ok()?);
            is_player(exe, &args).then_some(pid)
        })
        .collect()
}

/// Whether `pid` is the player `unit` runs: the unit's MainPID, or a process of the unit's own
/// cgroup. `cgroup` is the text of `/proc/<pid>/cgroup`, when it could be read.
fn is_unit_player(pid: u32, unit: &str, main: Option<u32>, cgroup: Option<&str>) -> bool {
    // MainPID alone is not enough: it reads 0 while the unit restarts, and "no pid to keep" then
    // killed the wallpaper that had just started.
    Some(pid) == main || cgroup.is_none_or(|cg| cg.split('/').any(|c| c == format!("{unit}.service")))
}

/// The players to kill: the running ones (`pid`, cgroup text) that are not `unit`'s own.
fn players_to_kill(found: &[(u32, Option<String>)], unit: &str, main: Option<u32>) -> Vec<u32> {
    found.iter().filter(|(pid, cgroup)| !is_unit_player(*pid, unit, main, cgroup.as_deref())).map(|(pid, _)| *pid).collect()
}

fn terminate_player(pid: u32) {
    // SAFETY: only positive process IDs from /proc are accepted, never process groups.
    if pid > 1 && pid <= i32::MAX as u32 && unsafe { libc::kill(pid as i32, libc::SIGTERM) } < 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ESRCH) { problem!("stop player {pid}: {e}"); }
    }
}

fn kill_players_except(unit: &str, main: Option<u32>) {
    let found: Vec<(u32, Option<String>)> = players().into_iter().map(|pid| (pid, std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok())).collect();
    for pid in players_to_kill(&found, unit, main) {
        terminate_player(pid);
    }
}

fn kill_players() {
    for pid in players() {
        terminate_player(pid);
    }
}

fn main_pid(unit: &str) -> Option<u32> {
    if let Some(pid) = detached::pid(unit) {
        return Some(pid);
    }
    systemctl(&["show", "-p", "MainPID", "--value", &format!("{unit}.service")])?.parse().ok().filter(|p| *p != 0)
}

fn stop_unit(unit: &str) -> Result<(), String> {
    if detached::active(unit) {
        return detached::stop(unit).map_err(|e| e.to_string());
    }
    let _ = systemctl(&["stop", &format!("{unit}.service")]);
    Ok(())
}

fn stop_units() {
    for unit in UNITS {
        if let Err(e) = detached::stop(unit) {
            problem!("{unit}: {e}");
        }
    }
    if !has_manager() {
        return;
    }
    let _ = systemctl(&["stop", "wallora.service", "wallora-b.service"]);
    kill_players();
}

/// Why `start` failed, if it did. `log` is what the player wrote so far. A unit that is up
/// without having drawn a frame is not a started wallpaper: apply() then leaves the old one
/// running instead of stopping it and exposing a bare desktop.
fn start_failure(log: &str, active: bool, marker: &Marker) -> Option<String> {
    // A player that cannot run on this machine at all says why in one line.
    if log.contains(wallora_desktop::failure::NO_GPU) {
        return Some(tr(NO_GPU));
    }
    if log.contains(wallora_desktop::failure::NO_LAYER_SHELL) {
        return Some(tr(NO_LAYER_SHELL));
    }
    let tail: Vec<&str> = log.lines().rev().take(5).collect();
    let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    if !active {
        return Some(trf("Le fond s'est arrêté au démarrage :\n{0}", &[&tail]));
    }
    if !marker.on_screen(log) {
        return Some(trf("Le fond n'a pas affiché sa première image en 10 s :\n{0}", &[&tail]));
    }
    None
}

/// Stops the wallpaper and gives GNOME back its own desktop picture.
pub fn stop() {
    // Stopping is idempotent: a lock that cannot be taken does not keep the wallpaper from
    // being stopped.
    let _lock = lock_dir().and_then(|dir| lock(&dir).ok());
    crate::journal::info("wallpaper stopped");
    stop_units();
    if let Err(e) = detached::stop("wallora-rotation") {
        problem!("wallora-rotation: {e}");
    }
    let _ = Command::new(bin("wallora-view")).arg("--restore-background").status();
    crate::accent::restore();
}

/// Whether the extension reports a live copy of `pid`'s wallpaper on every screen. Extensions
/// before the report send no copies list at all: nothing to check, they pass.
fn clones_follow(state: &gnome::ShellState, pid: u32) -> bool {
    !state.clones_reported
        || (state.monitors > 0 && (0..state.monitors as u64).all(|m| state.clones.iter().any(|c| c.monitor == m && c.pid == pid)))
}

/// Waits for the copies to show `pid`'s window (the extension looks again every second).
fn wait_for_clones(bus: &str, pid: u32) -> bool {
    let t0 = Instant::now();
    loop {
        if gnome::shell_windows(bus, &mut Vec::new()).is_some_and(|s| clones_follow(&s, pid)) {
            return true;
        }
        if t0.elapsed() >= Duration::from_secs(8) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Waits until the view has made the wallpaper GNOME's own picture (logged when the picture is
/// written). Best effort: gives up after the limit.
fn wait_for_still(path: &Path, limit: Duration, marker: &Marker) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if std::fs::read_to_string(path).is_ok_and(|l| marker.still_set(&l)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// The wallpaper applied last, written in one step: a file cut short by a crash would be read
/// as no wallpaper at all, and `--apply` without a folder would then have nothing to play.
fn write_last(path: &Path, dir: &Path) {
    if let Err(e) = crate::atomic::write_atomic(path, dir.to_string_lossy().as_bytes()) {
        problem!("last wallpaper not saved ({}): {e}", path.display());
    }
}

/// Whether a wallpaper folder is a scene (scenes need Wallpaper Engine's shaders).
fn is_video(dir: &Path) -> bool {
    std::fs::read(dir.join("project.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["type"].as_str().map(str::to_lowercase))
        .is_some_and(|t| t == "video")
}

fn is_scene(dir: &Path) -> bool {
    std::fs::read(dir.join("project.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["type"].as_str().map(str::to_lowercase))
        .is_none_or(|t| t == "scene")
}

/// Whether the old wallpaper keeps playing until the new one's first frame is on screen. With
/// the extension's relay, the copies hand over; on X11, the new desktop windows are mapped once
/// they have an image, above the old ones. Measured under Openbox (picom): stopping the old one
/// first left the desktop's own background on the screen for 0.3 s between the two.
fn hands_over(desktop: &Desktop) -> bool {
    matches!(desktop, Desktop::Gnome { relay: true, .. } | Desktop::X11(_))
}

/// Plays `dir` as the wallpaper. Ok gives the mode used, Err what went wrong, for the user.
pub fn apply(dir: &Path) -> Result<String, String> {
    apply_and(dir, true)
}

/// Starts `dir` again for new playback settings: the same wallpaper, so a pause the user
/// asked for stays.
pub fn relaunch(dir: &Path) -> Result<String, String> {
    apply_and(dir, false)
}

/// Lifts the pause of Wallora's « pause » shortcut. Applying a wallpaper, by hand or at login,
/// means wanting to see it: the pause, kept in a file across sessions, would otherwise leave
/// the wallpaper frozen with nothing saying why.
pub fn resume() {
    if !wallora_desktop::user_paused() {
        return;
    }
    match wallora_desktop::set_user_paused(false) {
        Ok(()) => crate::journal::info("pause lifted"),
        Err(e) => problem!("pause not lifted: {e}"),
    }
}

fn apply_and(dir: &Path, lift_pause: bool) -> Result<String, String> {
    let name = crate::journal::wallpaper(dir);
    crate::journal::info(format!("apply {name}"));
    if lift_pause {
        resume();
    }
    let result = apply_logged(dir);
    match &result {
        Ok(mode) => {
            crate::journal::info(format!("playing {name} ({mode}); player log: {}", log_path().display()));
            let log = std::fs::read_to_string(log_path()).unwrap_or_default();
            if log.contains(wallora_desktop::failure::CONVERTING) {
                crate::journal::info(tr("Ton ffmpeg décode le H.264 sans la carte graphique : Wallora fait une copie VP9 de cette vidéo, plus légère. Le processeur travaille davantage en attendant ; la copie sert ensuite à chaque fois."));
            }
            if log.contains(wallora_desktop::failure::SOFTWARE) {
                crate::journal::warn(tr("Le fond est dessiné par le processeur (aucun pilote graphique Vulkan ou OpenGL pour la carte) : il sera lent. Installe le pilote de ta carte, ou baisse la qualité dans Réglages."));
            }
        }
        Err(e) => crate::journal::error(format!("{name} did not start: {e}")),
    }
    result
}

fn apply_logged(dir: &Path) -> Result<String, String> {
    let lock_dir = lock_dir().ok_or_else(|| tr(LOCK_UNAVAILABLE))?;
    let mode = apply_in(&lock_dir, dir)?;
    if let Err(error) = crate::rotation::ensure() {
        problem!("rotation timer not started: {error}");
    }
    Ok(mode)
}

/// The launch, with the folder the launch lock lives in.
fn apply_in(lock_dir: &Path, dir: &Path) -> Result<String, String> {
    let _lock = lock(lock_dir)?;
    let dir = dir.canonicalize().map_err(|e| trf("Fond introuvable ({0}) : {1}", &[&dir.display().to_string(), &e.to_string()]))?;
    let desktop = Desktop::detect()?;
    let assets = wallora_library::we_assets();
    if is_video(&dir) {
        let path = std::env::var_os("PATH");
        if let Some(missing) = ["ffmpeg", "ffprobe"].into_iter().find(|p| !wallora_desktop::programs::in_path(path.as_deref(), p)) {
            return Err(trf("Les fonds vidéo ont besoin de {0} : installe le paquet ffmpeg de ta distribution.", &[missing]));
        }
    }
    if assets.is_none() && is_scene(&dir) {
        return Err(tr("Dossier de Wallpaper Engine introuvable : installe Wallpaper Engine dans Steam (les scènes utilisent ses shaders)."));
    }
    let command = desktop.player();
    start_on(dir, desktop, assets, command)
}

fn start_on(dir: PathBuf, desktop: Desktop, assets: Option<PathBuf>, command: (PathBuf, Option<&str>, Vec<String>)) -> Result<String, String> {
    let mut managed = has_manager();
    // The wallpaper applied before: given back as « the last one » if this one cannot start.
    let before = last();
    write_last(&last_file(), &dir);

    let states = [unit_state(UNITS[0], managed), unit_state(UNITS[1], managed)];
    let (target, playing) = pick_unit(states);
    let unit = UNITS[target];
    let mut old = playing.map(|i| UNITS[i]);
    if !hands_over(&desktop) {
        // Without the extension's relay the old wallpaper would stay above the new one.
        stop_units();
        old = None;
    }
    let ulog = log_path().with_file_name(format!("{unit}.log"));
    let _ = std::fs::create_dir_all(ulog.parent().unwrap_or(&ulog));

    let (player, mode, env) = command;
    // Starts `unit` on `dir` and waits until its first frame is on screen (10 s at most).
    let start = |unit: &str, dir: &Path, ulog: &Path, managed: &mut bool| -> Result<Marker, String> {
        if *managed { let _ = systemctl(&["reset-failed", &format!("{unit}.service")]); }
        let _ = std::fs::write(ulog, b"");
        // The marker of this launch: the token the player prints when its first frame is on
        // screen. Only the player knows it, so a script error is never taken for a frame.
        let marker = Marker::new();
        let mut vars = env.clone();
        vars.push(marker.env());
        // The renderer chosen in Settings (OpenGL instead of Vulkan).
        vars.extend(crate::settings::renderer_env().map(|(k, v)| format!("{k}={v}")));
        let configure = |c: &mut Command| {
            c.arg(dir);
            if let Some(a) = &assets { c.arg("--assets").arg(a); }
            c.args(mode);
        };
        if *managed {
            let mut c = Command::new("systemd-run");
            c.args(["--user", "--quiet", "--collect", &format!("--unit={unit}")])
                // Both streams go to the same log, in append mode: two modes on one file would
                // give the two of them a write position each, and the stdout could overwrite the
                // errors already written.
                .arg(format!("--property=StandardOutput=append:{}", ulog.display()))
                .arg(format!("--property=StandardError=append:{}", ulog.display()))
                // A renderer crash (a screen change mid-frame killed one) must not leave the
                // screens on GNOME's own picture for the rest of the session.
                .arg("--property=Restart=on-failure")
                .arg("--property=RestartSec=3s")
                // A player that cannot run here at all (no graphics device, no layer-shell) exits
                // with this status: restarting would fail the same way ten times.
                .arg(format!("--property=RestartPreventExitStatus={}", wallora_desktop::failure::EXIT))
                // A mutter crash takes the Wayland socket with the shell; the default limits
                // (3 starts in 10 s) gave up 9 s before the restarted shell came back and the
                // wallpaper stayed dead until the next apply. The player also waits up to a
                // minute for the socket itself, so starts spread far beyond this window.
                .arg("--property=StartLimitIntervalSec=240")
                .arg("--property=StartLimitBurst=10");
            c.args(unit_env(&vars));
            c.arg(&player);
            configure(&mut c);
            *managed = managed_start(&mut c, unit);
        }
        if !*managed {
            let mut c = Command::new(&player);
            c.envs(vars.iter().filter_map(|v| v.split_once('=')));
            configure(&mut c);
            detached::spawn(unit, &c, ulog)?;
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(10) {
            if std::fs::read_to_string(ulog).is_ok_and(|l| marker.on_screen(&l)) || !active(unit) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let text = std::fs::read_to_string(ulog).unwrap_or_default();
        match start_failure(&text, active(unit), &marker) {
            Some(e) => Err(e),
            None => Ok(marker),
        }
    };

    // The unit must be free: `systemd-run` refuses a name the manager still knows.
    detached::stop(unit).map_err(|e| e.to_string())?;
    if managed { free_unit(unit); }
    let marker = match start(unit, &dir, &ulog, &mut managed) {
        Ok(marker) => marker,
        Err(e) => {
            // Left running, the unit that showed nothing would start again and again
            // (Restart=on-failure) above the wallpaper still playing, and the next session
            // would bring back a wallpaper that does not start.
            stop_unit(unit)?;
            if let Some(before) = before {
                write_last(&last_file(), &before);
            }
            return Err(e);
        }
    };
    let link = log_path();
    let _ = std::fs::remove_file(&link);
    let _ = std::os::unix::fs::symlink(&ulog, &link);
    // While the copies hand over, GNOME's own picture is what shows. It was written a second or
    // two after the first frame, so stopping the old wallpaper right away exposed the older
    // still: wait for the new one first.
    if matches!(desktop, Desktop::Gnome { relay: true, .. }) {
        wait_for_still(&ulog, Duration::from_secs(10), &marker);
    }
    // The wallpaper the old unit plays, read before it is stopped: brought back on the screen
    // that may not follow the new one.
    let previous = old.and_then(main_pid).and_then(player_dir);
    if let Some(o) = old {
        stop_unit(o)?;
    }
    let pid = main_pid(unit);
    if managed { kill_players_except(unit, pid); }

    // The extension must show the new window in every background: otherwise that screen keeps
    // GNOME's own picture. The older wallpaper is then started again next to the new one, which
    // stays where its copies show it: stopping everything to restart the new one left a bare
    // desktop for ten seconds, which is worse than the older wallpaper on one screen.
    if let (Desktop::Gnome { bus, relay: true, .. }, Some(p)) = (&desktop, pid)
        && !wait_for_clones(bus, p)
    {
        if let (Some(o), Some(dir)) = (old, previous.as_deref()) {
            let olog = log_path().with_file_name(format!("{o}.log"));
            start(o, dir, &olog, &mut managed)?;
        }
        return Err(tr("Le fond tourne mais l'extension Wallora ne l'affiche pas sur tous les écrans : celui qui n'a pas suivi garde l'ancien fond. Recharger l'extension (ou se déconnecter puis se reconnecter) corrige."));
    }
    Ok(desktop.name())
}

/// Command-line use, for autostart and scripts: `--apply DIR`, `--apply` (the last one),
/// `--stop`. Returns the exit status when the arguments were one of these.
pub fn command_line(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str)? {
        "--stop" => {
            stop();
            println!("{}", tr("Wallora arrêté."));
            Some(0)
        }
        "--apply" => {
            let Some(dir) = args.get(1).map(PathBuf::from).or_else(last) else {
                problem!("Aucun fond à relancer : wallora-app --apply DOSSIER_DU_FOND");
                return Some(2);
            };
            match apply(&dir) {
                Ok(mode) => {
                    // At login too, the desktop takes the wallpaper's colour.
                    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    crate::accent::follow(&dir, &id);
                    println!("{}", trf("Fond lancé : {0} — {1} (journal : {2})", &[&dir.display().to_string(), &mode, &log_path().display().to_string()]));
                    Some(0)
                }
                Err(e) => {
                    eprintln!("{e}");
                    Some(1)
                }
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_players_handover_and_stop_with_no_service_manager() {
        use std::{fs, os::unix::fs::PermissionsExt};
        if std::env::var_os("WALLORA_TEST_DETACHED").is_none() {
            let root = std::env::temp_dir().join(format!("wallora-detached-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            assert!(Command::new("/bin/mkfifo").arg(root.join("player-hold")).status().unwrap().success());
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "launch::tests::detached_players_handover_and_stop_with_no_service_manager", "--nocapture"])
                .env_clear().env("WALLORA_TEST_DETACHED", "1").env("PATH", &root).env("HOME", &root)
                .env("XDG_CONFIG_HOME", root.join("config")).env("XDG_CACHE_HOME", root.join("cache"))
                .env("XDG_DATA_HOME", root.join("data")).env("XDG_STATE_HOME", root.join("state")).env("XDG_RUNTIME_DIR", &root).status().unwrap();
            fs::remove_dir_all(&root).unwrap();
            assert!(status.success());
            return;
        }
        let root = home();
        assert!(root.starts_with(std::env::temp_dir()));
        let player = root.join("fake-player");
        // Keep the fake player's executable stable after the ready marker: during exec,
        // /proc/PID/environ can briefly be unreadable even though the child is still alive.
        fs::write(&player, r#"#!/bin/bash
[ "$DISPLAY" = ":test" ] || exit 3
exec 3<> "${0%/*}/player-hold" || exit 4
echo "$WALLORA_FRAME_TOKEN"
IFS= read -r -t 30 _ <&3
"#).unwrap();
        fs::set_permissions(&player, fs::Permissions::from_mode(0o700)).unwrap();
        let launch = |name: &str, program: &Path| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            start_on(dir, Desktop::X11(":test".into()), None, (program.to_owned(), Some("--desktop"), vec!["DISPLAY=:test".into()]))
        };
        if std::env::var_os("WALLORA_TEST_FORCED").is_some() {
            assert!(!has_manager() && !active("wallora"));
            let runtime = lock_dir().unwrap();
            assert_eq!(runtime, root.join("cache/wallora/runtime"));
            assert_eq!(fs::metadata(&runtime).unwrap().permissions().mode() & 0o077, 0);
            launch("fallback", &player).unwrap();
            assert_eq!(playing(), Some(root.join("fallback")));
            assert!(runtime.join("wallora.pid").is_file());
            stop_units();
            assert!(playing().is_none());
            return;
        }
        assert!(!has_manager());
        if std::env::var_os("WALLORA_TEST_LAUNCHER").is_some() {
            launch("first", &player).unwrap();
            return;
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "launch::tests::detached_players_handover_and_stop_with_no_service_manager"])
            .env("WALLORA_TEST_LAUNCHER", "1").status().unwrap();
        assert!(status.success());
        let first = detached::pid(UNITS[0]).unwrap();
        // SAFETY: getsid only inspects the isolated test child.
        let session = unsafe { libc::getsid(first as i32) };
        assert!(session > 1 && session != first as i32);
        assert_eq!(fs::read_to_string(root.join("wallora.pid")).unwrap().split_whitespace().last().unwrap(), session.to_string());
        assert_eq!(playing(), Some(root.join("first")));
        let broken = root.join("unsupported");
        fs::write(&broken, format!("#!/bin/sh\nexit {}\n", wallora_desktop::failure::EXIT)).unwrap();
        fs::set_permissions(&broken, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(launch("broken", &broken).is_err());
        assert_eq!(playing(), Some(root.join("first")));
        assert_eq!(detached::pid(UNITS[0]), Some(first));
        // SAFETY: only the fake player in this test's private directory.
        assert_eq!(unsafe { libc::kill(first as i32, libc::SIGKILL) }, 0);
        let start = Instant::now();
        while detached::pid(UNITS[0]).is_none_or(|pid| pid == first) {
            assert!(start.elapsed() < Duration::from_secs(8));
            assert_eq!(playing(), Some(root.join("first")));
            std::thread::sleep(Duration::from_millis(50));
        }
        launch("second", &player).unwrap();
        assert_eq!(playing(), Some(root.join("second")));
        assert_eq!(detached::pid(UNITS[0]), None);
        let second = detached::pid(UNITS[1]).unwrap();
        assert_ne!(first, second);
        stop_units();
        assert!(playing().is_none());
        let stale = lock_dir().unwrap().join("wallora.pid");
        fs::write(stale, format!("{} invalid", std::process::id())).unwrap();
        assert_eq!(detached::pid(UNITS[0]), None);
        stop_units();

        // Both programs in PATH, but a user manager may not be running.
        for name in ["systemd-run", "systemctl"] {
            fs::write(root.join(name), "#!/bin/sh
exit 1
").unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(!has_manager());
        fs::write(root.join("systemctl"), "#!/bin/sh
exit 0
").unwrap();
        assert!(has_manager());
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "launch::tests::detached_players_handover_and_stop_with_no_service_manager"])
            .env("WALLORA_TEST_FORCED", "1").env("WALLORA_NO_SYSTEMD", "1").env_remove("XDG_RUNTIME_DIR")
            .status().unwrap();
        assert!(status.success());
    }

    #[test]
    fn unresponsive_service_commands_are_bounded() {
        let start = Instant::now();
        assert!(bounded(Command::new("/bin/sleep").arg("30"), Duration::from_millis(100)).is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_player_is_copied_once_and_again_when_it_changes() {
        let base = std::env::temp_dir().join(format!("wallora-stable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("mount")).unwrap();
        let from = base.join("mount/wallora-view");
        std::fs::write(&from, b"one").unwrap();
        let to = stable_copy(&from, &base.join("bin")).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"one");
        let first = std::fs::metadata(&to).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(stable_copy(&from, &base.join("bin")).unwrap(), to);
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), first, "the same file is not copied again");
        std::fs::write(&from, b"two!").unwrap();
        stable_copy(&from, &base.join("bin")).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"two!", "a new version replaces the copy");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extension_grace_only_while_the_shell_starts() {
        // Shell just started: the extension may still be on its way, wait (within the limit).
        assert!(wait_while_shell_starts(Some(3.0), Duration::ZERO));
        assert!(wait_while_shell_starts(Some(3.0), EXTENSION_GRACE_LIMIT - Duration::from_millis(1)));
        // Past the limit, stop waiting: the fallback applies.
        assert!(!wait_while_shell_starts(Some(3.0), EXTENSION_GRACE_LIMIT));
        // A shell that has been up for a while without the extension: it is absent, not late.
        assert!(!wait_while_shell_starts(Some(3600.0), Duration::ZERO));
        // Unknown shell age: nothing waits (the previous behaviour).
        assert!(!wait_while_shell_starts(None, Duration::ZERO));
    }

    #[test]
    fn a_wallpaper_that_drew_nothing_is_not_a_started_wallpaper() {
        let marker = Marker::new();
        // The unit is up and its first frame is on screen: started.
        let drawn = format!("[1.20 s] first frame on screen (that frame took 0.40 s) [{}]\n", marker.token());
        assert!(start_failure(&drawn, true, &marker).is_none());
        // Up, but nothing drawn within the limit: not started. apply() must then leave the old
        // wallpaper running instead of stopping it and exposing a bare desktop.
        assert!(start_failure("", true, &marker).is_some());
        assert!(start_failure("[0.30 s] windows created\n", true, &marker).is_some());
        // Stopped: the reason is the stop, with the end of the log.
        assert!(start_failure("boom\n", false, &marker).is_some_and(|e| e.contains("boom")));
    }

    #[test]
    fn a_script_error_is_not_a_frame_on_screen() {
        let marker = Marker::new();
        // A script error that happens to say the words is not a frame on screen: the app
        // looks for the token only the player knows.
        assert!(start_failure("script error: first frame on screen\n", true, &marker).is_some());
        // A player that cannot run here says why, whatever else the log holds.
        let no_gpu = format!("loading\n{} (no graphics adapter: none found)\n", wallora_desktop::failure::NO_GPU);
        assert_eq!(start_failure(&no_gpu, false, &marker), Some(tr(NO_GPU)));
        let no_ls = format!("{} (missing global)\n", wallora_desktop::failure::NO_LAYER_SHELL);
        assert_eq!(start_failure(&no_ls, false, &marker), Some(tr(NO_LAYER_SHELL)));
        // The line the player prints, with the token: started.
        let drawn = format!("[1.20 s] first frame on screen (that frame took 0.40 s) [{}]\n", marker.token());
        assert!(start_failure(&drawn, true, &marker).is_none());
    }

    #[test]
    fn the_player_of_the_new_unit_survives_without_a_main_pid() {
        let unit_cgroup = |u: &str| Some(format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/{u}.service"));
        // systemd reports no MainPID (the unit is restarting): the player in its cgroup is still
        // the one it runs, and must not be killed with the strays.
        let found = vec![(4242, unit_cgroup("wallora")), (4243, unit_cgroup("wallora-b")), (4244, None)];
        assert_eq!(players_to_kill(&found, "wallora", None), vec![4243]);
        // `wallora-b.service` is not `wallora.service`: the sibling unit's player goes.
        assert_eq!(players_to_kill(&found, "wallora-b", None), vec![4242]);
        // A stray outside both units goes too.
        let stray = (4245, Some("0::/user.slice/user-1000.slice/user@1000.service/init.scope".to_string()));
        assert_eq!(players_to_kill(&[stray], "wallora", None), vec![4245]);
        // A known MainPID is kept even when its cgroup cannot be read, and so is a cgroup that
        // cannot be read at all: a stray left behind costs a second wallpaper, a wrong kill
        // costs the wallpaper that just started.
        assert!(is_unit_player(4243, "wallora", Some(4243), None));
        assert!(is_unit_player(4244, "wallora", None, None));
    }

    #[test]
    fn a_still_that_could_not_be_set_is_not_taken_for_the_wallpaper() {
        let marker = Marker::new();
        let still = format!("GNOME desktop picture: still of the wallpaper (overview) [{}]", marker.token());
        assert!(marker.still_set(&still));
        // The line printed when it failed starts with the same words.
        assert!(!marker.still_set(&format!("GNOME desktop picture not set [{}]", marker.token())));
    }

    #[test]
    fn a_wallpaper_unit_reads_the_apps_own_folders() {
        let args = unit_env(&["WALLORA_X=1".to_string()]);
        assert!(args.contains(&"--setenv=WALLORA_X=1".to_string()), "{args:?}");
        for var in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            assert!(args.iter().any(|a| a.starts_with(&format!("--setenv={var}="))), "{var} missing from {args:?}");
        }
    }

    #[test]
    fn the_launch_lock_never_goes_through_a_link() {
        // A shared /tmp: the lock file could be made to point at a file that matters.
        let dir = std::env::temp_dir().join(format!("wallora-lock-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        let link = dir.join("wallora-launch.lock");
        let _ = std::os::unix::fs::symlink(&victim, &link);
        assert!(lock_in(&dir).is_none(), "no lock through a link");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "the file it points at is untouched");
        // A lock file of its own is taken.
        let _ = std::fs::remove_file(&link);
        assert!(lock_in(&dir).is_some(), "a lock of its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_player_of_another_installation_is_a_wallpaper_too() {
        // A package install next to a local build (or the dev copy next to the installed one):
        // the player of the other installation is still a wallpaper that must be stopped, or two
        // wallpapers stack on the same screen and the extension picks one of them at random.
        let other: Vec<&[u8]> = vec![b"/usr/bin/wallora-view", b"/wallpapers/fond", b"--gnome"];
        assert!(is_player(Path::new("/usr/bin/wallora-view"), &other), "the other installation's viewer");
        let other: Vec<&[u8]> = vec![b"/usr/bin/wallora-wayland", b"/wallpapers/fond"];
        assert!(is_player(Path::new("/usr/bin/wallora-wayland"), &other), "the other installation's Wayland player");
        // This installation's own player still counts, and one-off calls still do not.
        let own: Vec<&[u8]> = vec![b"wallora-view", b"/wallpapers/fond", b"--gnome"];
        assert!(is_player(&bin("wallora-view"), &own));
        assert!(!is_player(&bin("wallora-view"), &[b"wallora-view", b"--restore-background"]));
        assert!(!is_player(&bin("wallora-wayland"), &[b"wallora-wayland"]));
        assert!(!is_player(Path::new("/usr/bin/other"), &[b"/usr/bin/other", b"--gnome"]));
    }

    #[test]
    fn the_players_first_argument_is_the_wallpaper_it_plays() {
        // `/proc/<pid>/cmdline`, NUL separated: the folder comes before the options.
        assert_eq!(dir_of(b"wallora-view\0/wallpapers/one\0--assets\0/a\0--gnome\0"), Some(PathBuf::from("/wallpapers/one")));
        // Only options, or nothing after the program: no wallpaper to bring back.
        assert_eq!(dir_of(b"wallora-view\0--assets\0/a\0"), None);
        assert_eq!(dir_of(b"wallora-view\0"), None);
    }

    #[test]
    fn every_screen_must_show_the_new_wallpaper() {
        use gnome::{ShellClone, ShellState};
        let to_clones = |v: &[(u64, u32)]| v.iter().map(|&(monitor, pid)| ShellClone { monitor, pid }).collect();
        let state = |monitors: usize, list: &[(u64, u32)]| ShellState {
            monitors,
            clones: to_clones(list),
            clones_reported: true,
            ..Default::default()
        };
        // Both screens show the process that just started.
        assert!(clones_follow(&state(2, &[(0, 137), (1, 137)]), 137));
        // A screen still waiting for a window (pid 0) or showing an older process: not done.
        assert!(!clones_follow(&state(2, &[(0, 137), (1, 0)]), 137));
        assert!(!clones_follow(&state(2, &[(0, 137), (1, 99)]), 137));
        // A screen without any copy at all, and GNOME reporting no screens.
        assert!(!clones_follow(&state(2, &[(0, 137)]), 137));
        assert!(!clones_follow(&state(0, &[]), 137));
        // Extensions before the report send no copies: nothing to check, they pass.
        assert!(clones_follow(&ShellState { monitors: 2, ..Default::default() }, 137));
    }

    #[test]
    fn the_unit_started_is_one_the_manager_does_not_know() {
        // The wallpaper plays on the first unit: the second one takes the new wallpaper.
        assert_eq!(pick_unit([UnitState::Running, UnitState::Free]), (1, Some(0)));
        // Nothing plays: a unit the manager does not know takes the wallpaper.
        assert_eq!(pick_unit([UnitState::Free, UnitState::Free]), (0, None));
        // The first unit is known but stopped, the second one is free: the free one takes it.
        assert_eq!(pick_unit([UnitState::Stopped, UnitState::Free]), (1, None));
        // The wallpaper plays on the second unit: the first one takes the new wallpaper.
        assert_eq!(pick_unit([UnitState::Free, UnitState::Running]), (0, Some(1)));
        // Both units run (the fallback brought the old wallpaper back): the new wallpaper takes
        // the second one, which is freed before it starts.
        assert_eq!(pick_unit([UnitState::Running, UnitState::Running]), (1, Some(0)));
    }

    #[test]
    fn a_launch_that_cannot_lock_does_not_go_through() {
        // A link where the lock file is: the lock cannot be taken, and no launch goes through.
        let dir = std::env::temp_dir().join(format!("wallora-launch-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("wallora-launch.lock")).unwrap();
        let err = apply_in(&dir, Path::new("/nonexistent-wallpaper")).unwrap_err();
        assert!(err.contains("verrou"), "{err}");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_wallpaper_is_written_in_one_step() {
        let dir = std::env::temp_dir().join(format!("wallora-last-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wallpaper");
        write_last(&path, Path::new("/wallpapers/fond"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "/wallpapers/fond");
        // A link where the file is is replaced, not written through.
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        write_last(&path, Path::new("/wallpapers/other"));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "/wallpapers/other");
        // No temporary file is left behind.
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.ends_with(".tmp")).count(), 0, "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_player_gives_the_folder_to_bring_back() {
        assert_eq!(player_dir_of(b"wallora-view\0/wallpapers/fond\0--assets\0/a\0--gnome\0"), Some(PathBuf::from("/wallpapers/fond")));
        // A pid recycled by another program: its folder is not a wallpaper to bring back.
        assert_eq!(player_dir_of(b"/usr/bin/other\0/wallpapers/other-folder\0"), None);
        // Options only: no folder to bring back.
        assert_eq!(player_dir_of(b"wallora-view\0--assets\0/a\0"), None);
    }

    #[test]
    fn the_source_stays_readable_by_the_search_tools() {
        // A NUL byte in the source makes the file "binary" for grep and ripgrep: the most
        // critical file of the project then goes missing from every search.
        let source = include_str!("launch.rs");
        assert!(!source.contains('\0'), "the source holds a NUL byte");
    }
}
