//! A real X server (here Xvfb, as under Openbox, i3 or Xfce) shows every window of the desktop
//! to Wallora: there, a game's window says whether it shows, and GameMode must not pause the
//! wallpaper for a game that is minimized or left with Alt+Tab. The test runs its own Xvfb on a
//! free display (never the user's); without Xvfb it says so and moves on.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use wallora_desktop::X11Windows;

// Keep each temporary display alive until its last assertion. Starting and
// killing three Xvfb instances concurrently can race socket creation and cleanup.
static DISPLAY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Server(std::process::Child);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn with_display(test: impl FnOnce(&str)) {
    let _guard = DISPLAY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(child) = Command::new("Xvfb")
        .args(["-displayfd", "1", "-nolisten", "tcp", "-noreset", "-screen", "0", "800x480x24"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
    else {
        println!("skipped: Xvfb is missing");
        return;
    };
    let mut server = Server(child);
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let display = format!(":{}", line.trim().parse::<u16>().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while x11rb::connect(Some(&display)).is_err() {
        assert!(server.0.try_wait().unwrap().is_none(), "Xvfb exited before accepting connections");
        assert!(std::time::Instant::now() < deadline, "Xvfb did not accept connections on {display}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    test(&display);
}

#[test]
fn a_real_x_server_shows_the_whole_desktop() {
    with_display(|display| {
        let windows = X11Windows::connect(Some(display));
        assert_eq!(windows.as_ref().map(X11Windows::sees_whole_desktop), Some(true));
    });
}

/// A server without DPMS (Xvfb has none) never says the screens sleep.
#[test]
fn a_server_without_dpms_never_says_asleep() {
    with_display(|display| {
        let windows = X11Windows::connect(Some(display));
        assert_eq!(windows.as_ref().map(X11Windows::screens_asleep), Some(None));
    });
}

/// Xvfb can add a named monitor without changing any CRTC or sending a notification.
#[test]
fn logical_monitors_come_and_go_without_a_mode_change() {
    use std::time::{Duration, Instant};
    use wallora_desktop::screens::Watcher;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::{ConnectionExt as _, MonitorInfo};
    use x11rb::protocol::xproto::ConnectionExt as _;

    with_display(|display| {
        let (conn, index) = x11rb::connect(Some(display)).unwrap();
        let root = conn.setup().roots[index].root;
        if conn.randr_query_version(1, 5).unwrap().reply().unwrap().minor_version < 5 {
            println!("skipped: Xvfb lacks RandR 1.5");
            return;
        }
        let mut watcher = Watcher::x11(Some(display)).unwrap();
        let original = watcher.screens().to_vec();
        let name = conn.intern_atom(false, b"RIGHT").unwrap().reply().unwrap().atom;
        let monitor = MonitorInfo {
            name, primary: false, automatic: false, x: 480, y: 0, width: 320, height: 480,
            width_in_millimeters: 100, height_in_millimeters: 150, outputs: Vec::new(),
        };
        let next = |watcher: &mut Watcher| {
            let until = Instant::now() + Duration::from_secs(6);
            loop {
                if let Some(diff) = watcher.poll() {
                    return diff;
                }
                assert!(Instant::now() < until, "no RandR change: {:?}", watcher.screens());
                std::thread::sleep(Duration::from_millis(40));
            }
        };
        conn.randr_set_monitor(root, monitor).unwrap().check().unwrap();
        let added = next(&mut watcher).added;
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].connector, "RIGHT");
        assert_eq!(added[0].logical, [480.0, 0.0, 320.0, 480.0]);
        conn.randr_delete_monitor(root, name).unwrap().check().unwrap();
        assert_eq!(next(&mut watcher).removed, added);
        assert_eq!(watcher.screens(), original);
    });
}
