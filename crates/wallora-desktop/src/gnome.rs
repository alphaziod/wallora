//! GNOME's own view of the screens, read from mutter on the session bus (`busctl`).
//!
//! Under GNOME with fractional scaling, Xwayland shows X11 programs the screens at a whole
//! scale (a 2560×1440 screen at 125 % appears 4096×2304). Mutter gives the real pixels, so the
//! wallpaper is drawn at the screen's true size and only stretched at the very end.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// GNOME Shell's process. The session bus knows which process owns `org.gnome.Shell`, and that
/// is exact; `/proc` only lists shells in an arbitrary order, where a test bench or a nested
/// session can be picked instead of the session's own.
pub fn shell_pid() -> Option<u32> {
    if let Some(pid) = shell_pid_on_bus(std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref()) {
        return Some(pid);
    }
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        (std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim() == "gnome-shell").then_some(pid)
    })
}

/// The bus name the Wallora extension owns.
const EXTENSION_NAME: &str = "org.wallora.Shell";

/// The bus name GNOME Shell owns on the session bus.
const SHELL_NAME: &str = "org.gnome.Shell";

/// The process that owns `org.gnome.Shell` on a session bus.
fn shell_pid_on_bus(bus: Option<&str>) -> Option<u32> {
    owner_pid(bus?, SHELL_NAME)
}

/// The unique bus name of the connection that owns `name` on `bus`.
fn name_owner(bus: &str, name: &str) -> Option<String> {
    let v = busctl(bus, &["call", "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner", "s", name])?;
    Some(v["data"].get(0)?.as_str()?.to_string())
}

/// The process that owns `name` on `bus`, as the bus itself reports it: a well-known name
/// and a unique one are both taken, and the pid is the one of the bus's own namespace, so
/// the owners of two names of the same bus can be compared.
fn owner_pid(bus: &str, name: &str) -> Option<u32> {
    let answer = busctl(bus, &["call", "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", "s", name])?;
    answer["data"].get(0)?.as_u64().and_then(|p| u32::try_from(p).ok())
}

/// Whether the extension's name is held by the shell: both names must belong to the same
/// process, for the extension lives inside GNOME Shell.
fn held_by_shell(shell: Option<u32>, owner: Option<u32>) -> bool {
    matches!((shell, owner), (Some(shell), Some(owner)) if shell == owner)
}

/// Whether an answer read between two readings of who holds the names may be believed: the
/// extension's name must be held by the shell's process, and by the same one, before and
/// after. An answer read while the name changed hands is forged.
fn answer_is_trusted(before: (Option<u32>, Option<u32>), after: (Option<u32>, Option<u32>)) -> bool {
    held_by_shell(before.0, before.1) && before == after
}

/// The extension's `GetState` answer on `bus`, read between two readings of who holds
/// its name. The extension lives inside GNOME Shell, so the shell's process must hold the
/// name before and after the answer comes: an answer read while the name changed hands (the
/// shell gave it up, another process took it) would be forged, and is thrown away.
fn trusted_state(bus: &str) -> Option<Value> {
    let holders = || (owner_pid(bus, SHELL_NAME), owner_pid(bus, EXTENSION_NAME));
    let before = holders();
    if !answer_is_trusted(before, before) {
        return None;
    }
    let v = busctl(bus, &["call", "org.wallora.Shell", "/org/wallora/Shell", "org.wallora.Shell", "GetState"])?;
    answer_is_trusted(before, holders()).then_some(v)
}

/// Paints the shell's interface with `color` (`#rrggbb`; empty gives GNOME's own accent back)
/// through the extension. Only when the extension's name is the shell's own, and only for an
/// extension that says it can (an older one, kept until the next login, cannot).
pub fn set_shell_accent(bus: &str, color: &str) -> bool {
    let valid = color.is_empty() || (color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_hexdigit()));
    if !valid || !shell_state(bus).is_some_and(|s| s["accent"] == Value::Bool(true)) {
        return false;
    }
    Command::new("busctl")
        .arg(format!("--address={bus}"))
        .args(["call", "org.wallora.Shell", "/org/wallora/Shell", "org.wallora.Shell", "SetAccent", "s", color])
        .status()
        .is_ok_and(|s| s.success())
}

/// The extension's state, as the shell's own: none when it is not the shell's.
fn shell_state(bus: &str) -> Option<Value> {
    let v = trusted_state(bus)?;
    serde_json::from_str(v["data"].get(0)?.as_str()?).ok()
}

/// Whether the extension's name on `bus` is held by another process than the shell: it took
/// the name first and would forge the state and the pointer.
fn impostor_holds(bus: &str) -> bool {
    match (owner_pid(bus, SHELL_NAME), owner_pid(bus, EXTENSION_NAME)) {
        (Some(shell), Some(owner)) => shell != owner,
        // No shell on this bus: the name belongs to somebody else.
        (None, Some(_)) => true,
        // No owner: the extension is not loaded (it may load later).
        (_, None) => false,
    }
}

/// The unique bus name of the connection that holds the extension's name, when that
/// connection is GNOME Shell: only the signals it sends are the extension's own.
fn trusted_owner(bus: &str) -> Option<String> {
    let owner = name_owner(bus, EXTENSION_NAME)?;
    held_by_shell(owner_pid(bus, SHELL_NAME), owner_pid(bus, &owner)).then_some(owner)
}

/// Seconds since GNOME Shell started (its `/proc/<pid>/stat` start time against the system
/// clock), so the launcher can tell a shell that is still starting from one where the
/// extension is simply absent.
pub fn shell_age() -> Option<f64> {
    let pid = shell_pid()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let uptime: f64 = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
    age_from_stat(&stat, uptime)
}

/// Shell start age from a `/proc/<pid>/stat` line and the system uptime: field 22
/// (`starttime`, in clock ticks since boot) sits after `comm`, which may contain spaces.
fn age_from_stat(stat: &str, uptime: f64) -> Option<f64> {
    const TICKS_PER_SECOND: f64 = 100.0; // USER_HZ, the value Linux reports for `sysconf(_SC_CLK_TCK)`.
    let after_comm = stat.rsplit_once(')')?.1;
    let start_ticks: f64 = after_comm.split_whitespace().nth(19)?.parse().ok()?;
    Some(uptime - start_ticks / TICKS_PER_SECOND)
}

/// GNOME Shell's file system root: `/proc/<pid>/root` when it runs in a container, else `/`.
pub fn shell_root() -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let Some(pid) = shell_pid() else { return PathBuf::from("/") };
    let inside = PathBuf::from(format!("/proc/{pid}/root"));
    match (std::fs::metadata(&inside), std::fs::metadata("/")) {
        (Ok(a), Ok(b)) if (a.dev(), a.ino()) != (b.dev(), b.ino()) => inside,
        _ => PathBuf::from("/"),
    }
}

/// The session bus GNOME Shell runs on, also when GNOME runs in a container: then the bus
/// socket is reached through `/proc/<pid>/root`. `WALLORA_GNOME_BUS` overrides it.
pub fn bus() -> Option<String> {
    if let Ok(a) = std::env::var("WALLORA_GNOME_BUS") {
        return Some(a);
    }
    let pid = shell_pid()?;
    let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let addr = env.split(|&b| b == 0).find_map(|v| v.strip_prefix(b"DBUS_SESSION_BUS_ADDRESS="))?;
    let addr = String::from_utf8_lossy(addr);
    let path = addr.split(',').find_map(|p| p.strip_prefix("unix:path="))?;
    let inside = format!("/proc/{pid}/root{path}");
    let path = if Path::new(&inside).exists() { inside } else { path.to_string() };
    Some(format!("unix:path={path}"))
}

/// One variable of GNOME Shell's environment.
pub fn shell_env(name: &str) -> Option<String> {
    let env = std::fs::read(format!("/proc/{}/environ", shell_pid()?)).ok()?;
    let key = format!("{name}=");
    env.split(|&b| b == 0)
        .find_map(|v| v.strip_prefix(key.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
}

/// GNOME Shell's own home folder, as the shell sees it: the still of the wallpaper is
/// written there, so the shell's user can read it.
pub fn shell_home() -> Option<PathBuf> {
    shell_env("HOME").map(PathBuf::from)
}

/// GNOME Shell's runtime folder (`XDG_RUNTIME_DIR`), reached from here (through
/// `/proc/<pid>/root` when GNOME runs in a container).
pub fn runtime_dir() -> Option<PathBuf> {
    let rt = shell_env("XDG_RUNTIME_DIR").or_else(|| std::env::var("XDG_RUNTIME_DIR").ok())?;
    Some(shell_root().join(rt.trim_start_matches('/')))
}

/// GNOME's Wayland socket, as a path a client here can connect to.
pub fn wayland_socket() -> Option<PathBuf> {
    let dir = runtime_dir()?;
    let named = shell_env("WAYLAND_DISPLAY").map(|n| dir.join(n));
    named.into_iter().chain((0..10).map(|i| dir.join(format!("wayland-{i}")))).find(|p| p.exists())
}

/// GNOME's Xwayland display and its authorisation file, for the X11 fallback.
pub fn xwayland() -> Option<(String, PathBuf)> {
    let dir = runtime_dir()?;
    let auth = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".mutter-Xwaylandauth."))
    })?;
    Some((shell_env("DISPLAY").unwrap_or_else(|| ":0".into()), auth))
}

/// Whether the Wallora extension running hands the desktop from one Wallora window to the
/// next (newer versions): then a new wallpaper can start before the old one stops.
pub fn extension_relays(bus: &str) -> bool {
    // The state of another process than the shell would be forged: a false `relay` makes
    // two systemd units draw the same wallpaper.
    shell_state(bus).is_some_and(|s| s["relay"].as_bool() == Some(true))
}

const BACKGROUND: &str = "org.gnome.desktop.background";

/// GNOME's desktop picture settings: picture-uri, picture-uri-dark, picture-options.
#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    pub uri: String,
    pub uri_dark: String,
    pub options: String,
}

fn gsettings(root: &Path, bus: Option<&str>) -> Command {
    let mut c = Command::new("gsettings");
    c.env("GSETTINGS_SCHEMA_DIR", root.join("usr/share/glib-2.0/schemas")).env("GSETTINGS_BACKEND", "dconf");
    if let Some(home) = std::env::var_os("HOME") {
        // Reading goes through GNOME's own settings file, writing through its bus.
        c.env("XDG_CONFIG_HOME", root.join(Path::new(&home).strip_prefix("/").unwrap_or(Path::new(&home))).join(".config"));
    }
    // The shell's own settings database: a session may keep its settings apart
    // (`DCONF_PROFILE`), and a program started outside it would read another one.
    if let Some(profile) = shell_env("DCONF_PROFILE").filter(|p| p.starts_with('/')) {
        let inside = root.join(profile.trim_start_matches('/'));
        if inside.is_file() {
            c.env("DCONF_PROFILE", inside);
        }
    }
    if let Some(b) = bus {
        c.env("DBUS_SESSION_BUS_ADDRESS", b);
    }
    c
}

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM_KEY: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const CUSTOM_DIR: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";
/// The custom shortcuts Wallora writes are named after it: the others are the user's own.
const OWN_PREFIX: &str = "wallora-";

/// One of Wallora's shortcuts as GNOME keeps it: its short name (letters, digits, dashes),
/// what GNOME's settings call it, the command and the keys (`<Super><Alt>r`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomShortcut {
    pub slug: String,
    pub name: String,
    pub command: String,
    pub binding: String,
}

/// A GVariant string array as `gsettings get` prints it (`['/a/', '/b/']`, `@as []`).
fn parse_string_array(text: &str) -> Option<Vec<String>> {
    let text = text.trim().trim_start_matches("@as").trim();
    let inner = text.strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
        let Some(quote) = chars.next() else { return Some(out) };
        if quote != '\'' && quote != '"' {
            return None;
        }
        let mut item = String::new();
        loop {
            match chars.next()? {
                '\\' => item.push(chars.next()?),
                c if c == quote => break,
                c => item.push(c),
            }
        }
        out.push(item);
    }
}

/// A text as a GVariant string.
fn gvariant_string(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if c == '\'' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// The list of GNOME's custom shortcuts as it will be: the user's own kept as they are and
/// in their order, then Wallora's (`slugs`).
fn custom_list(now: &[String], slugs: &[String]) -> Vec<String> {
    let own = |p: &String| p.strip_prefix(CUSTOM_DIR).is_some_and(|rest| rest.starts_with(OWN_PREFIX));
    now.iter().filter(|p| !own(p)).cloned().chain(slugs.iter().map(|s| format!("{CUSTOM_DIR}{s}/"))).collect()
}

/// Gives GNOME Wallora's shortcuts: `shortcuts` are written as custom shortcuts, Wallora's
/// former ones that are not there any more are taken out, and the user's own are left alone.
/// GNOME uses them at once. Says what went wrong.
pub fn set_custom_shortcuts(root: &Path, bus: &str, shortcuts: &[CustomShortcut]) -> Result<(), String> {
    let out = gsettings(root, None).args(["get", MEDIA_KEYS, "custom-keybindings"]).output().map_err(|e| format!("gsettings: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let now = parse_string_array(&String::from_utf8_lossy(&out.stdout)).ok_or("custom-keybindings not read")?;
    let set = |args: &[&str]| -> Result<(), String> {
        let status = gsettings(root, Some(bus)).args(args).status().map_err(|e| format!("gsettings: {e}"))?;
        if status.success() { Ok(()) } else { Err(format!("gsettings {}", args.join(" "))) }
    };
    for s in shortcuts {
        if s.slug.is_empty() || !s.slug.starts_with(OWN_PREFIX) || !s.slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("invalid shortcut name {:?}", s.slug));
        }
        let schema = format!("{CUSTOM_KEY}:{CUSTOM_DIR}{}/", s.slug);
        set(&["set", &schema, "name", &gvariant_string(&s.name)])?;
        set(&["set", &schema, "command", &gvariant_string(&s.command)])?;
        set(&["set", &schema, "binding", &gvariant_string(&s.binding)])?;
    }
    let slugs: Vec<String> = shortcuts.iter().map(|s| s.slug.clone()).collect();
    let list = custom_list(&now, &slugs);
    let text = format!("[{}]", list.iter().map(|p| gvariant_string(p)).collect::<Vec<_>>().join(", "));
    set(&["set", MEDIA_KEYS, "custom-keybindings", &text])?;
    // Wallora's former shortcuts: their keys are emptied (a custom shortcut out of the list
    // does nothing, but its keys would come back if it ever were in it again).
    for old in now.iter().filter(|p| !list.contains(p)) {
        set(&["reset-recursively", &format!("{CUSTOM_KEY}:{old}")])?;
    }
    Ok(())
}

const INTERFACE: &str = "org.gnome.desktop.interface";

/// GNOME's accent colours (`accent-color`, GNOME 47 and later), with the colour each one is.
pub const ACCENTS: [(&str, [u8; 3]); 9] = [
    ("blue", [0x35, 0x84, 0xe4]),
    ("teal", [0x21, 0x90, 0xa4]),
    ("green", [0x3a, 0x94, 0x4a]),
    ("yellow", [0xc8, 0x88, 0x00]),
    ("orange", [0xed, 0x5b, 0x00]),
    ("red", [0xe6, 0x2d, 0x42]),
    ("pink", [0xd5, 0x61, 0x99]),
    ("purple", [0x91, 0x41, 0xac]),
    ("slate", [0x6f, 0x83, 0x96]),
];

/// A string setting of GNOME's interface (`org.gnome.desktop.interface`), as the shell reads it.
pub fn interface_string(root: &Path, key: &str) -> Option<String> {
    let out = gsettings(root, None).args(["get", INTERFACE, key]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().trim_matches('\'').to_string())
}

/// Sets a string setting of GNOME's interface, through the shell's settings service.
pub fn set_interface_string(root: &Path, bus: &str, key: &str, value: &str) -> bool {
    gsettings(root, Some(bus)).args(["set", INTERFACE, key, value]).status().is_ok_and(|s| s.success())
}

/// A setting of the shell itself (`org.gnome.shell`), as `gsettings get` prints it.
pub fn shell_setting(root: &Path, key: &str) -> Option<String> {
    let out = gsettings(root, None).args(["get", "org.gnome.shell", key]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Sets a setting of the shell itself, `value` in GVariant text form.
pub fn set_shell_setting(root: &Path, bus: &str, key: &str, value: &str) -> bool {
    gsettings(root, Some(bus)).args(["set", "org.gnome.shell", key, value]).status().is_ok_and(|s| s.success())
}

/// The accent colour GNOME uses now.
pub fn accent(root: &Path) -> Option<String> {
    let out = gsettings(root, None).args(["get", INTERFACE, "accent-color"]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().trim_matches('\'').to_string()).filter(|a| ACCENTS.iter().any(|(n, _)| n == a))
}

/// Sets GNOME's accent colour (one of `ACCENTS`).
pub fn set_accent(root: &Path, bus: &str, name: &str) -> bool {
    ACCENTS.iter().any(|(n, _)| *n == name) && gsettings(root, Some(bus)).args(["set", INTERFACE, "accent-color", name]).status().is_ok_and(|s| s.success())
}

/// The accent colour closest to `rgb` (0 to 1): by hue, and slate for a grey, a near-black
/// or a near-white colour, which have no hue to speak of.
pub fn nearest_accent([r, g, b]: [f32; 3]) -> &'static str {
    let hsv = |[r, g, b]: [f32; 3]| {
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let h = if d <= f32::EPSILON {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        (h, if max <= 0.0 { 0.0 } else { d / max }, max)
    };
    let (h, s, v) = hsv([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
    if s < 0.3 || v < 0.12 {
        return "slate";
    }
    let mut best = ("slate", f32::MAX);
    for (name, c) in ACCENTS.iter().filter(|(n, _)| *n != "slate") {
        let (ch, _, _) = hsv(c.map(|x| x as f32 / 255.0));
        let d = (ch - h).abs();
        let d = d.min(360.0 - d);
        if d < best.1 {
            best = (name, d);
        }
    }
    best.0
}

/// The desktop picture GNOME shows now.
pub fn background(root: &Path) -> Option<Background> {
    let get = |key: &str| -> Option<String> {
        let out = gsettings(root, None).args(["get", BACKGROUND, key]).output().ok()?;
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        out.status.success().then(|| v.trim_matches('\'').to_string())
    };
    Some(Background { uri: get("picture-uri")?, uri_dark: get("picture-uri-dark")?, options: get("picture-options")? })
}

/// A window as the Wallora GNOME extension reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellWindow {
    /// Connector of the screen it is on.
    pub connector: Option<String>,
    pub maximized: bool,
    pub fullscreen: bool,
    pub focused: bool,
    /// Above every other window of its screen (the extension lists them bottom to top).
    pub on_top: bool,
    pub pid: u32,
    /// X11 class / Wayland app id, lower case.
    pub names: Vec<String>,
}

/// What the Wallora GNOME extension sees: the windows of the active workspace, the live copies
/// of Wallora's windows it shows in the backgrounds, and whether the overview is open (the
/// wallpaper then shows behind every window).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellState {
    pub windows: Vec<ShellWindow>,
    /// One entry per live copy: the screen it decorates (its index) and the process of the
    /// Wallora window it shows (0 while the copy waits for a window). Extensions before the
    /// report send no list at all (`clones_reported` false).
    pub clones: Vec<ShellClone>,
    /// The extension sent the copies list (empty means it shows no copy anywhere).
    pub clones_reported: bool,
    /// How many screens GNOME has.
    pub monitors: usize,
    /// The extension reports a monitor the screens given do not know: they were read before
    /// a change (a screen plugged in, a resolution changed).
    pub unmapped: bool,
    pub overview: bool,
}

/// A live copy of a Wallora window in a background.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellClone {
    pub monitor: u64,
    pub pid: u32,
}

/// The windows on the active workspace, from the Wallora GNOME extension
/// (`org.wallora.Shell.GetState`). None when the extension is not running. `known` are the
/// screens to read it against; they are read again when the extension reports a monitor
/// they do not know.
pub fn shell_windows(bus: &str, known: &mut Vec<Screen>) -> Option<ShellState> {
    // The state of another process than the shell would be forged: false windows would
    // pause the wallpaper or let it run when it must stop.
    let state = shell_state(bus)?;
    parse_shell_state_with(&state, known, || screens(bus))
}

fn parse_shell_state(state: &Value, screens: &[Screen]) -> Option<ShellState> {
    // Monitor index → connector, through the logical geometry both sides give. The screens
    // are taken one by one: two identical screens (a mirror) would otherwise both be taken for
    // the first one, and a fullscreen window on the second screen would pause the first one.
    let mut taken = vec![false; screens.len()];
    let mut connectors: Vec<(u64, String)> = Vec::new();
    let mut monitors: Vec<&Value> = state["monitors"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    monitors.sort_by_key(|m| m["index"].as_u64());
    for m in monitors {
        let Some(index) = m["index"].as_u64() else { continue };
        let [Some(x), Some(y), Some(width), Some(height)] = [m["x"].as_f64(), m["y"].as_f64(), m["width"].as_f64(), m["height"].as_f64()] else { continue };
        let g = [x, y, width, height];
        let found = screens.iter().enumerate().find(|(i, s)| !taken[*i] && s.logical.iter().zip(g).all(|(a, b)| (a - b).abs() <= 1.0));
        if let Some((i, s)) = found {
            taken[i] = true;
            connectors.push((index, s.connector.clone()));
        }
    }
    let connector_of = |index: u64| connectors.iter().find(|(i, _)| *i == index).map(|(_, c)| c.clone());
    let mut out = Vec::new();
    // A missing or invalid window list leaves the state empty, not unreadable: the monitors,
    // the copies and the overview are read from the same answer.
    for w in state["windows"].as_array().unwrap_or(&Vec::new()) {
        let names = ["wmclass", "app"].iter().filter_map(|k| w[*k].as_str()).filter(|s| !s.is_empty()).map(str::to_lowercase).collect();
        out.push(ShellWindow {
            connector: w["monitor"].as_u64().and_then(connector_of),
            maximized: w["maximized"].as_bool().unwrap_or(false),
            fullscreen: w["fullscreen"].as_bool().unwrap_or(false),
            focused: w["focused"].as_bool().unwrap_or(false),
            on_top: false,
            pid: w["pid"].as_u64().unwrap_or(0) as u32,
            names,
        });
    }
    // The last window of each screen is the one on top.
    let mut seen = Vec::new();
    for w in out.iter_mut().rev() {
        if !seen.contains(&w.connector) {
            w.on_top = true;
            seen.push(w.connector.clone());
        }
    }
    let clones = state["clones"].as_array().unwrap_or(&Vec::new()).iter().map(|c| ShellClone {
        monitor: c["monitor"].as_u64().unwrap_or(0),
        pid: c["pid"].as_u64().unwrap_or(0) as u32,
    }).collect();
    let unmapped = state["monitors"].as_array().is_some_and(|ms| ms.iter().any(|m| m["index"].as_u64().and_then(connector_of).is_none()));
    Some(ShellState {
        windows: out,
        clones,
        clones_reported: state["clones"].is_array(),
        monitors: state["monitors"].as_array().map(|m| m.len()).unwrap_or(0),
        unmapped,
        overview: state["overview"].as_bool().unwrap_or(false),
    })
}

/// The extension's answer, read against `known`; they are replaced by `fresh` when the
/// extension reports a monitor they do not know (a screen plugged in, a resolution changed
/// since they were read): its windows would otherwise be taken for windows of no screen at
/// all, and a fullscreen one would pause nothing.
fn parse_shell_state_with(state: &Value, known: &mut Vec<Screen>, fresh: impl FnOnce() -> Option<Vec<Screen>>) -> Option<ShellState> {
    let parsed = parse_shell_state(state, known)?;
    if !parsed.unmapped {
        return Some(parsed);
    }
    match fresh().filter(|f| f.as_slice() != known.as_slice()) {
        Some(f) => {
            *known = f;
            parse_shell_state(state, known)
        }
        None => Some(parsed),
    }
}

/// GNOME's pointer theme and size (`org.gnome.desktop.interface`).
pub fn cursor(root: &Path) -> Option<(String, u32)> {
    let get = |key: &str| -> Option<String> {
        let out = gsettings(root, None).args(["get", "org.gnome.desktop.interface", key]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().trim_matches('\'').to_string())
    };
    let size = get("cursor-size")?.trim_start_matches("uint32 ").parse().ok()?;
    Some((get("cursor-theme")?, size))
}

/// How many X11 pixels Xwayland gives each logical pixel (2 for a 125 % screen with
/// Xwayland's own scaling), from a screen's X11 position and size.
pub fn xwayland_scale(screens: &[Screen], pos: (i32, i32), size: (u32, u32)) -> Option<u32> {
    (1..=4).find(|&k| {
        let k = k as f64;
        screens.iter().any(|s| {
            let [x, y, w, h] = s.logical;
            let near = |a: f64, b: f64| (a * k - b).abs() <= 2.0;
            near(x, pos.0 as f64) && near(y, pos.1 as f64) && near(w, size.0 as f64) && near(h, size.1 as f64)
        })
    })
}

/// Sets GNOME's desktop picture (light and dark).
pub fn set_background(root: &Path, bus: &str, b: &Background) -> bool {
    [("picture-uri", &b.uri), ("picture-uri-dark", &b.uri_dark), ("picture-options", &b.options)]
        .iter()
        .all(|(k, v)| gsettings(root, Some(bus)).args(["set", BACKGROUND, k, v]).status().is_ok_and(|s| s.success()))
}

/// Sets only the keys of `b` that differ from `before`: every key GNOME sees change makes it
/// rebuild its backgrounds, loading the picture again.
pub fn set_background_from(root: &Path, bus: &str, before: &Background, b: &Background) -> bool {
    changed_keys(before, b)
        .iter()
        .all(|(k, v)| gsettings(root, Some(bus)).args(["set", BACKGROUND, k, v]).status().is_ok_and(|s| s.success()))
}

fn changed_keys<'a>(before: &Background, b: &'a Background) -> Vec<(&'static str, &'a str)> {
    [("picture-uri", &before.uri, &b.uri), ("picture-uri-dark", &before.uri_dark, &b.uri_dark), ("picture-options", &before.options, &b.options)]
        .into_iter()
        .filter(|(_, old, new)| old != new)
        .map(|(k, _, new)| (k, new.as_str()))
        .collect()
}

fn busctl(bus: &str, args: &[&str]) -> Option<Value> {
    let out = Command::new("busctl").arg(format!("--address={bus}")).arg("--json=short").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// A screen as GNOME lays it out.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Position and size in logical pixels.
    pub logical: [f64; 4],
    /// True pixels, turned like the screen.
    pub native: (u32, u32),
    pub scale: f64,
    pub refresh_hz: Option<f64>,
    pub transform: u64,
    /// GNOME's main screen (where games open by default).
    pub primary: bool,
    /// Connector name (`DP-1`), as Wayland outputs are named.
    pub connector: String,
}

pub fn screens(bus: &str) -> Option<Vec<Screen>> {
    let v = busctl(bus, &["call", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "GetCurrentState"])?;
    parse_state(&v["data"])
}

fn parse_state(data: &Value) -> Option<Vec<Screen>> {
    let monitors = data.get(1)?.as_array()?;
    let logical = data.get(2)?.as_array()?;
    // Physical layout (mode 2) puts logical sizes in true pixels.
    let physical = data.get(3).and_then(|p| p["layout-mode"]["data"].as_u64()) == Some(2);
    let mode_of = |connector: &str| -> Option<(u32, u32, Option<f64>)> {
        let m = monitors.iter().find(|m| m[0][0].as_str() == Some(connector))?;
        let cur = m[1].as_array()?.iter().find(|md| md[6]["is-current"]["data"].as_bool() == Some(true))?;
        Some((cur[1].as_u64()? as u32, cur[2].as_u64()? as u32, cur[3].as_f64().filter(|hz| *hz > 0.0)))
    };
    let mut out = Vec::new();
    for lm in logical {
        let (x, y, scale, transform, primary) = (lm[0].as_f64()?, lm[1].as_f64()?, lm[2].as_f64()?, lm[3].as_u64()?, lm[4].as_bool().unwrap_or(false));
        let connector = lm[5][0][0].as_str()?.to_string();
        let (w, h, refresh_hz) = mode_of(&connector)?;
        let native = if transform % 2 == 1 { (h, w) } else { (w, h) };
        let s = if physical { 1.0 } else { scale };
        // A scale that is not a positive number makes the logical size infinite (or
        // nothing): such a screen would hold every pointer position and every window. It
        // is left out rather than trusted.
        if !(s.is_finite() && s > 0.0) {
            continue;
        }
        out.push(Screen { logical: [x, y, native.0 as f64 / s, native.1 as f64 / s], native, scale, transform, refresh_hz, primary, connector });
    }
    Some(out)
}

/// True while mutter has the screens asleep (power saving), None when it cannot be read.
pub fn screens_asleep(bus: &str) -> Option<bool> {
    let v = busctl(bus, &["get-property", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "PowerSaveMode"])?;
    Some(v["data"].as_i64()? != 0)
}

/// The pointer, as the GNOME extension reports it on `org.wallora.Shell`.
///
/// Wayland never tells a window where the pointer is elsewhere (not even a fullscreen
/// background one, which the extension keeps minimised besides), so the extension — which
/// lives inside GNOME Shell — is the only one who can see it. Its `Pointer` signal carries
/// the global position and the buttons the wallpaper should feel (clicks on windows, the
/// panel or the overview stay theirs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerState {
    /// Global position, in logical pixels; None while unknown (no signal seen yet).
    pub position: Option<[f64; 2]>,
    pub left: bool,
    pub right: bool,
}

/// The JSON of one `Pointer` signal: `{"x":…,"y":…,"left":…,"right":…}`.
fn parse_pointer(json: &str) -> Option<PointerState> {
    let v: Value = serde_json::from_str(json).ok()?;
    let x = v["x"].as_f64()?;
    let y = v["y"].as_f64()?;
    Some(PointerState { position: Some([x, y]), left: v["left"].as_bool().unwrap_or(false), right: v["right"].as_bool().unwrap_or(false) })
}

/// Which screen the global pointer is on, and the position there in the screen's true pixels.
/// GNOME gives its global coordinates in the screen's logical space, which is its true size
/// only where the layout is physical: the ratio of the two sizes is the one that holds either
/// way (a turned screen's true size is turned like it is).
pub fn pointer_on_screen(screens: &[Screen], x: f64, y: f64) -> Option<(usize, [f64; 2])> {
    for (i, s) in screens.iter().enumerate() {
        let [sx, sy, sw, sh] = s.logical;
        if x >= sx && y >= sy && x < sx + sw && y < sy + sh {
            let (kx, ky) = (s.native.0 as f64 / sw, s.native.1 as f64 / sh);
            return Some((i, [(x - sx) * kx, (y - sy) * ky]));
        }
    }
    None
}

/// Whether the Wallora extension the shell runs reports the pointer (newer versions): else its
/// windows never learn where the cursor is, and a player can say why. The shell keeps the
/// extension it loaded at login, so this stays false until the next one after an update.
pub fn extension_feeds_pointer(bus: &str) -> bool {
    // The state of another process than the shell would be forged.
    shell_state(bus).is_some_and(|s| reports_pointer(&s))
}

/// `GetState`'s answer says the extension reports the pointer.
fn reports_pointer(state: &Value) -> bool {
    state["pointer"].as_bool() == Some(true)
}

/// Reads the extension's `Pointer` signals, with a long-lived `dbus-monitor` child (a spawned
/// `busctl` per frame would not keep up with a moving cursor). The latest state stays
/// available to the player, which reads it once per frame. An extension before the relay
/// sends no signals at all: the state then stays `None`, exactly as before.
pub struct PointerSource {
    state: std::sync::Arc<std::sync::Mutex<PointerState>>,
    seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The `dbus-monitor` child, replaced when its stream dies.
    child: std::sync::Arc<std::sync::Mutex<Option<std::process::Child>>>,
    /// Set when the source is dropped: the thread stops starting monitors.
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// A `dbus-monitor` on `bus`, watching the signals that match `rule`.
fn spawn_monitor_for(bus: &str, rule: &str) -> Option<(std::process::Child, std::process::ChildStdout)> {
    let mut child = std::process::Command::new("dbus-monitor")
        .arg("--address")
        .arg(bus)
        .arg(rule)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    Some((child, stdout))
}

/// A `dbus-monitor` on `bus`, watching the extension's `Pointer` signals.
fn spawn_monitor(bus: &str) -> Option<(std::process::Child, std::process::ChildStdout)> {
    spawn_monitor_for(bus, POINTER_RULE)
}

/// The extension's owner on the bus: its signals are read only when it is GNOME Shell
/// itself, for another process of the session can send the same ones and move the pointer
/// of the wallpaper.
struct Owner {
    /// The unique bus name of the owner.
    name: Option<String>,
    /// When the owner was looked up last: a signal from another connection looks it up
    /// again, at most once a second, so that forged signals do not turn the watcher into a
    /// spawner of `busctl`.
    looked_up: Option<std::time::Instant>,
}

impl Owner {
    fn new() -> Self {
        Self { name: None, looked_up: None }
    }

    /// Whether the signal sent by `sender` comes from the extension itself.
    fn accepts(&mut self, bus: &str, sender: Option<&str>) -> bool {
        if let (Some(name), Some(sender)) = (&self.name, sender)
            && name == sender
        {
            return true;
        }
        // Another connection sends it: the shell may have restarted and taken a new name.
        if self.looked_up.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1)) {
            return false;
        }
        self.looked_up = Some(std::time::Instant::now());
        self.name = trusted_owner(bus);
        matches!((&self.name, sender), (Some(name), Some(sender)) if name == sender)
    }
}

/// The sender of a signal, as `dbus-monitor` prints it (`sender=:1.42`).
fn sender_of(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once(" sender=")?;
    let end = tail.find(char::is_whitespace)?;
    Some(&tail[..end])
}

impl PointerSource {
    /// Starts watching; None when `dbus-monitor` is missing, the bus unreachable, or the
    /// extension's name is held by another process than the shell.
    pub fn start(bus: &str) -> Option<Self> {
        // The name held by another process of the session: that one would forge the pointer,
        // so the extension counts as absent and nothing is watched.
        if impostor_holds(bus) {
            return None;
        }
        let (child, stdout) = spawn_monitor(bus)?;
        let state = std::sync::Arc::new(std::sync::Mutex::new(PointerState::default()));
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let child_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (thread_state, thread_seen) = (state.clone(), seen.clone());
        let (thread_child, thread_stop) = (child_slot.clone(), stop.clone());
        let mut addr = bus.to_owned();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut stdout = Some(stdout);
            // The extension's owner: only the signals it sends are its own.
            let mut owner = Owner::new();
            loop {
                let Some(out) = stdout.take() else { break };
            // The header line names the member; the payload is the next line, one quoted
            // string argument (`   string "{\"x\":…}"` — quotes inside stay literal).
                let mut wanted = false;
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if wanted && line.starts_with("   string \"") && line.ends_with('"') {
                        wanted = false;
                        let json = &line["   string \"".len()..line.len() - 1];
                        if let Some(p) = parse_pointer(json) {
                            *thread_state.lock().unwrap() = p;
                            thread_seen.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    } else {
                        wanted = line.starts_with("signal ")
                            && line.contains("interface=org.wallora.Shell; member=Pointer")
                            && owner.accepts(&addr, sender_of(&line));
                    }
                }
                // The stream ended: a shell restart took the bus down, or the monitor stopped.
                // Start another one, or the cursor stays dead until the next wallpaper is applied.
                if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // The bus is looked up again first: after a restart of a shell that runs in a
                // container, the old address goes through the old shell's /proc entry, where
                // a monitor starts fine and dies at once, every two seconds, for ever.
                if let Some(now) = crate::gnome::bus() {
                    addr = now;
                }
                let next = spawn_monitor(&addr);
                // Drop takes the child under the same lock, after setting `stop`: whoever holds
                // the lock last sees it and kills the monitor, so none is ever left behind.
                stdout = next.and_then(|(mut child, out)| {
                    let mut slot = thread_child.lock().unwrap();
                    if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                        drop(slot);
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    *slot = Some(child);
                    Some(out)
                });
            }
        });
        Some(Self { state, seen, child: child_slot, stop })
    }

    /// The latest reported state.
    pub fn state(&self) -> PointerState {
        *self.state.lock().unwrap()
    }

    /// Whether any signal arrived (an old extension sends none: then the cursor stays dead,
    /// as before the relay existed).
    pub fn received(&self) -> bool {
        self.seen.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Drop for PointerSource {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The name mutter owns for its display configuration.
const MUTTER_NAME: &str = "org.gnome.Mutter.DisplayConfig";

/// The rule that watches mutter's `MonitorsChanged` signals.
const MUTTER_RULE: &str = "type='signal',interface='org.gnome.Mutter.DisplayConfig',member='MonitorsChanged'";

/// The rule that watches the extension's `Pointer` signals.
const POINTER_RULE: &str = "type='signal',interface='org.wallora.Shell',member='Pointer'";

/// The connection that owns mutter's name on the bus: only its signals are mutter's.
struct Mutter {
    /// The unique bus name of the owner.
    name: Option<String>,
    /// When the owner was looked up last: a signal from another connection looks it up
    /// again, at most once every ten seconds, so that forged signals do not turn the
    /// watcher into a spawner of `busctl`.
    looked_up: Option<std::time::Instant>,
}

impl Mutter {
    fn new() -> Self {
        Self { name: None, looked_up: None }
    }

    /// Whether the signal sent by `sender` comes from mutter itself.
    fn accepts(&mut self, bus: &str, sender: Option<&str>) -> bool {
        if let (Some(name), Some(sender)) = (&self.name, sender)
            && name == sender
        {
            return true;
        }
        // Another connection sends it: mutter may have restarted and taken a new name.
        if self.looked_up.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(10)) {
            return false;
        }
        self.looked_up = Some(std::time::Instant::now());
        self.name = name_owner(bus, MUTTER_NAME);
        matches!((&self.name, sender), (Some(name), Some(sender)) if name == sender)
    }
}

/// Watches mutter's `MonitorsChanged` signal: mutter sends it when the screens change (one
/// plugged in or out, a resolution, a scale or a turn). The screens are read again then,
/// and not while nothing changes: nothing is polled, and the cost of the watcher is a
/// blocked read on the signal's stream.
pub struct MonitorSource {
    /// How many signals were seen.
    version: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The `dbus-monitor` child, replaced when its stream dies.
    child: std::sync::Arc<std::sync::Mutex<Option<std::process::Child>>>,
    /// Set when the source is dropped: the thread stops starting monitors.
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl MonitorSource {
    /// Starts watching; None when `dbus-monitor` is missing or the bus is unreachable.
    pub fn start(bus: &str) -> Option<Self> {
        let (child, stdout) = spawn_monitor_for(bus, MUTTER_RULE)?;
        let version = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let child_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (thread_version, thread_child, thread_stop) = (version.clone(), child_slot.clone(), stop.clone());
        let mut addr = bus.to_owned();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut stdout = Some(stdout);
            // Mutter's owner: only the signals it sends are its own.
            let mut mutter = Mutter::new();
            loop {
                let Some(out) = stdout.take() else { break };
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if line.starts_with("signal ")
                        && line.contains("interface=org.gnome.Mutter.DisplayConfig; member=MonitorsChanged")
                        && mutter.accepts(&addr, sender_of(&line))
                    {
                        thread_version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                // The stream ended: the shell (and mutter with it) restarted, or the monitor
                // stopped. Start another one, or the screens are not followed any more.
                if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // The bus is looked up again first: after a restart of a shell that runs in a
                // container, the old address goes through the old shell's /proc entry, where
                // a monitor starts fine and dies at once, every two seconds, for ever.
                if let Some(now) = crate::gnome::bus() {
                    addr = now;
                }
                let next = spawn_monitor_for(&addr, MUTTER_RULE);
                // Drop takes the child under the same lock, after setting `stop`: whoever holds
                // the lock last sees it and kills the monitor, so none is ever left behind.
                stdout = next.and_then(|(mut child, out)| {
                    let mut slot = thread_child.lock().unwrap();
                    if thread_stop.load(std::sync::atomic::Ordering::Relaxed) {
                        drop(slot);
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    *slot = Some(child);
                    Some(out)
                });
            }
        });
        Some(Self { version, child: child_slot, stop })
    }

    /// How many times mutter said the screens changed.
    pub fn version(&self) -> u64 {
        self.version.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Drop for MonitorSource {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The GNOME screen an X11 window covers (`pos`, `size` in X11 pixels), when Xwayland shows
/// it at a whole multiple of its logical size.
pub fn screen_of(screens: &[Screen], pos: (i32, i32), size: (u32, u32)) -> Option<&Screen> {
    for k in 1..=4 {
        let k = k as f64;
        for s in screens {
            let [x, y, w, h] = s.logical;
            let near = |a: f64, b: f64| (a * k - b).abs() <= 2.0;
            if near(x, pos.0 as f64) && near(y, pos.1 as f64) && near(w, size.0 as f64) && near(h, size.1 as f64) {
                return Some(s);
            }
        }
    }
    None
}

/// The true pixel size of the screen an X11 window covers (`pos`, `size` in X11 pixels), when
/// Xwayland shows it at a whole multiple of its logical size.
pub fn native_size(screens: &[Screen], pos: (i32, i32), size: (u32, u32)) -> Option<(u32, u32)> {
    screen_of(screens, pos, size).map(|s| s.native)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_keys_that_change_are_set() {
        let bg = |u: &str, d: &str, o: &str| Background { uri: u.into(), uri_dark: d.into(), options: o.into() };
        let before = bg("file:///a.png", "file:///a.png", "spanned");
        assert_eq!(changed_keys(&before, &bg("file:///b.png", "file:///b.png", "spanned")), [("picture-uri", "file:///b.png"), ("picture-uri-dark", "file:///b.png")]);
        assert!(changed_keys(&before, &before.clone()).is_empty());
        assert_eq!(changed_keys(&bg("file:///own.jpg", "file:///own-dark.jpg", "zoom"), &bg("file:///b.png", "file:///b.png", "spanned")).len(), 3);
    }

    use super::*;

    #[test]
    fn gnome_custom_shortcuts_keep_the_users_own() {
        let dir = |s: &str| format!("{CUSTOM_DIR}{s}/");
        assert_eq!(parse_string_array("@as []"), Some(vec![]));
        assert_eq!(parse_string_array("['/a/', '/b\\'c/']"), Some(vec!["/a/".into(), "/b'c/".into()]));
        assert_eq!(parse_string_array("nope"), None);
        assert_eq!(gvariant_string("it's \\ ok"), "'it\\'s \\\\ ok'");
        assert_eq!(parse_string_array(&format!("[{}]", gvariant_string("a'b\\c"))), Some(vec!["a'b\\c".into()]));
        let now = vec![dir("alacritty"), dir("wallora-pause"), dir("ecran-off"), dir("wallora-random-dp-1")];
        // The user's own first, in their order; Wallora's former ones replaced by the new ones.
        assert_eq!(custom_list(&now, &["wallora-random-all".into()]), vec![dir("alacritty"), dir("ecran-off"), dir("wallora-random-all")]);
        assert_eq!(custom_list(&now, &[]), vec![dir("alacritty"), dir("ecran-off")]);
    }

    #[test]
    fn a_wallpaper_colour_gives_the_closest_gnome_accent() {
        let c = |r: u8, g: u8, b: u8| nearest_accent([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]);
        // GNOME's own colours give themselves back.
        for (name, [r, g, b]) in ACCENTS {
            assert_eq!(c(r, g, b), name);
        }
        assert_eq!(c(0xff, 0x00, 0x00), "red");
        assert_eq!(c(0x00, 0xa0, 0xff), "blue");
        assert_eq!(c(0xff, 0x40, 0xa0), "pink");
        assert_eq!(c(0x20, 0xc0, 0x40), "green");
        // Black (Cyberpunk 2077's « Couleur du thème »), white and grey have no hue.
        assert_eq!(c(0, 0, 0), "slate");
        assert_eq!(c(255, 255, 255), "slate");
        assert_eq!(c(128, 128, 128), "slate");
    }

    #[test]
    fn shell_start_age_from_stat() {
        // A `comm` field with spaces must not shift the field index. `starttime` (field 22) = 1234
        // ticks = 12.34 s after boot; uptime 1 min → the shell is 47.66 s old.
        let stat = "26795 (gnome-shel[l]) S 1 26795 26795 0 -1 4194560 0 0 0 0 0 0 0 0 0 0 0 0 1234 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
        assert_eq!(age_from_stat(stat, 60.0), Some(47.66));
        // `starttime` missing: unknown age, never guessed.
        assert_eq!(age_from_stat("1 (sh) S 1 1 1", 60.0), None);
    }

    #[test]
    fn the_bus_names_a_shell_or_nothing() {
        // A bus with no shell on it (here: one that does not exist) names no process.
        assert_eq!(shell_pid_on_bus(Some("unix:path=/nonexistent/wallora-test-bus")), None);
        assert_eq!(shell_pid_on_bus(None), None);
        // On a session with GNOME, the name it gives is a real shell.
        let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else { return };
        let Some(pid) = shell_pid_on_bus(Some(&bus)) else { return };
        assert_eq!(std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim(), "gnome-shell");
    }

    #[test]
    fn an_answer_read_while_the_name_changed_hands_is_not_believed() {
        let shell = (Some(42), Some(42));
        // The shell holds the name before and after: the answer is its own.
        assert!(answer_is_trusted(shell, shell));
        // The shell gave the name up while the answer was coming: it is not believed any more.
        assert!(!answer_is_trusted(shell, (Some(42), None)));
        assert!(!answer_is_trusted(shell, (None, None)));
        // Another process took it meanwhile: forged.
        assert!(!answer_is_trusted(shell, (Some(42), Some(43))));
        // The shell restarted and took the name again: another process answered, or the old
        // one did for a shell that is gone; either way the answer is not this shell's.
        assert!(!answer_is_trusted(shell, (Some(43), Some(43))));
        // An impostor held the name from the start.
        assert!(!answer_is_trusted((Some(42), Some(43)), (Some(42), Some(43))));
        assert!(!answer_is_trusted((None, Some(43)), (None, Some(43))));
        // The extension is not loaded.
        assert!(!answer_is_trusted((Some(42), None), (Some(42), None)));
    }

    #[test]
    fn the_extension_belongs_to_the_shell() {
        // The extension lives inside GNOME Shell: both names belong to the same process.
        assert!(held_by_shell(Some(42), Some(42)));
        // Another process of the session took the name first: its state and its pointer are
        // forged, and must not be read.
        assert!(!held_by_shell(Some(42), Some(43)));
        // No shell on the bus, or no owner for the name: the extension is not there.
        assert!(!held_by_shell(None, Some(42)));
        assert!(!held_by_shell(Some(42), None));
        assert!(!held_by_shell(None, None));
    }

    #[test]
    fn the_extension_of_the_session_belongs_to_the_shell() {
        // On a session with GNOME and the extension loaded, the name is the shell's: the
        // client keeps reading its state and its pointer.
        let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else { return };
        let Some(shell) = owner_pid(&bus, SHELL_NAME) else { return };
        let Some(owner) = owner_pid(&bus, EXTENSION_NAME) else { return };
        assert_eq!(shell, owner, "the extension's name is not the shell's");
    }

    #[test]
    fn the_sender_of_a_signal_is_read() {
        // The header `dbus-monitor` prints for the extension's signal.
        assert_eq!(sender_of("signal time=1.0 sender=:1.42 -> destination=(null destination) serial=4 path=/org/wallora/Shell; interface=org.wallora.Shell; member=Pointer"), Some(":1.42"));
        // Another signal of the bus, sent by the bus itself.
        assert_eq!(sender_of("signal time=1.0 sender=org.freedesktop.DBus -> destination=:1.1 serial=2 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameAcquired"), Some("org.freedesktop.DBus"));
        // No sender at all: nothing can be told of it.
        assert_eq!(sender_of("member=Pointer"), None);
        assert_eq!(sender_of(""), None);
    }

    #[test]
    fn samsung_and_turned_predator() {
        // Shape of `busctl --json=short call … GetCurrentState` on the author's desk.
        let data: Value = serde_json::from_str(
            r#"[1,
            [[["DP-2","ACR","XB253Q","x"],[["1920x1080@165",1920,1080,165.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}],
             [["DP-1","SAM","G61SH","y"],[["2560x1440@240",2560,1440,240.0,1.25,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],
            [[0,360,1.25,0,true,[["DP-1","SAM","G61SH","y"]],{}],[2048,0,1.0,1,false,[["DP-2","ACR","XB253Q","x"]],{}]],
            {"layout-mode":{"type":"u","data":1}}]"#,
        )
        .unwrap();
        let s = parse_state(&data).unwrap();
        assert_eq!(s[0], Screen { logical: [0.0, 360.0, 2048.0, 1152.0], native: (2560, 1440), scale: 1.25, transform: 0, refresh_hz: Some(240.0), primary: true, connector: "DP-1".into() });
        assert!(!s[1].primary);
        assert_eq!(s[1].native, (1080, 1920));
        // Xwayland at scale 2, as measured: windows 4096×2304 at (0,720) and 2160×3840 at (4096,0).
        assert_eq!(native_size(&s, (0, 720), (4096, 2304)), Some((2560, 1440)));
        assert_eq!(native_size(&s, (4096, 0), (2160, 3840)), Some((1080, 1920)));
        assert_eq!(native_size(&s, (5, 5), (100, 100)), None);
        assert_eq!(xwayland_scale(&s, (4096, 0), (2160, 3840)), Some(2));
        // What the extension's GetState gives.
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":360,"width":2048,"height":1152,"scale":1.25},{"index":1,"x":2048,"y":0,"width":1080,"height":1920,"scale":1}],
               "windows":[{"monitor":1,"maximized":true,"fullscreen":false,"focused":true,"pid":42,"wmclass":"Steam","app":""}],
               "clones":[{"monitor":0,"pid":1234},{"monitor":1,"pid":1234},{"monitor":1,"pid":0}],"overview":false}"#,
        )
        .unwrap();
        let w = parse_shell_state(&state, &s).unwrap();
        assert_eq!(w.windows, [ShellWindow { connector: Some("DP-2".into()), maximized: true, focused: true, on_top: true, pid: 42, names: vec!["steam".into()], ..Default::default() }]);
        // One copy per background: several may decorate the same screen, and a copy can wait.
        assert_eq!(w.monitors, 2);
        assert_eq!(w.clones, [ShellClone { monitor: 0, pid: 1234 }, ShellClone { monitor: 1, pid: 1234 }, ShellClone { monitor: 1, pid: 0 }]);
        assert!(!w.overview);
        // Bottom to top: the fullscreen game under a terminal is not on top; the overview is open.
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":360,"width":2048,"height":1152,"scale":1.25}],
               "windows":[{"monitor":0,"fullscreen":true,"wmclass":"osu!"},{"monitor":0,"maximized":true,"wmclass":"Alacritty"}],"overview":true}"#,
        )
        .unwrap();
        let w = parse_shell_state(&state, &s).unwrap();
        assert_eq!(w.windows.iter().map(|w| w.on_top).collect::<Vec<_>>(), [false, true]);
        assert!(w.overview);
    }

    #[test]
    fn a_screen_without_a_scale_is_left_out() {
        // A scale of 0 would make the logical size infinite: such a screen would hold every
        // pointer position and every window.
        let s = parse_state(&serde_json::from_str(
            r#"[1,
            [[["DP-2","ACR","XB253Q","x"],[["1920x1080@165",1920,1080,165.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}],
             [["DP-1","SAM","G61SH","y"],[["2560x1440@240",2560,1440,240.0,1.25,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],
            [[0,360,0.0,0,true,[["DP-1","SAM","G61SH","y"]],{}],[2048,0,1.0,1,false,[["DP-2","ACR","XB253Q","x"]],{}]],
            {"layout-mode":{"type":"u","data":1}}]"#,
        ).unwrap()).unwrap();
        assert_eq!(s.len(), 1, "the screen without a scale is left out");
        assert_eq!(s[0].connector, "DP-2");
        // Nothing infinite is left to hold the pointer.
        assert_eq!(pointer_on_screen(&s, 5000.0, 5000.0), None);
    }

    #[test]
    fn the_screens_are_read_again_when_they_changed() {
        // The screens were read before a change (one plugged in, a resolution changed): the
        // extension then reports a monitor they do not know, and its windows would be taken for
        // windows of no screen at all — a fullscreen one would pause nothing.
        let known = parse_state(&serde_json::from_str(
            r#"[1,
            [[["DP-1","SAM","G61SH","y"],[["2560x1440@240",2560,1440,240.0,1.25,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],
            [[0,360,1.25,0,true,[["DP-1","SAM","G61SH","y"]],{}]],
            {"layout-mode":{"type":"u","data":1}}]"#,
        ).unwrap()).unwrap();
        // One screen now, 3840×2160 at 100 %: nothing read at start-up matches it.
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":0,"width":3840,"height":2160,"scale":1}],
               "windows":[{"monitor":0,"fullscreen":true,"wmclass":"mpv"}],"overview":false}"#,
        ).unwrap();
        let before = parse_shell_state(&state, &known).unwrap();
        assert_eq!(before.windows[0].connector, None);
        assert!(before.unmapped, "the state says the screens must be read again");
        // Read again: the same answer now names the screen.
        let now = vec![Screen { logical: [0.0, 0.0, 3840.0, 2160.0], native: (3840, 2160), scale: 1.0, transform: 0, refresh_hz: None, primary: true, connector: "DP-3".into() }];
        let mut screens = known.clone();
        let mut reads = 0;
        let after = parse_shell_state_with(&state, &mut screens, || { reads += 1; Some(now.clone()) }).unwrap();
        assert_eq!(reads, 1);
        assert_eq!(after.windows[0].connector, Some("DP-3".into()));
        assert!(!after.unmapped);
        assert_eq!(screens, now, "the screens read again are kept");
        // Screens that did not change are read once, and never replace what is known.
        let mut screens = known.clone();
        let mut reads = 0;
        let same = parse_shell_state_with(&state, &mut screens, || { reads += 1; Some(known.clone()) }).unwrap();
        assert_eq!(reads, 1);
        assert_eq!(same.windows[0].connector, None);
        assert_eq!(screens, known);
    }

    #[test]
    fn pointer_json_is_read_and_refused() {
        let p = parse_pointer(r#"{"x":123.5,"y":45,"left":true}"#).unwrap();
        assert_eq!(p, PointerState { position: Some([123.5, 45.0]), left: true, right: false });
        let p = parse_pointer(r#"{"x":7,"y":8,"left":false,"right":true}"#).unwrap();
        assert_eq!(p, PointerState { position: Some([7.0, 8.0]), left: false, right: true });
        // No position: nothing to inject (buttons alone cannot drive the parallax).
        assert_eq!(parse_pointer(r#"{"left":true}"#), None);
        assert_eq!(parse_pointer("not json"), None);
        assert_eq!(parse_pointer(""), None);
    }

    #[test]
    fn the_pointer_falls_on_a_screen() {
        // The desk's two screens: 2560×1440 at 125 % and a turned 1080×1920 at 100 %.
        let s = parse_state(&serde_json::from_str(
            r#"[1,
            [[["DP-2","ACR","XB253Q","x"],[["1920x1080@165",1920,1080,165.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}],
             [["DP-1","SAM","G61SH","y"],[["2560x1440@240",2560,1440,240.0,1.25,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],
            [[0,360,1.25,0,true,[["DP-1","SAM","G61SH","y"]],{}],[2048,0,1.0,1,false,[["DP-2","ACR","XB253Q","x"]],{}]],
            {"layout-mode":{"type":"u","data":1}}]"#,
        ).unwrap()).unwrap();
        // On the scaled screen, in its true pixels.
        assert_eq!(pointer_on_screen(&s, 100.0, 400.0), Some((0, [125.0, 50.0])));
        // The screen's own top left corner is its (0, 0); one past the far edge is not on it.
        assert_eq!(pointer_on_screen(&s, 0.0, 360.0), Some((0, [0.0, 0.0])));
        assert_eq!(pointer_on_screen(&s, 2047.0, 360.0), Some((0, [2558.75, 0.0])));
        // The turned screen starts at x 2048: its own (0, 360) there.
        assert_eq!(pointer_on_screen(&s, 2048.0, 360.0), Some((1, [0.0, 360.0])));
        // Between the screens, and far away: no window is under the pointer.
        assert_eq!(pointer_on_screen(&s, 1500.0, 100.0), None);
        assert_eq!(pointer_on_screen(&s, 5000.0, 5000.0), None);
        assert_eq!(pointer_on_screen(&[], 1.0, 1.0), None);
    }

    #[test]
    fn the_pointer_stays_true_in_a_physical_layout() {
        // The same screens with GNOME's layout in true pixels: the global coordinates already
        // are true pixels there, the 125 % scale must not be applied a second time.
        let s = parse_state(&serde_json::from_str(
            r#"[1,
            [[["DP-2","ACR","XB253Q","x"],[["1920x1080@165",1920,1080,165.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}],
             [["DP-1","SAM","G61SH","y"],[["2560x1440@240",2560,1440,240.0,1.25,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],
            [[0,360,1.25,0,true,[["DP-1","SAM","G61SH","y"]],{}],[2560,0,1.0,1,false,[["DP-2","ACR","XB253Q","x"]],{}]],
            {"layout-mode":{"type":"u","data":2}}]"#,
        ).unwrap()).unwrap();
        assert_eq!(s[0].logical, [0.0, 360.0, 2560.0, 1440.0]);
        assert_eq!(pointer_on_screen(&s, 1280.0, 1080.0), Some((0, [1280.0, 720.0])));
        assert_eq!(pointer_on_screen(&s, 3000.0, 500.0), Some((1, [440.0, 500.0])));
    }

    #[test]
    fn the_state_tells_whether_the_extension_reports_the_pointer() {
        let state = |json: &str| serde_json::from_str::<Value>(json).unwrap();
        assert!(reports_pointer(&state(r#"{"pointer":true,"relay":true}"#)));
        // Before the relay: nothing says so.
        assert!(!reports_pointer(&state(r#"{"relay":true}"#)));
        assert!(!reports_pointer(&state(r#"{"pointer":false}"#)));
        assert!(!reports_pointer(&state(r#"{"pointer":"true"}"#)));
    }

    #[test]
    fn two_identical_screens_are_matched_one_by_one() {
        // Two screens of the same size (a mirror): each monitor must take a screen of its own,
        // or a fullscreen window on the second screen pauses the first one.
        let screen = |connector: &str| Screen {
            logical: [0.0, 0.0, 1920.0, 1080.0],
            native: (1920, 1080),
            scale: 1.0,
            refresh_hz: None,
            transform: 0,
            primary: false,
            connector: connector.into(),
        };
        let s = [screen("DP-1"), screen("DP-2")];
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":0,"width":1920,"height":1080},{"index":1,"x":0,"y":0,"width":1920,"height":1080}],
               "windows":[{"monitor":0,"fullscreen":true,"wmclass":"osu!"},{"monitor":1,"fullscreen":true,"wmclass":"steam"}]}"#,
        )
        .unwrap();
        let w = parse_shell_state(&state, &s).unwrap();
        assert_eq!(w.windows[0].connector, Some("DP-1".into()));
        assert_eq!(w.windows[1].connector, Some("DP-2".into()));
    }

    #[test]
    fn a_state_without_windows_still_tells_the_screens() {
        // The extension sends no window list: the state is still read (the monitors, the copies
        // and the overview), instead of being lost and the app falling back to X11.
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":0,"width":1920,"height":1080}],"clones":[{"monitor":0,"pid":1234}],"overview":true}"#,
        )
        .unwrap();
        let w = parse_shell_state(&state, &[]).unwrap();
        assert!(w.windows.is_empty());
        assert_eq!(w.monitors, 1);
        assert_eq!(w.clones, [ShellClone { monitor: 0, pid: 1234 }]);
        assert!(w.overview);
        // A `windows` that is not a list is the same.
        let state: Value = serde_json::from_str(
            r#"{"monitors":[{"index":0,"x":0,"y":0,"width":1920,"height":1080}],"windows":42}"#,
        )
        .unwrap();
        let w = parse_shell_state(&state, &[]).unwrap();
        assert!(w.windows.is_empty());
        assert_eq!(w.monitors, 1);
    }
}
