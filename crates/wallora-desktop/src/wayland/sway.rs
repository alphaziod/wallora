//! i3 IPC. Use separate sockets for queries and notifications so events can't
//! interleave with a GET_TREE reply. A failed subscription leaves polling intact.
use super::{Area, LIMIT, connect, names};
use crate::gnome::{ShellState, ShellWindow};
use serde_json::Value;
use std::{
    env,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
};

fn request(kind: u32, payload: &[u8]) -> Option<(UnixStream, Value)> {
    let mut socket = connect(Path::new(&env::var_os("SWAYSOCK")?))?;
    socket.write_all(b"i3-ipc").ok()?;
    socket.write_all(&(payload.len() as u32).to_ne_bytes()).ok()?;
    socket.write_all(&kind.to_ne_bytes()).ok()?;
    socket.write_all(payload).ok()?;
    let (reply, data) = receive(&mut socket)?;
    if reply != kind {
        return None;
    }
    Some((socket, serde_json::from_slice(&data).ok()?))
}

fn receive(socket: &mut UnixStream) -> Option<(u32, Vec<u8>)> {
    let mut header = [0; 14];
    socket.read_exact(&mut header).ok()?;
    if &header[..6] != b"i3-ipc" {
        return None;
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().ok()?) as usize;
    if len > LIMIT {
        return None;
    }
    let mut body = vec![0; len];
    socket.read_exact(&mut body).ok()?;
    Some((u32::from_ne_bytes(header[10..].try_into().ok()?), body))
}

pub(crate) struct Events(UnixStream);
impl Events {
    pub(crate) fn subscribe() -> Option<Self> {
        let (socket, reply) = request(2, br#"["window","workspace"]"#)?;
        (reply["success"] == true).then_some(Self(socket))
    }

    /// Wait at most one second: battery, pause button and geometry still need polling.
    pub(crate) fn wait(&mut self) -> Option<()> {
        let mut fd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        for i in 0..64 {
            // The one pollfd borrows this live socket for the duration of poll.
            match unsafe { libc::poll(&mut fd, 1, if i == 0 { 1000 } else { 0 }) } {
                0 => break,
                1 => {
                    receive(&mut self.0)?;
                }
                _ => return None,
            }
        }
        Some(())
    }
}

pub(super) fn state() -> Option<ShellState> {
    parse(&request(4, b"")?.1)
}

fn parse(tree: &Value) -> Option<ShellState> {
    let mut state = ShellState::default();
    let outputs = tree["nodes"].as_array()?;
    let mut global = None;
    for output in outputs {
        if output["type"] != "output" || output["name"] == "__i3" || output["active"] == false {
            continue;
        }
        let connector = output["name"].as_str()?;
        let current = output["current_workspace"].as_str()?;
        let ws = output["nodes"]
            .as_array()?
            .iter()
            .find(|w| w["type"] == "workspace" && w["name"] == current)?;
        let screen = Area::rect(&output["rect"])?;
        let work = Area::rect(&ws["rect"])?;
        if let Some(view) = front(ws) {
            let frame = Area::rect(&view["rect"])?;
            let full = view["fullscreen_mode"].as_u64().unwrap_or_default() > 0;
            if view["fullscreen_mode"] == 2 && frame.covers(screen) {
                global = Some(frame);
            }
            state.windows.push(ShellWindow {
                connector: Some(connector.to_owned()),
                fullscreen: full && frame.covers(screen),
                maximized: !full && frame.covers(work),
                focused: view["focused"] == true,
                on_top: true,
                names: names(&[
                    &view["app_id"],
                    &view["window_properties"]["class"],
                    &view["window_properties"]["instance"],
                ]),
                pid: view["pid"].as_u64().unwrap_or_default() as u32,
            });
        }
    }
    // Global fullscreen is reported under just one workspace, even when the
    // surface covers multiple outputs. Keep exactly one focused app.
    if let Some(frame) = global {
        for output in outputs {
            if output["type"] != "output" || output["name"] == "__i3" || output["active"] == false {
                continue;
            }
            let name = output["name"].as_str()?;
            if !frame.covers(Area::rect(&output["rect"])?) {
                continue;
            }
            if !state.windows.iter().any(|w| w.connector.as_deref() == Some(name) && w.fullscreen) {
                state.windows.retain(|w| w.connector.as_deref() != Some(name));
                state.windows.push(ShellWindow {
                    connector: Some(name.into()),
                    fullscreen: true,
                    on_top: true,
                    ..Default::default()
                });
            }
        }
    }
    Some(state)
}

/// Each container's focus stack is most-recent first, including on unfocused
/// outputs. Only leaves are windows (workspaces also have fullscreen_mode=1).
fn front(node: &Value) -> Option<&Value> {
    let children = |key: &str| node[key].as_array().into_iter().flatten();
    let all = children("floating_nodes").chain(children("nodes"));
    if all.clone().next().is_none() {
        return (matches!(node["type"].as_str(), Some("con" | "floating_con")) && node["visible"] == true).then_some(node);
    }
    for id in node["focus"].as_array()? {
        if let Some(child) = all.clone().find(|c| c["id"] == *id)
            && let Some(view) = front(child)
        {
            return Some(view);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_a_visible_leaf_on_the_current_workspace_can_hide_the_output() {
        let mut tree: Value = serde_json::from_str(include_str!("../../tests/fixtures/sway.json")).unwrap();
        let state = parse(&tree).unwrap();
        assert_eq!(state.windows.len(), 1);
        let w = &state.windows[0];
        assert_eq!(w.connector.as_deref(), Some("HEADLESS-2"));
        assert!(w.fullscreen && w.on_top && w.focused && !w.maximized);
        assert_eq!(w.names, ["test-window"]);
        let ws = &mut tree["nodes"][1]["nodes"][0];
        ws["nodes"][0]["fullscreen_mode"] = json!(0);
        ws["nodes"][0]["focused"] = json!(false);
        assert!(parse(&tree).unwrap().windows[0].maximized);
        let ws = &mut tree["nodes"][1]["nodes"][0];
        ws["floating_nodes"] = json!([{"id":12,"type":"floating_con","focused":true,"visible":true,
          "rect":{"x":50,"y":0,"width":200,"height":150},"window_properties":{"class":"Editor"}}]);
        ws["focus"] = json!([12, 7]);
        let s = parse(&tree).unwrap();
        assert!(s.windows[0].focused && !s.windows[0].maximized);
        assert_eq!(s.windows[0].names, ["editor"]);
        tree["nodes"][1]["nodes"][0]["floating_nodes"][0]["visible"] = json!(false);
        assert!(parse(&tree).unwrap().windows[0].maximized);
    }

    #[test]
    fn global_fullscreen_covers_both_outputs_with_one_focused_app() {
        let mut tree: Value = serde_json::from_str(include_str!("../../tests/fixtures/sway.json")).unwrap();
        let view = &mut tree["nodes"][1]["nodes"][0]["nodes"][0];
        view["fullscreen_mode"] = json!(2);
        view["rect"]["width"] = json!(2560);
        let state = parse(&tree).unwrap();
        assert_eq!(state.windows.len(), 2);
        assert!(state.windows.iter().all(|w| w.fullscreen && w.on_top));
        assert_eq!(state.windows.iter().filter(|w| w.focused).count(), 1);
    }

    #[test]
    fn oversized_ipc_reply_is_rejected_before_allocating() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.write_all(b"i3-ipc\xff\xff\xff\xff\0\0\0\0").unwrap();
        assert!(receive(&mut client).is_none());
    }
}
