use super::{Area, LIMIT, connect, names};
use crate::gnome::{ShellState, ShellWindow};
use serde_json::Value;
use std::{
    env,
    io::{Read, Write},
    path::PathBuf,
};

pub(super) fn state() -> Option<ShellState> {
    let signature = env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    if signature.is_empty() || signature.contains('/') || signature == ".." {
        return None;
    }
    let path = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?)
        .join("hypr")
        .join(signature)
        .join(".socket.sock");
    let query = |request: &[u8]| {
        let mut stream = connect(&path)?;
        stream.write_all(request).ok()?;
        let mut bytes = Vec::new();
        stream.take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > LIMIT {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    };
    parse(&query(b"j/monitors")?, &query(b"j/clients")?, &query(b"j/activewindow")?)
}

fn parse(monitors: &Value, clients: &Value, active: &Value) -> Option<ShellState> {
    let focus = if active.as_object()?.is_empty() {
        None
    } else {
        Some(active["address"].as_str()?)
    };
    let mut state = ShellState::default();
    for m in monitors.as_array()? {
        if m["disabled"] == true {
            continue;
        }
        let id = m["id"].as_i64()?;
        let Area(x, y, mut w, mut h) = Area::rect(m)?;
        let scale = m["scale"].as_f64()?;
        if scale <= 0.0 {
            return None;
        }
        if m["transform"].as_u64()? % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        let screen = Area(x, y, w / scale, h / scale);
        let r = &m["reserved"];
        let (l, t, right, bottom) = (r[0].as_f64()?, r[1].as_f64()?, r[2].as_f64()?, r[3].as_f64()?);
        let work = Area(x + l, y + t, screen.2 - l - right, screen.3 - t - bottom);
        let special = m["specialWorkspace"]["id"].as_i64().filter(|v| *v != 0);
        let workspace = special.unwrap_or(m["activeWorkspace"]["id"].as_i64()?);
        // focusHistoryID is per session, zero is the most recently focused client.
        let top = clients
            .as_array()?
            .iter()
            .filter(|c| {
                c["monitor"] == id
                    && c["mapped"] == true
                    && c["hidden"] != true
                    && c["visible"] != false
                    && (c["workspace"]["id"] == workspace || c["pinned"] == true)
            })
            .min_by_key(|c| (c["address"].as_str() != focus, c["focusHistoryID"].as_u64().unwrap_or(u64::MAX)));
        let Some(c) = top else { continue };
        let frame = Area(
            c["at"][0].as_f64()?,
            c["at"][1].as_f64()?,
            c["size"][0].as_f64()?,
            c["size"][1].as_f64()?,
        );
        let full = c["fullscreen"] == true || c["fullscreen"].as_u64().is_some_and(|v| v & 2 != 0);
        state.windows.push(ShellWindow {
            connector: Some(m["name"].as_str()?.to_owned()),
            fullscreen: full && frame.covers(screen),
            maximized: !full && frame.covers(work),
            focused: Some(c["address"].as_str()?) == focus,
            on_top: true,
            pid: c["pid"].as_u64().unwrap_or_default() as u32,
            names: names(&[&c["class"], &c["initialClass"]]),
        });
    }
    // A window may have disappeared between calls. Don't switch to the fallback wallpaper.
    if focus.is_some() && !state.windows.iter().any(|w| w.focused) {
        return None;
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn scale_rotation_panels_and_workspace_visibility() {
        let mut m: Value = serde_json::from_str(include_str!("../../tests/fixtures/hypr-monitors.json")).unwrap();
        let mut c: Value = serde_json::from_str(include_str!("../../tests/fixtures/hypr-clients.json")).unwrap();
        let a = serde_json::from_str(include_str!("../../tests/fixtures/hypr-activewindow.json")).unwrap();
        let s = parse(&m, &c, &a).unwrap();
        let w = &s.windows[0];
        assert!(w.fullscreen && w.focused && w.on_top && !w.maximized);
        assert_eq!(w.connector.as_deref(), Some("WAYLAND-1"));
        assert_eq!(w.names[0], "test-window");
        m[0]["transform"] = json!(1);
        m[0]["reserved"] = json!([0, 24, 0, 0]);
        c[0]["fullscreen"] = json!(1);
        c[0]["at"] = json!([0, 24]);
        c[0]["size"] = json!([360, 616]);
        assert!(parse(&m, &c, &a).unwrap().windows[0].maximized);
        c[0]["at"] = json!([10, 24]);
        assert!(!parse(&m, &c, &a).unwrap().windows[0].maximized);
        c[0]["workspace"]["id"] = json!(3);
        assert!(parse(&m, &c, &a).is_none());
        assert!(parse(&m, &c, &json!({})).unwrap().windows.is_empty());
    }
}
