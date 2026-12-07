//! GNOME's own view of the screens, read from mutter on the session bus (`busctl`).
//!
//! Under GNOME with fractional scaling, Xwayland shows X11 programs the screens at a whole
//! scale (a 2560×1440 screen at 125 % appears 4096×2304). Mutter gives the real pixels, so the
//! wallpaper is drawn at the screen's true size and only stretched at the very end.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// GNOME Shell's process.
pub fn shell_pid() -> Option<u32> {
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        (std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim() == "gnome-shell").then_some(pid)
    })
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
fn shell_env(name: &str) -> Option<String> {
    let env = std::fs::read(format!("/proc/{}/environ", shell_pid()?)).ok()?;
    let key = format!("{name}=");
    env.split(|&b| b == 0)
        .find_map(|v| v.strip_prefix(key.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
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
    busctl(bus, &["call", "org.wallora.Shell", "/org/wallora/Shell", "org.wallora.Shell", "GetState"])
        .and_then(|v| serde_json::from_str::<Value>(v["data"].get(0)?.as_str()?).ok())
        .is_some_and(|s| s["relay"].as_bool() == Some(true))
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
    if let Some(b) = bus {
        c.env("DBUS_SESSION_BUS_ADDRESS", b);
    }
    c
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
    pub overview: bool,
}

/// A live copy of a Wallora window in a background.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShellClone {
    pub monitor: u64,
    pub pid: u32,
}

/// The windows on the active workspace, from the Wallora GNOME extension
/// (`org.wallora.Shell.GetState`). None when the extension is not running.
pub fn shell_windows(bus: &str, screens: &[Screen]) -> Option<ShellState> {
    let v = busctl(bus, &["call", "org.wallora.Shell", "/org/wallora/Shell", "org.wallora.Shell", "GetState"])?;
    let state: Value = serde_json::from_str(v["data"].get(0)?.as_str()?).ok()?;
    parse_shell_state(&state, screens)
}

fn parse_shell_state(state: &Value, screens: &[Screen]) -> Option<ShellState> {
    // Monitor index → connector, through the logical geometry both sides give.
    let connector_of = |index: u64| -> Option<String> {
        let m = state["monitors"].as_array()?.iter().find(|m| m["index"].as_u64() == Some(index))?;
        let g = [m["x"].as_f64()?, m["y"].as_f64()?, m["width"].as_f64()?, m["height"].as_f64()?];
        screens.iter().find(|s| s.logical.iter().zip(g).all(|(a, b)| (a - b).abs() <= 1.0)).map(|s| s.connector.clone())
    };
    let mut out = Vec::new();
    for w in state["windows"].as_array()? {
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
    Some(ShellState {
        windows: out,
        clones,
        clones_reported: state["clones"].is_array(),
        monitors: state["monitors"].as_array().map(|m| m.len()).unwrap_or(0),
        overview: state["overview"].as_bool().unwrap_or(false),
    })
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
        out.push(Screen { logical: [x, y, native.0 as f64 / s, native.1 as f64 / s], native, scale, transform, refresh_hz, primary, connector });
    }
    Some(out)
}

/// True while mutter has the screens asleep (power saving), None when it cannot be read.
pub fn screens_asleep(bus: &str) -> Option<bool> {
    let v = busctl(bus, &["get-property", "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "PowerSaveMode"])?;
    Some(v["data"].as_i64()? != 0)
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
    use super::*;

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
}
