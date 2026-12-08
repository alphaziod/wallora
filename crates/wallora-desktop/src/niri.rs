//! niri's own view of the windows, read from its IPC socket (`$NIRI_SOCKET`), in the same shape
//! as what the Wallora GNOME extension reports ([`ShellState`]).
//!
//! niri shows one workspace per screen. A window hides the wallpaper of its screen only when it
//! is the shown window of the screen's active workspace and its tile fills the whole screen
//! (fullscreen); the overview shows the wallpaper behind every workspace.

use crate::gnome::{ShellState, ShellWindow};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// niri's IPC socket, when niri runs.
pub fn socket() -> Option<String> {
    std::env::var("NIRI_SOCKET").ok().filter(|s| !s.is_empty() && std::path::Path::new(s).exists())
}

/// Asks niri several things on one connection; one answer per request, in order.
fn ask(socket: &str, requests: &[&str]) -> Option<Vec<Value>> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut out = Vec::new();
    for r in requests {
        stream.write_all(format!("\"{r}\"\n").as_bytes()).ok()?;
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let v: Value = serde_json::from_str(&line).ok()?;
        out.push(v.get("Ok")?.get(r)?.clone());
    }
    Some(out)
}

/// The windows niri shows, by screen connector. None when niri does not answer.
pub fn state(socket: &str) -> Option<ShellState> {
    let v = ask(socket, &["Outputs", "Workspaces", "Windows", "OverviewState"])?;
    parse(&v[0], &v[1], &v[2], &v[3])
}

fn parse(outputs: &Value, workspaces: &Value, windows: &Value, overview: &Value) -> Option<ShellState> {
    let mut out = Vec::new();
    for w in windows.as_array()? {
        let Some(ws) = workspaces.as_array()?.iter().find(|ws| ws["id"] == w["workspace_id"] && !w["workspace_id"].is_null()) else { continue };
        let connector = ws["output"].as_str().map(str::to_string);
        // Shown: on the screen's active workspace, and the window that workspace shows.
        let shown = ws["is_active"].as_bool() == Some(true) && ws["active_window_id"] == w["id"];
        let tile = &w["layout"]["tile_size"];
        let (tw, th) = (tile[0].as_f64().unwrap_or(0.0), tile[1].as_f64().unwrap_or(0.0));
        let logical = connector.as_deref().map(|c| &outputs[c]["logical"]);
        let (ow, oh) = logical.map_or((f64::MAX, f64::MAX), |l| (l["width"].as_f64().unwrap_or(f64::MAX), l["height"].as_f64().unwrap_or(f64::MAX)));
        let fullscreen = tw >= ow - 1.0 && th >= oh - 1.0;
        // Maximized: the column takes the whole width (the bar and gaps may stay visible).
        let maximized = !fullscreen && tw >= ow - 64.0 && th >= oh * 0.8;
        let names = w["app_id"].as_str().filter(|s| !s.is_empty()).map(|s| vec![s.to_lowercase()]).unwrap_or_default();
        out.push(ShellWindow {
            connector,
            maximized,
            fullscreen,
            focused: w["is_focused"].as_bool().unwrap_or(false),
            on_top: shown,
            pid: w["pid"].as_u64().unwrap_or(0) as u32,
            names,
        });
    }
    // niri has no Wallora extension: no live copies to report, and the screen count stays unknown.
    Some(ShellState { windows: out, clones: Vec::new(), clones_reported: false, monitors: 0, unmapped: false, overview: overview["is_open"].as_bool().unwrap_or(false) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fullscreen_on_the_shown_workspace_only() {
        let outputs = json!({
            "DP-1": {"logical": {"x": 0, "y": 360, "width": 2133, "height": 1200}},
            "DP-2": {"logical": {"x": 2133, "y": 0, "width": 1080, "height": 1920}}
        });
        let workspaces = json!([
            {"id": 3, "output": "DP-1", "is_active": true, "active_window_id": 11},
            {"id": 2, "output": "DP-1", "is_active": false, "active_window_id": 4},
            {"id": 1, "output": "DP-2", "is_active": true, "active_window_id": null}
        ]);
        let windows = json!([
            {"id": 11, "app_id": "osu!", "pid": 7, "workspace_id": 3, "is_focused": true, "layout": {"tile_size": [2133.3333, 1200.0]}},
            {"id": 4, "app_id": "discord", "pid": 8, "workspace_id": 2, "is_focused": false, "layout": {"tile_size": [2133.3333, 1200.0]}},
            {"id": 12, "app_id": "Alacritty", "pid": 9, "workspace_id": 3, "is_focused": false, "layout": {"tile_size": [1043.3, 1135.8]}}
        ]);
        let s = parse(&outputs, &workspaces, &windows, &json!({"is_open": false})).unwrap();
        let osu = &s.windows[0];
        assert!(osu.fullscreen && osu.on_top && osu.focused);
        assert_eq!(osu.connector.as_deref(), Some("DP-1"));
        assert_eq!(osu.names, vec!["osu!".to_string()]);
        // Fullscreen, but on a workspace not shown: the wallpaper can be seen.
        assert!(s.windows[1].fullscreen && !s.windows[1].on_top);
        assert!(!s.windows[2].fullscreen && !s.windows[2].maximized && !s.windows[2].on_top);
        assert!(!s.overview);
    }
}
