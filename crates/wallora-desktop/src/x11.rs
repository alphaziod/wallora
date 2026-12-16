//! The screens of an X11 server, read with RandR, and the changes to them.
//!
//! RandR tells a client when the screens change (one plugged in or out, moved, turned or
//! resized), so the reader follows them without watching them itself. A server that sends no
//! notification is read again now and then.

use crate::screens::Screen;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::randr::{self, ConnectionExt};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// How long the watcher waits before reading the screens again when the server sends no
/// notification.
const FALLBACK_WAIT: Duration = Duration::from_secs(2);

/// The screens of an X server, and the changes to them.
pub struct Screens {
    /// The screens as they were read last.
    current: Arc<Mutex<Vec<Screen>>>,
    /// How many times the screens changed.
    version: Arc<AtomicU64>,
    /// Set when the watcher must stop.
    stop: Arc<AtomicBool>,
}

impl Screens {
    /// The screens of the X server of `$DISPLAY` (or the given one), and a watcher of their
    /// changes. None when the server cannot be reached.
    pub fn connect(display: Option<&str>) -> Option<Self> {
        let (conn, screen) = connect(display)?;
        let root = conn.setup().roots.get(screen)?.root;
        // Older servers only expose CRTCs. RandR 1.5 also has named logical monitors.
        let version = conn.randr_query_version(1, 5).ok()?.reply().ok()?;
        let monitors = (version.major_version, version.minor_version) >= (1, 5);
        let version = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        // The server sends a notification when the screens change; a server that does not
        // (or one without RandR) is read again now and then.
        let mut mask = randr::NotifyMask::SCREEN_CHANGE | randr::NotifyMask::CRTC_CHANGE | randr::NotifyMask::OUTPUT_CHANGE;
        if monitors {
            mask |= randr::NotifyMask::RESOURCE_CHANGE;
        }
        let _ = conn
            .randr_select_input(root, mask)
            .ok()
            .and_then(|c| c.check().ok());
        let current = Arc::new(Mutex::new(read(&conn, root, monitors)?));
        let (thread_current, thread_version, thread_stop) = (current.clone(), version.clone(), stop.clone());
        std::thread::spawn(move || loop {
            if thread_stop.load(Ordering::Relaxed) {
                break;
            }
            // Drain bursts and wake periodically even after a successful subscription:
            // some servers send no notification for SetMonitor or DeleteMonitor.
            let mut changed = false;
            loop {
                match conn.poll_for_event() {
                    Ok(Some(event)) => changed |= is_change(&event),
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
            if !changed {
                let mut fd = libc::pollfd { fd: conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
                // SAFETY: fd holds one initialized pollfd and conn owns its descriptor throughout.
                if unsafe { libc::poll(&mut fd, 1, FALLBACK_WAIT.as_millis() as i32) } != 0 {
                    continue;
                }
            }
            if thread_stop.load(Ordering::Relaxed) {
                break;
            }
            let Some(screens) = read(&conn, root, monitors) else { continue };
            let mut current = thread_current.lock().unwrap();
            if *current != screens {
                *current = screens;
                thread_version.fetch_add(1, Ordering::Relaxed);
            }
        });
        Some(Self { current, version, stop })
    }

    /// The screens, as they were read last.
    pub fn screens(&self) -> Vec<Screen> {
        self.current.lock().unwrap().clone()
    }

    /// How many times the screens changed since the watcher started.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }
}

impl Drop for Screens {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Whether the event says the screens changed.
fn is_change(event: &x11rb::protocol::Event) -> bool {
    matches!(event, x11rb::protocol::Event::RandrScreenChangeNotify(_) | x11rb::protocol::Event::RandrNotify(_))
}

/// The X server of `$DISPLAY` (or the given one), and its screen.
fn connect(display: Option<&str>) -> Option<(RustConnection, usize)> {
    let display = match display {
        Some(d) => d.to_string(),
        None => std::env::var("DISPLAY").ok()?,
    };
    x11rb::connect(Some(&display)).ok().or_else(|| crate::connect_abstract(&display))
}

/// The screens of an X server, as RandR lays them out.
fn read(conn: &RustConnection, root: u32, monitors: bool) -> Option<Vec<Screen>> {
    let resources = conn.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
    // Explicit monitors may split one CRTC or span several. Keep the ordinary
    // CRTCs for everything else, including their rotation and refresh rate.
    let mut out = Vec::new();
    let mut covered = Vec::new();
    if monitors {
        let reply = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
        for m in reply.monitors.iter().filter(|m| !m.automatic && m.width > 0 && m.height > 0) {
            let name = conn.get_atom_name(m.name).ok()?.reply().ok()?.name;
            covered.extend_from_slice(&m.outputs);
            out.push(Screen::new(
                String::from_utf8_lossy(&name),
                [f64::from(m.x), f64::from(m.y), f64::from(m.width), f64::from(m.height)],
                (m.width.into(), m.height.into()), 1.0, 0, m.primary, None,
            ));
        }
    }
    let primary = conn.randr_get_output_primary(root).ok().and_then(|c| c.reply().ok()).map(|r| r.output).unwrap_or(0);
    for crtc in &resources.crtcs {
        let info = conn.randr_get_crtc_info(*crtc, resources.config_timestamp).ok()?.reply().ok()?;
        // A mode change raced this read. Keep the last complete snapshot until the next one.
        if info.status != randr::SetConfig::SUCCESS {
            return None;
        }
        if info.outputs.iter().any(|o| covered.contains(o)) {
            continue;
        }
        // A CRTC with no screen on it (the desktop is on another one).
        if info.width == 0 || info.height == 0 {
            continue;
        }
        let mode = resources.modes.iter().find(|m| m.id == info.mode);
        // The mode's size is the panel's; the CRTC's is the one it shows, turned.
        let panel = mode.map(|m| (u32::from(m.width), u32::from(m.height))).unwrap_or((u32::from(info.width), u32::from(info.height)));
        let connector = if let Some(&output) = info.outputs.first() {
            let output = conn.randr_get_output_info(output, resources.config_timestamp).ok()?.reply().ok()?;
            if output.status != randr::SetConfig::SUCCESS {
                return None;
            }
            String::from_utf8_lossy(&output.name).trim().to_string()
        } else {
            String::new()
        };
        let connector = if connector.is_empty() { format!("CRTC-{crtc}") } else { connector };
        out.push(Screen::new(
            connector,
            [f64::from(info.x), f64::from(info.y), f64::from(info.width), f64::from(info.height)],
            panel,
            1.0,
            transform(info.rotation),
            info.outputs.contains(&primary),
            mode.and_then(refresh),
        ));
    }
    Some(out)
}

/// The way a screen is turned, in the numbers mutter uses: 0 normal, 1 = 90°, 2 = 180°,
/// 3 = 270°, and 4 and more for a flipped screen.
fn transform(rotation: randr::Rotation) -> u64 {
    let bits = u16::from(rotation);
    // RandR's rotations: 0, 90, 180 and 270 degrees (the bits 1, 2, 4 and 8).
    let angle = match bits & 0x0f {
        2 => 1,
        4 => 2,
        8 => 3,
        _ => 0,
    };
    angle + if bits & 0x30 != 0 { 4 } else { 0 }
}

/// The refresh rate of a mode, in hertz.
fn refresh(mode: &randr::ModeInfo) -> Option<f64> {
    let period = f64::from(mode.htotal) * f64::from(mode.vtotal);
    if period <= 0.0 {
        return None;
    }
    let flags = u32::from(mode.mode_flags);
    let hz = f64::from(mode.dot_clock)
        / period
        * if flags & u32::from(randr::ModeFlag::INTERLACE) != 0 { 2.0 } else { 1.0 }
        / if flags & u32::from(randr::ModeFlag::DOUBLE_SCAN) != 0 { 2.0 } else { 1.0 };
    (hz.is_finite() && hz > 0.0).then_some(hz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_is_read_as_mutter_numbers_it() {
        // RandR's rotations: 0, 90, 180 and 270 degrees, and the two reflections.
        assert_eq!(transform(randr::Rotation::ROTATE0), 0);
        assert_eq!(transform(randr::Rotation::ROTATE90), 1);
        assert_eq!(transform(randr::Rotation::ROTATE180), 2);
        assert_eq!(transform(randr::Rotation::ROTATE270), 3);
        // A reflected screen is turned too: the flip is 4 and more.
        assert_eq!(transform(randr::Rotation::REFLECT_X), 4);
        assert_eq!(transform(randr::Rotation::ROTATE90 | randr::Rotation::REFLECT_X), 5);
        assert_eq!(transform(randr::Rotation::ROTATE270 | randr::Rotation::REFLECT_Y), 7);
    }

    #[test]
    fn the_refresh_rate_of_a_mode_is_read() {
        // 1920×1080 at 60 Hz: 148.5 MHz over 2200 × 1125 pixels.
        let mode = randr::ModeInfo {
            id: 1,
            width: 1920,
            height: 1080,
            dot_clock: 148_500_000,
            htotal: 2200,
            vtotal: 1125,
            mode_flags: randr::ModeFlag::default(),
            ..Default::default()
        };
        let hz = refresh(&mode).unwrap();
        assert!((hz - 60.0).abs() < 0.01, "{hz} Hz");
        // A mode with no timing says nothing.
        let mode = randr::ModeInfo { htotal: 0, vtotal: 0, ..mode };
        assert_eq!(refresh(&mode), None);
    }
}
