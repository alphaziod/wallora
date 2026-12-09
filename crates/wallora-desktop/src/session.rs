//! Session hints used by diagnostic tools without exposing environment values.

use std::{os::fd::AsRawFd, os::unix::net::UnixStream, path::PathBuf};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt},
};

pub fn display_server() -> Option<&'static str> {
    match std::env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("wayland") => Some("Wayland"),
        Ok("x11") => Some("X11"),
        // An empty variable is no display: Wallora's own launcher starts the X11 player with
        // `WAYLAND_DISPLAY=` (so that it talks X11), and the player took that for Wayland.
        _ if set("WAYLAND_DISPLAY") => Some("Wayland"),
        _ if set("DISPLAY") => Some("X11"),
        _ => None,
    }
}

fn set(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|v| !v.is_empty())
}

pub fn desktop_name() -> Option<&'static str> {
    static DESKTOP: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *DESKTOP.get_or_init(|| {
        let declared = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP"]
            .iter()
            .filter_map(|key| std::env::var(key).ok())
            .find_map(|names| names.split(':').find_map(known_desktop));
        match display_server() {
            Some("Wayland") => declared.or_else(wayland_desktop),
            Some("X11") => declared.or_else(x11_desktop),
            _ => declared,
        }
    })
}

fn known_desktop(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "gnome" | "gnome-classic" | "gnome-shell" => "GNOME",
        "kde" | "plasma" | "kwin" | "kwin_wayland" | "kwin_x11" => "KDE Plasma",
        "niri" => "niri",
        "sway" => "Sway",
        "hyprland" => "Hyprland",
        "xfce" | "xfwm4" => "Xfce",
        "openbox" => "Openbox",
        "i3" => "i3",
        "cinnamon" | "x-cinnamon" => "Cinnamon",
        "mate" | "marco" => "MATE",
        "lxde" => "LXDE",
        "lxqt" => "LXQt",
        "wayfire" => "Wayfire",
        "labwc" => "labwc",
        "weston" => "Weston",
        "cosmic" | "cosmic-comp" => "COSMIC",
        "pantheon" | "gala" => "Pantheon",
        "budgie" => "Budgie",
        _ => return None,
    })
}

fn wayland_desktop() -> Option<&'static str> {
    // When the declaration is missing, identify the process serving this client socket.
    // Looking for compositor process names globally would misidentify nested sessions.
    let socket = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").filter(|v| !v.is_empty())?);
    let path = if socket.is_absolute() {
        socket
    } else {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(socket)
    };
    let stream = UnixStream::connect(path).ok()?;
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let expected = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let mut size = expected;
    // The local socket owns its descriptor, and credentials holds exactly the input buffer size.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 || size != expected {
        return None;
    }
    let pid = unsafe { credentials.assume_init() }.pid;
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    known_desktop(&name)
}

fn x11_desktop() -> Option<&'static str> {
    let display = std::env::var("DISPLAY").ok()?;
    if !(display.starts_with(':') || display.starts_with("unix:")) {
        return None;
    }
    let (connection, index) = x11rb::connect(Some(&display)).ok()?;
    let root = connection.setup().roots.get(index)?.root;
    let check = connection
        .intern_atom(true, b"_NET_SUPPORTING_WM_CHECK")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let value = connection
        .get_property(false, root, check, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let manager = value.value32()?.next()?;
    let name = connection
        .intern_atom(true, b"_NET_WM_NAME")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let value = connection
        .get_property(false, manager, name, AtomEnum::ANY, 0, 64)
        .ok()?
        .reply()
        .ok()?
        .value;
    known_desktop(std::str::from_utf8(&value).ok()?)
}
