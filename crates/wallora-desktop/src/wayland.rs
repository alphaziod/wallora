//! Native window queries for layer-shell playback and the foreground switcher.
mod hyprland;
mod kwin;
mod sway;

use crate::{gnome::ShellState, niri, session};
use serde_json::Value;
use std::{env, os::unix::net::UnixStream, path::Path, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Niri,
    Sway,
    Hyprland,
    Plasma,
}

impl Desktop {
    pub fn current() -> Option<Self> {
        // A nested compositor may inherit a parent socket. Prefer its declared desktop.
        match session::desktop_name() {
            Some("KDE Plasma") if session::display_server() == Some("Wayland") => Some(Self::Plasma),
            Some("Hyprland") => Some(Self::Hyprland),
            Some("Sway") => Some(Self::Sway),
            Some("niri") => Some(Self::Niri),
            None if niri::socket().is_some() => Some(Self::Niri),
            None if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() => Some(Self::Hyprland),
            None if env::var_os("SWAYSOCK").is_some() => Some(Self::Sway),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Niri => "niri",
            Self::Sway => "Sway",
            Self::Hyprland => "Hyprland",
            Self::Plasma => "KWin",
        }
    }

    pub fn checks_work_area(self) -> bool {
        self != Self::Niri
    }

    /// None means unknown. A successful query with no focus is a different result.
    pub fn state(self) -> Option<ShellState> {
        match self {
            Self::Niri => niri::state(&niri::socket()?),
            Self::Sway => sway::state(),
            Self::Hyprland => hyprland::state(),
            Self::Plasma => kwin::state(),
        }
    }
}

pub(crate) use sway::Events;
const LIMIT: usize = 8 * 1024 * 1024;

fn connect(path: &Path) -> Option<UnixStream> {
    let stream = UnixStream::connect(path).ok()?;
    let timeout = Some(Duration::from_millis(400));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    Some(stream)
}

fn names(values: &[&Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[derive(Clone, Copy)]
struct Area(f64, f64, f64, f64);

impl Area {
    fn rect(v: &Value) -> Option<Self> {
        Some(Self(
            v["x"].as_f64()?,
            v["y"].as_f64()?,
            v["width"].as_f64()?,
            v["height"].as_f64()?,
        ))
    }

    fn covers(self, area: Self) -> bool {
        let Self(x, y, w, h) = self;
        let Self(left, top, width, height) = area;
        // A compositor may round the two logical edges separately at fractional scale.
        width > 1.0
            && height > 1.0
            && w > 0.0
            && h > 0.0
            && x <= left + 1.0
            && y <= top + 1.0
            && x + w >= left + width - 1.0
            && y + h >= top + height - 1.0
    }
}
