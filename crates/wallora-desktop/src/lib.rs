//! Desktop integration: when the wallpaper should stop drawing.
//!
//! The wallpaper pauses, so it takes no GPU time from a game, while:
//! - a game runs through Feral GameMode (`gamemoderun %command%` in Steam, Lutris, Heroic…);
//! - the focused X11 window is fullscreen and covers a whole screen (most Proton and Wine
//!   games, under X11 desktops and under GNOME through Xwayland).
//!
//! Both are checked every two seconds on a separate thread.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Watches GameMode; `paused()` is true while at least one game uses it.
pub struct GameWatch {
    paused: Arc<AtomicBool>,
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

/// Reads whether the focused X11 window is fullscreen (EWMH `_NET_WM_STATE_FULLSCREEN`).
pub struct X11Fullscreen {
    conn: x11rb::rust_connection::RustConnection,
    root: u32,
    active: u32,
    state: u32,
    fullscreen: u32,
}

impl X11Fullscreen {
    pub fn connect() -> Option<Self> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        std::env::var_os("DISPLAY")?;
        let (conn, screen) = x11rb::connect(None).ok().or_else(connect_abstract)?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |name: &str| conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok().map(|r| r.atom);
        let active = atom("_NET_ACTIVE_WINDOW")?;
        let state = atom("_NET_WM_STATE")?;
        let fullscreen = atom("_NET_WM_STATE_FULLSCREEN")?;
        Some(Self { conn, root, active, state, fullscreen })
    }

    /// None when the X server went away.
    pub fn check(&self) -> Option<bool> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        let reply = self.conn.get_property(false, self.root, self.active, AtomEnum::WINDOW, 0, 1).ok()?.reply().ok()?;
        let Some(window) = reply.value32().and_then(|mut v| v.next()).filter(|&w| w != 0) else { return Some(false) };
        // The window may have closed since: then it is simply not fullscreen.
        let Some(states) = self.conn.get_property(false, window, self.state, AtomEnum::ATOM, 0, 32).ok().and_then(|c| c.reply().ok()) else { return Some(false) };
        Some(states.value32().is_some_and(|mut v| v.any(|a| a == self.fullscreen)))
    }
}

/// Xwayland under GNOME (inside a container) may listen only on the Linux abstract socket
/// `@/tmp/.X11-unix/X<n>`, which x11rb does not try by itself.
#[cfg(target_os = "linux")]
fn connect_abstract() -> Option<(x11rb::rust_connection::RustConnection, usize)> {
    use std::os::linux::net::SocketAddrExt;
    use x11rb::rust_connection::{DefaultStream, RustConnection};
    let display = std::env::var("DISPLAY").ok()?;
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
fn connect_abstract() -> Option<(x11rb::rust_connection::RustConnection, usize)> {
    None
}

impl GameWatch {
    pub fn start() -> Self {
        let paused = Arc::new(AtomicBool::new(false));
        let flag = paused.clone();
        std::thread::spawn(move || {
            let mut x11 = X11Fullscreen::connect();
            loop {
                let gamemode = gamemode_clients().is_some_and(|n| n > 0);
                let fullscreen = match x11.as_ref().map(X11Fullscreen::check) {
                    Some(Some(f)) => f,
                    Some(None) => {
                        x11 = None;
                        false
                    }
                    None => false,
                };
                let game = gamemode || fullscreen;
                if flag.swap(game, Ordering::Relaxed) != game {
                    let why = if gamemode { "GameMode" } else { "fullscreen window" };
                    println!("{}", if game { format!("game running ({why}): wallpaper paused") } else { "game over: wallpaper playing".into() });
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Self { paused }
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_busctl_output() {
        assert_eq!(parse_client_count("i 0\n"), Some(0));
        assert_eq!(parse_client_count("i 2"), Some(2));
        assert_eq!(parse_client_count("Failed to get property"), None);
    }
}
