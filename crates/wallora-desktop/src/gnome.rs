//! GNOME's own view of the screens, read from mutter on the session bus (`busctl`).
//!
//! Under GNOME with fractional scaling, Xwayland shows X11 programs the screens at a whole
//! scale (a 2560×1440 screen at 125 % appears 4096×2304). Mutter gives the real pixels, so the
//! wallpaper is drawn at the screen's true size and only stretched at the very end.

use serde_json::Value;
use std::process::Command;

/// The session bus GNOME Shell runs on, also when GNOME runs in a container: then the bus
/// socket is reached through `/proc/<pid>/root`. `WALLORA_GNOME_BUS` overrides it.
pub fn bus() -> Option<String> {
    if let Ok(a) = std::env::var("WALLORA_GNOME_BUS") {
        return Some(a);
    }
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let pid = entry.file_name();
        let Some(pid) = pid.to_str().filter(|p| p.bytes().all(|b| b.is_ascii_digit())) else { continue };
        if std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().as_deref().map(str::trim) != Some("gnome-shell") {
            continue;
        }
        let Ok(env) = std::fs::read(format!("/proc/{pid}/environ")) else { continue };
        let Some(addr) = env.split(|&b| b == 0).find_map(|v| v.strip_prefix(b"DBUS_SESSION_BUS_ADDRESS=")) else { continue };
        let addr = String::from_utf8_lossy(addr);
        let path = addr.split(',').find_map(|p| p.strip_prefix("unix:path="))?;
        let inside = format!("/proc/{pid}/root{path}");
        let path = if std::path::Path::new(&inside).exists() { inside } else { path.to_string() };
        return Some(format!("unix:path={path}"));
    }
    None
}

fn busctl(bus: &str, args: &[&str]) -> Option<Value> {
    let out = Command::new("busctl").arg(format!("--address={bus}")).arg("--json=short").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// A screen as GNOME lays it out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Position and size in logical pixels.
    pub logical: [f64; 4],
    /// True pixels, turned like the screen.
    pub native: (u32, u32),
    /// GNOME's main screen (where games open by default).
    pub primary: bool,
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
    let mode_of = |connector: &str| -> Option<(u32, u32)> {
        let m = monitors.iter().find(|m| m[0][0].as_str() == Some(connector))?;
        let cur = m[1].as_array()?.iter().find(|md| md[6]["is-current"]["data"].as_bool() == Some(true))?;
        Some((cur[1].as_u64()? as u32, cur[2].as_u64()? as u32))
    };
    let mut out = Vec::new();
    for lm in logical {
        let (x, y, scale, transform, primary) = (lm[0].as_f64()?, lm[1].as_f64()?, lm[2].as_f64()?, lm[3].as_u64()?, lm[4].as_bool().unwrap_or(false));
        let (w, h) = mode_of(lm[5][0][0].as_str()?)?;
        let native = if transform % 2 == 1 { (h, w) } else { (w, h) };
        let s = if physical { 1.0 } else { scale };
        out.push(Screen { logical: [x, y, native.0 as f64 / s, native.1 as f64 / s], native, primary });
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
pub fn screen_of(screens: &[Screen], pos: (i32, i32), size: (u32, u32)) -> Option<Screen> {
    for k in 1..=4 {
        let k = k as f64;
        for s in screens {
            let [x, y, w, h] = s.logical;
            let near = |a: f64, b: f64| (a * k - b).abs() <= 2.0;
            if near(x, pos.0 as f64) && near(y, pos.1 as f64) && near(w, size.0 as f64) && near(h, size.1 as f64) {
                return Some(*s);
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
        assert_eq!(s[0], Screen { logical: [0.0, 360.0, 2048.0, 1152.0], native: (2560, 1440), primary: true });
        assert!(!s[1].primary);
        assert_eq!(s[1].native, (1080, 1920));
        // Xwayland at scale 2, as measured: windows 4096×2304 at (0,720) and 2160×3840 at (4096,0).
        assert_eq!(native_size(&s, (0, 720), (4096, 2304)), Some((2560, 1440)));
        assert_eq!(native_size(&s, (4096, 0), (2160, 3840)), Some((1080, 1920)));
        assert_eq!(native_size(&s, (5, 5), (100, 100)), None);
    }
}
