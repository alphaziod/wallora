//! Desktop integration: when the wallpaper should stop drawing, with Wallpaper Engine's
//! playback rules (see [`Settings`]).
//!
//! Checked every second on a separate thread:
//! - a game runs through Feral GameMode (`gamemoderun %command%` in Steam, Lutris, Heroic…):
//!   the "fullscreen" rule, on every screen (GameMode does not say which) — only where the
//!   game's window cannot be seen (Wayland without the GNOME extension or niri); on a real X
//!   server every game is an X11 window, paused for only while it covers its screen;
//! - an X11 window is fullscreen or maximized on a screen (most Proton and Wine games, under
//!   X11 desktops and under GNOME through Xwayland): the "fullscreen" / "maximized" rules, on
//!   that screen;
//! - another X11 window has the focus: the "focus" rule;
//! - GNOME has put the screens to sleep: the "sleep" rule;
//! - the computer runs on battery: the "battery" rule.
//!
//! Wayland windows cannot be seen by other programs, so a maximized Wayland window does not
//! pause the wallpaper (fullscreen Wayland games do, through GameMode), except where the
//! desktop tells: GNOME with the Wallora extension, and niri through its IPC socket.

pub mod assign;
pub mod failure;
pub mod gnome;
pub mod marker;
pub mod niri;
pub mod programs;
pub mod scene_still;
pub mod screens;
pub mod session;
pub mod settings;
pub mod x11;
pub mod x11_input;

pub use settings::{Action, AppRule, Condition, PostProcessing, Settings};

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The wallpaper the app applied last, as the app writes it in its own configuration (the
/// "wallpaper" file next to the settings): the player reads it to know that the wallpaper it
/// shows has been replaced by another one.
pub fn applied_wallpaper() -> Option<String> {
    let path = Settings::path()?.parent()?.join("wallpaper");
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

/// Number of programs GameMode is serving now (None: GameMode not reachable).
pub fn gamemode_clients() -> Option<u32> {
    let out = Command::new("busctl")
        .args(["--user", "get-property", "com.feralinteractive.GameMode", "/com/feralinteractive/GameMode", "com.feralinteractive.GameMode", "ClientCount"])
        .output()
        .ok()?;
    parse_client_count(&String::from_utf8_lossy(&out.stdout))
}

/// `busctl` prints `i 2`.
fn parse_client_count(s: &str) -> Option<u32> {
    let mut it = s.split_whitespace();
    (it.next()? == "i").then_some(())?;
    it.next()?.parse::<i64>().ok().map(|n| n.max(0) as u32)
}

/// True when the computer has a battery and no mains power. Batteries of devices (wireless
/// mice, gamepads: `scope` = `Device`) are not the computer's.
pub fn on_battery() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return false };
    let (mut battery, mut mains) = (false, false);
    for e in dir.flatten() {
        let read = |f: &str| std::fs::read_to_string(e.path().join(f)).unwrap_or_default().trim().to_string();
        match read("type").as_str() {
            "Battery" if read("scope") != "Device" => battery = true,
            "Mains" | "USB" if read("online") == "1" => mains = true,
            _ => {}
        }
    }
    battery && !mains
}

/// X servers of xwayland-satellite (X11 programs under niri, or under GNOME in some setups):
/// their windows are not on the wallpaper's X server. Their numbers, as `:12`.
pub fn satellite_displays() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/proc") else { return out };
    for e in dir.flatten() {
        let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        if !comm.trim().starts_with("xwayland-satel") {
            continue;
        }
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        if let Some(d) = cmd.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok()).find(|a| a.starts_with(':')) {
            out.push(d.to_string());
        }
    }
    out
}

/// A screen, in the coordinates of the X server the wallpaper runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w as i32 && y < self.y + self.h as i32
    }
}

/// What the X11 windows show, per screen.
#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    pub fullscreen: Vec<bool>,
    pub maximized: Vec<bool>,
    /// Another program's window has the focus.
    pub focus_elsewhere: bool,
    /// Fullscreen, maximized or focused windows, with their program's names.
    pub apps: Vec<SeenApp>,
}

#[derive(Debug, Default, PartialEq)]
pub struct SeenApp {
    /// Process name, executable and X11 class names, lower case.
    pub names: Vec<String>,
    pub screen: Option<usize>,
    pub fullscreen: bool,
    pub maximized: bool,
    pub focused: bool,
}

/// Names a process goes by: its `comm` (15 characters at most), executable and first
/// argument file names, lower case.
pub fn process_names(pid: u32) -> Vec<String> {
    let dir = format!("/proc/{pid}");
    let mut names = Vec::new();
    if let Ok(c) = std::fs::read_to_string(format!("{dir}/comm")) {
        names.push(c.trim().to_lowercase());
    }
    if let Ok(e) = std::fs::read_link(format!("{dir}/exe"))
        && let Some(n) = e.file_name() {
            names.push(n.to_string_lossy().to_lowercase());
        }
    if let Ok(cmd) = std::fs::read(format!("{dir}/cmdline"))
        && let Some(a) = cmd.split(|&b| b == 0).next().filter(|a| !a.is_empty()) {
            // Wine shows Windows paths (C:\\game\\game.exe).
            let a = String::from_utf8_lossy(a);
            if let Some(n) = a.rsplit(['/', '\\']).next() {
                names.push(n.to_lowercase());
            }
        }
    names.dedup();
    names
}

/// Whether a rule's program name is one of `names` (case ignored, `.exe` optional, `comm`
/// cut at 15 characters).
pub fn app_matches(executable: &str, names: &[String]) -> bool {
    let want = executable.trim().to_lowercase();
    let bare = want.strip_suffix(".exe").unwrap_or(&want);
    names.iter().any(|n| {
        let n = n.strip_suffix(".exe").unwrap_or(n);
        n == bare || (n.chars().count() == 15 && bare.starts_with(n))
    })
}

/// Every running process's names.
pub fn running_programs() -> Vec<Vec<String>> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).map(process_names).collect()
}

/// Reads X11 window states (EWMH).
pub struct X11Windows {
    conn: x11rb::rust_connection::RustConnection,
    root: u32,
    atoms: [u32; 11],
    /// A real X server (not Xwayland): every window of the desktop is an X11 window seen here.
    whole_desktop: bool,
}

const ACTIVE: usize = 0;
const CLIENTS: usize = 1;
const STATE: usize = 2;
const FULLSCREEN: usize = 3;
const MAX_V: usize = 4;
const MAX_H: usize = 5;
const HIDDEN: usize = 6;
const TYPE: usize = 7;
const DESKTOP: usize = 8;
const PID: usize = 9;
const CLASS: usize = 10;

impl X11Windows {
    /// The X server of `$DISPLAY`, or the given one (`:12`).
    pub fn connect(display: Option<&str>) -> Option<Self> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        let display = match display {
            Some(d) => d.to_string(),
            None => std::env::var("DISPLAY").ok()?,
        };
        let (conn, screen) = x11rb::connect(Some(&display)).ok().or_else(|| connect_abstract(&display))?;
        let root = conn.setup().roots.get(screen)?.root;
        let names = [
            "_NET_ACTIVE_WINDOW",
            "_NET_CLIENT_LIST",
            "_NET_WM_STATE",
            "_NET_WM_STATE_FULLSCREEN",
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_MAXIMIZED_HORZ",
            "_NET_WM_STATE_HIDDEN",
            "_NET_WM_WINDOW_TYPE",
            "_NET_WM_WINDOW_TYPE_DESKTOP",
            "_NET_WM_PID",
            "WM_CLASS",
        ];
        let mut atoms = [0; 11];
        for (a, n) in atoms.iter_mut().zip(names) {
            *a = conn.intern_atom(false, n.as_bytes()).ok()?.reply().ok()?.atom;
        }
        // Xwayland announces itself with its XWAYLAND extension; without it, the server is the
        // desktop's own X server (Openbox, i3, Xfce…), where games are X11 windows like the rest.
        let whole_desktop = {
            use x11rb::connection::RequestConnection;
            conn.extension_information("XWAYLAND").is_ok_and(|e| e.is_none())
        };
        Some(Self { conn, root, atoms, whole_desktop })
    }

    /// True on a real X server (not Xwayland): every window of the desktop, games included,
    /// is seen by [`Self::check`], so whether a game shows is known without GameMode.
    pub fn sees_whole_desktop(&self) -> bool {
        self.whole_desktop
    }

    /// The X server turned its screens off (DPMS standby, suspend or off): how Openbox, i3 or
    /// Xfce put them to sleep, where GNOME's own setting is not there to say it. None when the
    /// server has no DPMS.
    pub fn screens_asleep(&self) -> Option<bool> {
        use x11rb::protocol::dpms::{ConnectionExt as _, DPMSMode};
        let info = self.conn.dpms_info().ok()?.reply().ok()?;
        Some(dpms_asleep(info.state, info.power_level == DPMSMode::ON))
    }

    /// A window's program names: its process (`_NET_WM_PID`) and its X11 class.
    fn names(&self, window: u32) -> Vec<String> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        let get = |prop: usize, ty: AtomEnum| self.conn.get_property(false, window, self.atoms[prop], ty, 0, 256).ok().and_then(|c| c.reply().ok());
        let mut names = get(PID, AtomEnum::CARDINAL).and_then(|r| r.value32().and_then(|mut v| v.next())).map(process_names).unwrap_or_default();
        if let Some(c) = get(CLASS, AtomEnum::STRING) {
            names.extend(c.value.split(|&b| b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).to_lowercase()));
        }
        names
    }

    fn atoms_of(&self, window: u32, prop: usize) -> Vec<u32> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        self.conn
            .get_property(false, window, self.atoms[prop], AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    /// Which screens show a fullscreen or maximized window. With no screens given, the whole
    /// X screen counts as one. None when the X server went away.
    pub fn check(&self, screens: &[Rect]) -> Option<Seen> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        let n = screens.len().max(1);
        let mut seen = Seen { fullscreen: vec![false; n], maximized: vec![false; n], ..Default::default() };
        let listed: Option<Vec<u32>> = self.conn.get_property(false, self.root, self.atoms[CLIENTS], AtomEnum::WINDOW, 0, 1024).ok()?.reply().ok()?.value32().map(Iterator::collect);
        // Without a window manager list (xwayland-satellite), the visible top-level windows.
        let windows = match listed.clone() {
            Some(w) => w,
            None => {
                use x11rb::protocol::xproto::MapState;
                let tree = self.conn.query_tree(self.root).ok()?.reply().ok()?;
                tree.children.into_iter().filter(|&w| self.conn.get_window_attributes(w).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE)).collect()
            }
        };
        for w in windows {
            // Windows may close while being read: then they are skipped.
            if self.atoms_of(w, TYPE).contains(&self.atoms[DESKTOP]) {
                continue;
            }
            let states = self.atoms_of(w, STATE);
            if states.contains(&self.atoms[HIDDEN]) {
                continue;
            }
            let full = states.contains(&self.atoms[FULLSCREEN]);
            let max = states.contains(&self.atoms[MAX_V]) && states.contains(&self.atoms[MAX_H]);
            if !full && !max {
                continue;
            }
            let Some(g) = self.conn.get_geometry(w).ok().and_then(|c| c.reply().ok()) else { continue };
            let Some(t) = self.conn.translate_coordinates(w, self.root, 0, 0).ok().and_then(|c| c.reply().ok()) else { continue };
            let (cx, cy) = (t.dst_x as i32 + g.width as i32 / 2, t.dst_y as i32 + g.height as i32 / 2);
            if std::env::var_os("WALLORA_DEBUG_WINDOWS").is_some() {
                eprintln!("window {w:#x}: {}×{} at ({}, {}), fullscreen {full}, maximized {max}", g.width, g.height, t.dst_x, t.dst_y);
            }
            let i = if screens.is_empty() { Some(0) } else { screens.iter().position(|s| s.contains(cx, cy)) };
            if let Some(i) = i {
                seen.fullscreen[i] |= full;
                seen.maximized[i] |= max;
            }
            seen.apps.push(SeenApp { names: self.names(w), screen: i, fullscreen: full, maximized: max, focused: false });
        }
        let active = self.conn.get_property(false, self.root, self.atoms[ACTIVE], AtomEnum::WINDOW, 0, 1).ok()?.reply().ok()?;
        // Under GNOME the active window may be mutter's own (a Wayland window has the focus):
        // only listed program windows count.
        if let Some(w) = active.value32().and_then(|mut v| v.next()).filter(|&w| w != 0) {
            let listed_here = listed.as_ref().is_none_or(|l| l.contains(&w));
            seen.focus_elsewhere = listed_here && !self.atoms_of(w, TYPE).contains(&self.atoms[DESKTOP]);
            if seen.focus_elsewhere {
                seen.apps.push(SeenApp { names: self.names(w), focused: true, ..Default::default() });
            }
        }
        Some(seen)
    }
}

/// Xwayland under GNOME (inside a container) may listen only on the Linux abstract socket
/// `@/tmp/.X11-unix/X<n>`, which x11rb does not try by itself.
#[cfg(target_os = "linux")]
pub(crate) fn connect_abstract(display: &str) -> Option<(x11rb::rust_connection::RustConnection, usize)> {
    use std::os::linux::net::SocketAddrExt;
    use x11rb::rust_connection::{DefaultStream, RustConnection};
    let rest = display.strip_prefix(':')?;
    let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
    let number: u16 = number.parse().ok()?;
    let screen: usize = screen.parse().ok()?;
    let addr = std::os::unix::net::SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}")).ok()?;
    let stream = std::os::unix::net::UnixStream::connect_addr(&addr).ok()?;
    let (stream, (family, address)) = DefaultStream::from_unix_stream(stream).ok()?;
    let (name, data) = x11rb::reexports::x11rb_protocol::xauth::get_auth(family, &address, number).ok().flatten().unwrap_or_default();
    Some((RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data).ok()?, screen))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn connect_abstract(_display: &str) -> Option<(x11rb::rust_connection::RustConnection, usize)> {
    None
}

/// Applies the playback rules; `paused(screen)` says whether a screen should stop drawing.
pub struct Playback {
    paused: Arc<Mutex<Vec<bool>>>,
    any: Arc<AtomicBool>,
    game: Arc<AtomicBool>,
}

/// Frames per second of the screens a fullscreen window (a game) leaves visible: they
/// keep moving, and the game gets the rest of the GPU (a wallpaper at 60 i/s on the other
/// screen took about 70 % of it and made osu! stutter).
pub const GAME_FPS: f32 = 30.0;

/// DPMS turned on (`enabled`) and the screens not at full power: they are off, nobody sees
/// the wallpaper.
fn dpms_asleep(enabled: bool, powered_on: bool) -> bool {
    enabled && !powered_on
}

/// The file whose presence pauses every wallpaper (Wallora's « pause » shortcut), next to the
/// settings: the app writes it, the players read it.
pub fn user_pause_path() -> Option<std::path::PathBuf> {
    Settings::path().map(|p| p.with_file_name("paused"))
}

/// Whether the user paused the wallpapers.
pub fn user_paused() -> bool {
    user_pause_path().is_some_and(|p| p.exists())
}

/// Pauses the wallpapers (`true`) or plays them again.
pub fn set_user_paused(paused: bool) -> std::io::Result<()> {
    let path = user_pause_path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config folder"))?;
    if paused {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::write(&path, b"")
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}


#[cfg(test)]
mod dpms_tests {
    use super::dpms_asleep;

    #[test]
    fn only_screens_turned_off_by_dpms_are_asleep() {
        assert!(!dpms_asleep(true, true), "DPMS on, screens on: awake");
        assert!(dpms_asleep(true, false), "DPMS on, screens in standby, suspend or off: asleep");
        assert!(!dpms_asleep(false, true), "DPMS off: the screens never sleep through it");
    }
}

/// The frame rate while a game shows: at most [`GAME_FPS`], never more than asked.
pub fn game_rate(max_fps: f32, game_shown: bool) -> f32 {
    if game_shown { max_fps.min(GAME_FPS) } else { max_fps }
}

/// Paused screens for the rules that apply now. `here`: the screen the reason is on (None:
/// unknown or all of them).
/// The pause reasons of one X11 check. `screens_empty`: the check covers the whole X screen as
/// one (then a reason applies to every screen). The lists hold one entry per X11 screen, which
/// can be fewer than the player's screens under GNOME: only what was read is looked at.
fn x11_reasons(seen: &Seen, screens_empty: bool, fullscreen: Action, maximized: Action) -> Vec<(Option<usize>, Action, String)> {
    let mut reasons = Vec::new();
    for (i, &full) in seen.fullscreen.iter().enumerate() {
        let here = if screens_empty { None } else { Some(i) };
        if full {
            reasons.push((here, fullscreen, format!("fullscreen window on screen {}", i + 1)));
        } else if seen.maximized.get(i).copied().unwrap_or(false) {
            reasons.push((here, maximized, format!("maximized window on screen {}", i + 1)));
        }
    }
    reasons
}

/// Whether a window of the desktop hides the wallpaper of a screen the player draws. A
/// window on a screen without wallpaper (one plugged in since the player started) hides
/// nothing: it must not pause the screens that still show one.
fn hides_wallpaper(on_top: bool, overview: bool, screen: Option<usize>) -> bool {
    on_top && !overview && screen.is_some()
}

fn decide(n: usize, reasons: &[(Option<usize>, Action)]) -> Vec<bool> {
    let mut paused = vec![false; n];
    for &(here, action) in reasons {
        match (action, here) {
            (Action::Pause, Some(i)) if i < n => paused[i] = true,
            (Action::Pause | Action::PauseAll | Action::Stop, _) => paused.iter_mut().for_each(|p| *p = true),
            _ => {}
        }
    }
    paused
}

impl Playback {
    /// `screens`: the wallpaper's screens, in the X server's coordinates (empty: one screen).
    /// `connectors`: under GNOME with the Wallora extension, the screens by connector name;
    /// the extension then reports every window (Wayland ones too) instead of X11.
    pub fn start(settings: Settings, screens: Vec<Rect>, connectors: Vec<String>) -> Self {
        Self::start_with(settings, screens, connectors, None)
    }

    /// Under niri: the windows are read from niri's IPC socket; `connectors` are the screens by
    /// output name (DP-1…), in the order the player draws them.
    pub fn start_niri(settings: Settings, connectors: Vec<String>, socket: String) -> Self {
        Self::start_with(settings, Vec::new(), connectors, Some(socket))
    }

    fn start_with(settings: Settings, screens: Vec<Rect>, connectors: Vec<String>, niri_socket: Option<String>) -> Self {
        let n = screens.len().max(connectors.len()).max(1);
        let paused = Arc::new(Mutex::new(vec![false; n]));
        let any = Arc::new(AtomicBool::new(false));
        let game = Arc::new(AtomicBool::new(false));
        let (out, out_any, out_game) = (paused.clone(), any.clone(), game.clone());
        std::thread::spawn(move || {
            let mut x11 = X11Windows::connect(None);
            let mut satellites: Vec<(String, Option<X11Windows>)> = Vec::new();
            let mut tick = 0u32;
            let bus = if niri_socket.is_some() { None } else { gnome::bus() };
            // Where games of unknown screen are: the user's choice, else GNOME's main screen.
            let mut gnome_screens = bus.as_deref().and_then(gnome::screens).unwrap_or_default();
            let game_screen = settings.game_screen.filter(|&i| i < n).or_else(|| {
                if !connectors.is_empty() {
                    let main = gnome_screens.iter().find(|s| s.primary)?;
                    return connectors.iter().position(|c| *c == main.connector);
                }
                screens.iter().position(|r| gnome::screen_of(&gnome_screens, (r.x, r.y), (r.w, r.h)).is_some_and(|s| s.primary))
            });
            let mut told_extension = None;
            if let Some(i) = game_screen.filter(|_| n > 1) {
                println!("games are taken to be on screen {}", i + 1);
            }
            let mut last_why = String::new();
            loop {
                // The player let this Playback go (its screens changed and it made another):
                // this thread ends with it.
                if Arc::strong_count(&out) == 1 {
                    break;
                }
                let mut reasons: Vec<(Option<usize>, Action, String)> = Vec::new();
                let mut seen_apps: Vec<(SeenApp, bool)> = Vec::new();
                // GNOME with the Wallora extension, or niri: every window, on its screen.
                let shell = match &niri_socket {
                    _ if connectors.is_empty() => None,
                    Some(socket) => niri::state(socket),
                    None => bus.as_deref().and_then(|b| gnome::shell_windows(b, &mut gnome_screens)),
                };
                // GameMode only says a game runs, not whether it shows: used only when the windows
                // themselves cannot be seen. With the extension, niri, or a real X server (Openbox,
                // i3…: every window is an X11 window), a game minimized or left with Alt+Tab no
                // longer keeps the wallpaper paused; a fullscreen game still does, by its window.
                let windows_seen = shell.is_some() || x11.as_ref().is_some_and(X11Windows::sees_whole_desktop);
                let game_running = gamemode_clients().is_some_and(|c| c > 0);
                if !windows_seen && game_running {
                    reasons.push((game_screen, settings.fullscreen, "game (GameMode)".into()));
                }
                // A fullscreen window shown somewhere (set below, from the windows themselves).
                let mut fullscreen_shown = false;
                if told_extension != Some(shell.is_some()) && !connectors.is_empty() {
                    let (seen, blind) = if niri_socket.is_some() {
                        ("windows seen through niri", "niri not answering: GameMode and X11 windows only")
                    } else {
                        ("windows seen through the Wallora GNOME extension", "Wallora GNOME extension not answering: X11 windows only")
                    };
                    println!("{}", if shell.is_some() { seen } else { blind });
                    told_extension = Some(shell.is_some());
                }
                if let Some(state) = &shell {
                    for w in &state.windows {
                        let i = w.connector.as_ref().and_then(|c| connectors.iter().position(|x| x == c));
                        // The wallpaper can show unless the window on top of its screen covers it:
                        // windows under another one and the overview (wallpaper behind every
                        // window) never pause it.
                        let covers = hides_wallpaper(w.on_top, state.overview, i);
                        if covers && w.fullscreen {
                            fullscreen_shown = true;
                            reasons.push((i, settings.fullscreen, format!("fullscreen window on screen {}", i.map_or(0, |i| i + 1))));
                        } else if covers && w.maximized {
                            let action = if niri_socket.is_some() { settings.maximized } else { settings.gnome_maximized };
                            reasons.push((i, action, format!("maximized window on screen {}", i.map_or(0, |i| i + 1))));
                        }
                        if w.focused {
                            reasons.push((None, settings.focus, "another window focused".into()));
                        }
                        let mut names = process_names(w.pid);
                        names.extend(w.names.iter().cloned());
                        seen_apps.push((SeenApp { names, screen: i, fullscreen: w.fullscreen, maximized: w.maximized, focused: w.focused }, true));
                    }
                }
                match x11.as_ref().filter(|_| shell.is_none()).map(|x| x.check(&screens)) {
                    Some(Some(mut seen)) => {
                        fullscreen_shown |= seen.fullscreen.iter().any(|&f| f);
                        seen_apps.extend(seen.apps.drain(..).map(|a| (a, true)));
                        reasons.extend(x11_reasons(&seen, screens.is_empty(), settings.fullscreen, settings.maximized));
                        if seen.focus_elsewhere {
                            reasons.push((None, settings.focus, "another window focused".into()));
                        }
                    }
                    Some(None) => x11 = None,
                    None => {}
                }
                // Satellites come and go with the session: looked up again every 30 s.
                if tick.is_multiple_of(30) {
                    let now = satellite_displays();
                    satellites.retain(|(d, _)| now.contains(d));
                    for d in now {
                        if !satellites.iter().any(|(e, _)| *e == d) {
                            let c = X11Windows::connect(Some(&d));
                            satellites.push((d, c));
                        }
                    }
                }
                tick = tick.wrapping_add(1);
                for (d, conn) in satellites.iter_mut().filter(|_| shell.is_none()) {
                    let Some(c) = conn.as_ref() else { continue };
                    // xwayland-satellite does not move its windows where they show (a fullscreen
                    // window stays at its own size at 0,0): their screen is unknown, so the game
                    // screen is used (else every screen).
                    let checked = c.check(&[]).map(|mut s| {
                        seen_apps.extend(s.apps.drain(..).map(|a| (a, false)));
                        s
                    });
                    match checked {
                        Some(seen) if seen.fullscreen[0] => reasons.push((game_screen, settings.fullscreen, format!("fullscreen X11 window ({d})"))),
                        Some(seen) if seen.maximized[0] => reasons.push((game_screen, settings.maximized, format!("maximized X11 window ({d})"))),
                        Some(_) => {}
                        None => *conn = None,
                    }
                }
                // Wallpaper Engine's per-application rules.
                if !settings.apprules.is_empty() {
                    let running = if settings.apprules.iter().any(|r| r.condition == Condition::Running) { running_programs() } else { Vec::new() };
                    for rule in &settings.apprules {
                        let exe = &rule.executable;
                        match rule.condition {
                            // Wallpaper Engine pauses every screen for "running"; Wallora pauses
                            // the game screen when it knows it, so the other screens keep playing.
                            Condition::Running => {
                                if running.iter().any(|n| app_matches(exe, n)) {
                                    reasons.push((game_screen, rule.action, format!("{exe} running")));
                                }
                            }
                            Condition::Focused | Condition::Maximized | Condition::Fullscreen => {
                                for (app, on_wallpaper_server) in seen_apps.iter() {
                                    let hit = match rule.condition {
                                        Condition::Focused => app.focused,
                                        Condition::Maximized => app.maximized,
                                        _ => app.fullscreen,
                                    };
                                    if hit && app_matches(exe, &app.names) {
                                        let here = if *on_wallpaper_server { app.screen } else { game_screen };
                                        reasons.push((here, rule.action, format!("{exe} {:?}", rule.condition).to_lowercase()));
                                    }
                                }
                            }
                            // Needs the sound server's streams: not read yet.
                            Condition::PlayingAudio => {}
                        }
                    }
                }
                // GNOME says it; elsewhere the X server's DPMS does (the wallpaper kept drawing
                // with the screens off under Openbox: fans running in an empty room).
                let asleep = bus.as_deref().and_then(gnome::screens_asleep).or_else(|| x11.as_ref().and_then(X11Windows::screens_asleep));
                if asleep == Some(true) {
                    reasons.push((None, settings.sleep, "screens asleep".into()));
                }
                if on_battery() {
                    reasons.push((None, settings.battery, "on battery".into()));
                }
                // Wallora's « pause » shortcut: every screen, until it is pressed again.
                if user_paused() {
                    reasons.push((None, Action::Pause, "paused by the user".into()));
                }
                let now = decide(n, &reasons.iter().map(|(h, a, _)| (*h, *a)).collect::<Vec<_>>());
                let why = reasons.iter().filter(|r| !matches!(r.1, Action::Run | Action::Mute)).map(|r| r.2.as_str()).collect::<Vec<_>>().join(", ");
                if why != last_why {
                    let screens_paused: Vec<String> = now.iter().enumerate().filter(|p| *p.1).map(|p| (p.0 + 1).to_string()).collect();
                    if screens_paused.is_empty() {
                        println!("wallpaper playing");
                    } else {
                        println!("paused on screen {} ({why})", screens_paused.join(", "));
                    }
                    last_why = why;
                }
                // A fullscreen window shows (a game, with or without GameMode, or a video): the
                // screens it leaves visible slow down instead of stopping. Minimized or left with
                // Alt+Tab, it no longer shows. Without the windows, GameMode alone says it.
                let game_shown = if windows_seen { fullscreen_shown } else { game_running };
                if out_game.swap(game_shown, Ordering::Relaxed) != game_shown {
                    if game_shown {
                        println!("fullscreen window shown: other screens at {GAME_FPS} fps at most");
                    } else {
                        println!("no fullscreen window shown: full frame rate");
                    }
                }
                out_any.store(now.iter().any(|&p| p), Ordering::Relaxed);
                *out.lock().unwrap() = now;
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Self { paused, any, game }
    }

    /// A game shows fullscreen: the screens still drawn run at [`game_rate`].
    pub fn game_shown(&self) -> bool {
        self.game.load(Ordering::Relaxed)
    }

    pub fn paused(&self, screen: usize) -> bool {
        self.paused.lock().unwrap().get(screen).copied().unwrap_or(false)
    }

    /// Every screen paused.
    pub fn all_paused(&self) -> bool {
        self.any.load(Ordering::Relaxed) && self.paused.lock().unwrap().iter().all(|&p| p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_pause_the_right_screens() {
        assert_eq!(decide(2, &[(Some(1), Action::Pause)]), [false, true]);
        assert_eq!(decide(2, &[(Some(1), Action::PauseAll)]), [true, true]);
        assert_eq!(decide(2, &[(None, Action::Pause)]), [true, true]);
        assert_eq!(decide(2, &[(Some(0), Action::Run), (None, Action::Mute)]), [false, false]);
    }

    #[test]
    fn x11_reasons_never_index_past_the_screens_read() {
        // Under GNOME the X11 lists hold one entry (the whole X screen) while the player draws
        // two screens: the loop must not index a second one.
        let seen = Seen { fullscreen: vec![true], maximized: vec![false], ..Default::default() };
        let reasons = x11_reasons(&seen, true, Action::Pause, Action::Run);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].0, None);
        assert_eq!(decide(2, &[(None, Action::Pause)]), [true, true]);
    }

    #[test]
    fn a_window_on_a_screen_without_wallpaper_pauses_nothing() {
        // A screen plugged in since the player started shows no wallpaper: a window on it must
        // not pause the screens that still show one.
        assert!(!hides_wallpaper(true, false, None));
        assert!(hides_wallpaper(true, false, Some(0)));
        assert!(!hides_wallpaper(false, false, Some(0)));
        assert!(!hides_wallpaper(true, true, Some(0)));
    }

    #[test]
    fn program_names() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(app_matches("osu!", &n(&["osu!"])));
        assert!(app_matches("Game.exe", &n(&["game.exe"])));
        assert!(app_matches("game", &n(&["game.exe"])));
        assert!(app_matches("ffxiv_dx11.exe", &n(&["ffxiv_dx11.exe"])));
        assert!(app_matches("averyveryverylongname", &n(&["averyveryverylo"])));
        assert!(!app_matches("osu", &n(&["osu!"])));
        assert!(process_names(std::process::id()).iter().any(|s| !s.is_empty()));
    }

    #[test]
    fn reads_busctl_output() {
        assert_eq!(parse_client_count("i 0\n"), Some(0));
        assert_eq!(parse_client_count("i 2"), Some(2));
        assert_eq!(parse_client_count("Failed to get property"), None);
    }
}

#[cfg(test)]
mod game_rate_tests {
    use super::{GAME_FPS, game_rate};

    #[test]
    fn slower_only_while_a_game_shows() {
        assert_eq!(game_rate(60.0, false), 60.0);
        assert_eq!(game_rate(240.0, false), 240.0);
        assert_eq!(game_rate(60.0, true), GAME_FPS);
        assert_eq!(game_rate(240.0, true), GAME_FPS);
        // Never faster than asked.
        assert_eq!(game_rate(24.0, true), 24.0);
    }
}
