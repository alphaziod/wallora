//! X11 desktops (Openbox and the other window managers): the wallpaper's windows take no
//! click, so every click reaches the desktop below them — the window manager's own menus
//! (Openbox opens its menu on a right click there; a wallpaper window that took the click
//! kept it from opening). The pointer is read from the X server instead: everywhere on the
//! screens, as Wallpaper Engine sees it, with the buttons counted only when pressed on the
//! desktop (no window under the pointer).

use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ClipOrdering, ConnectionExt as _, KeyButMask};
use x11rb::rust_connection::RustConnection;

/// The pointer on the X screen: its position in the root window's pixels, and the buttons held
/// down on the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct X11Pointer {
    pub position: [i32; 2],
    pub left: bool,
    pub right: bool,
}

pub struct X11Input {
    conn: RustConnection,
    root: u32,
    ours: Vec<u32>,
}

impl X11Input {
    /// Makes `windows` (the wallpaper's own, X11 ids) let every click through, on `$DISPLAY`.
    /// None when the X server has no SHAPE extension: the windows then keep the clicks.
    pub fn start(windows: &[u32]) -> Option<Self> {
        let display = std::env::var("DISPLAY").ok()?;
        let (conn, screen) = x11rb::connect(Some(&display)).ok().or_else(|| crate::connect_abstract(&display))?;
        let root = conn.setup().roots.get(screen)?.root;
        conn.shape_query_version().ok()?.reply().ok()?;
        for &w in windows {
            // An empty input region: the window is drawn but never under the pointer.
            conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, w, 0, 0, &[]).ok()?;
        }
        conn.flush().ok()?;
        Some(Self { conn, root, ours: windows.to_vec() })
    }

    /// Where the pointer is now. None when it is on another X screen or the server went away.
    pub fn state(&self) -> Option<X11Pointer> {
        let r = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        if !r.same_screen {
            return None;
        }
        let on_desktop = r.child == x11rb::NONE || self.ours.contains(&r.child);
        Some(pointer_state(r.root_x, r.root_y, u16::from(r.mask), on_desktop))
    }
}

/// Whether a compositor runs on `$DISPLAY` (it owns `_NET_WM_CM_S<screen>`): it fades windows
/// in and out (picom does by default), so a window just shown is not yet fully drawn.
pub fn compositing() -> bool {
    let Some(display) = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty()) else { return false };
    let Some((conn, screen)) = x11rb::connect(Some(&display)).ok().or_else(|| crate::connect_abstract(&display)) else { return false };
    let name = format!("_NET_WM_CM_S{screen}");
    let Some(atom) = conn.intern_atom(false, name.as_bytes()).ok().and_then(|c| c.reply().ok()).map(|r| r.atom) else { return false };
    conn.get_selection_owner(atom).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.owner != x11rb::NONE)
}

/// The pointer from the server's answer: the buttons count only when held on the desktop (a
/// click in a window is that window's, not the wallpaper's).
pub fn pointer_state(x: i16, y: i16, mask: u16, on_desktop: bool) -> X11Pointer {
    let held = |b: KeyButMask| on_desktop && mask & u16::from(b) != 0;
    X11Pointer { position: [x.into(), y.into()], left: held(KeyButMask::BUTTON1), right: held(KeyButMask::BUTTON3) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_count_only_on_the_desktop() {
        let left = u16::from(KeyButMask::BUTTON1);
        let right = u16::from(KeyButMask::BUTTON3);
        assert_eq!(pointer_state(10, 20, left | right, true), X11Pointer { position: [10, 20], left: true, right: true });
        assert_eq!(pointer_state(10, 20, left | right, false), X11Pointer { position: [10, 20], left: false, right: false }, "a click in a window is not the wallpaper's");
        assert_eq!(pointer_state(-5, 3000, 0, true), X11Pointer { position: [-5, 3000], left: false, right: false });
    }
}
