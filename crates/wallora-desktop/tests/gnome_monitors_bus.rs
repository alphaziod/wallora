//! Mutter's `MonitorsChanged` signal, against a real D-Bus: the watcher and an emitter the
//! size of mutter run on a private session bus (`dbus-daemon`), so the test never
//! touches the user's own bus and needs no session. The emitter is a fake shell
//! (PyGObject): it owns mutter's name, as mutter does in a session, and answers mutter's
//! `GetCurrentState` with the screens the test gave it, so the re-reading of the screens
//! is checked against a real answer. The tools it needs are part of every dbus
//! installation; without them the test says so and moves on.

mod common;

use common::Fake;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wallora_desktop::gnome::MonitorSource;
use wallora_desktop::screens::Watcher;

/// One screen, as mutter gives it.
const ONE_SCREEN: &str = r#"{"monitors":[[["DP-1","SAM","G61SH","y"],[["1920x1080@60",1920,1080,60.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],"logical":[[0,0,1.0,0,true,["DP-1","SAM","G61SH","y"],{}]],"properties":{"layout-mode":{"type":"u","data":1}}}"#;

/// The same, with a second screen plugged in.
const TWO_SCREENS: &str = r#"{"monitors":[[["DP-1","SAM","G61SH","y"],[["1920x1080@60",1920,1080,60.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}],[["HDMI-1","ACR","XB253Q","x"],[["2560x1440@60",2560,1440,60.0,1.0,[1.0],{"is-current":{"type":"b","data":true}}]],{}]],"logical":[[0,0,1.0,0,true,["DP-1","SAM","G61SH","y"],{}],[1920,0,1.0,0,false,["HDMI-1","ACR","XB253Q","x"],{}]],"properties":{"layout-mode":{"type":"u","data":1}}}"#;

fn command_v(tool: &str) -> bool {
    Command::new("sh").arg("-c").arg(format!("command -v {tool} >/dev/null")).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Whether python3 can speak D-Bus (the fake shell needs it).
fn python_speaks_dbus() -> bool {
    Command::new("python3").arg("-c").arg("import gi; gi.require_version('Gio', '2.0')").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn the_monitors_changed_signal_is_seen() {
    for tool in ["dbus-daemon", "python3"] {
        if !command_v(tool) {
            println!("skipped: {tool} is missing, the signal cannot be exercised");
            return;
        }
    }
    if !python_speaks_dbus() {
        println!("skipped: python3 has no PyGObject, the fake shell cannot be built");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let address = format!("--address=unix:abstract=wallora-test-{}", std::process::id());
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1", &address])
        .stdout(Stdio::piped()).spawn().expect("private session bus");
    use std::io::{BufRead, BufReader};
    let mut bus = String::new();
    BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut bus).unwrap();
    let status = Command::new(exe)
        .arg("--exact").arg("inner_monitors_changed")
        .env("WALLORA_MONITORS_INNER", "1")
        .env_remove("WALLORA_GNOME_BUS")
        .env("DBUS_SESSION_BUS_ADDRESS", bus.trim())
        .status();
    let _ = daemon.kill();
    let _ = daemon.wait();
    let status = status.expect("private session test");
    assert!(status.success(), "the monitors test failed on the private bus");
}

/// Only ever entered through `dbus-daemon` (the marker): emitting mutter's signals
/// must not happen on a user's own session bus.
#[test]
fn inner_monitors_changed() {
    if std::env::var("WALLORA_MONITORS_INNER").as_deref() != Ok("1") {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("the private bus's address");
    // The screens mutter answers: one, then two.
    let dir = std::env::temp_dir().join(format!("wallora-monitors-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the state's folder");
    let state: PathBuf = dir.join("state.json");
    std::fs::write(&state, ONE_SCREEN).expect("the state");
    // The fake owns mutter's name, as mutter does in a session.
    use wallora_desktop::gnome;
    assert!(bus.starts_with("unix:abstract="));
    let names = ["org.gnome.Mutter.DisplayConfig", "org.gnome.Shell", "org.wallora.Shell", "com.feralinteractive.GameMode"];
    let mut mutter = Fake::start_with(&names, r#"{"accent":true,"relay":true}"#, Some(&state));
    assert_eq!(gnome::bus().as_deref(), Some(bus.as_str()));
    assert_eq!(wallora_desktop::gamemode_clients(), Some(2));
    assert_eq!(gnome::screens_asleep(&bus), Some(false));
    assert!(gnome::extension_relays(&bus));
    assert!(gnome::set_shell_accent(&bus, "#aabbcc"));
    assert!(gnome::set_shell_accent(&bus, ""));
    assert!(!gnome::set_shell_accent(&bus, "invalid"));
    assert!(!gnome::set_shell_accent(&bus, "#000000"));

    let source = MonitorSource::start(&bus).expect("the watcher starts on the private bus");
    // Nothing changed yet.
    assert_eq!(source.version(), 0);

    // A signal of another member is not a change of the screens.
    mutter.send("@OtherSignal");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(source.version(), 0, "another signal must not be taken for a change of the screens");

    // The screens are read: one, with its connector and its orientation.
    let mut watcher = Watcher::gnome(&bus).expect("the screens are watched");
    assert_eq!(watcher.screens().len(), 1);
    assert_eq!(watcher.screens()[0].connector, "DP-1");
    assert_eq!(watcher.screens()[0].native, (1920, 1080));
    assert_eq!(watcher.screens()[0].orientation, wallora_desktop::screens::Orientation::Landscape);
    // Nothing changed: the screens are not read again.
    assert!(watcher.poll().is_none());

    // A second screen is plugged in: mutter says so.
    std::fs::write(&state, TWO_SCREENS).expect("the state");
    mutter.send("@MonitorsChanged");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && source.version() == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(source.version() > 0, "the MonitorsChanged signal never reached the watcher");
    // The screens are read again, and the change is told.
    let diff = watcher.poll().expect("the screens changed");
    assert_eq!(diff.added.len(), 1);
    assert_eq!(diff.added[0].connector, "HDMI-1");
    assert_eq!(watcher.screens().len(), 2);
    // Nothing changed since: nothing is read again.
    assert!(watcher.poll().is_none());

    // No new winit window or resize event is needed to notice these changes.
    let scaled = TWO_SCREENS.replace("1920,0,1.0,0,false", "1920,0,1.25,0,false");
    let turned = scaled.replace("1.25,0,false", "1.25,1,false");
    for snapshot in [&scaled, &turned, ONE_SCREEN] {
        std::fs::write(&state, snapshot).unwrap();
        mutter.send("@MonitorsChanged");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !watcher.changed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let diff = watcher.poll().expect("Mutter screen update");
        if snapshot == ONE_SCREEN {
            assert_eq!(diff.removed[0].connector, "HDMI-1");
            assert_eq!(watcher.screens().len(), 1);
        } else {
            let after = &diff.changed[0].after;
            assert_eq!(after.connector, "HDMI-1");
            assert_eq!(after.scale, 1.25);
            assert_eq!(after.native, if snapshot == scaled { (2560, 1440) } else { (1440, 2560) });
        }
    }

    // A signal from another connection is not mutter's: it is refused.
    let mut other = Fake::start(&[], "{}");
    let seen = source.version();
    other.send("@MonitorsChanged");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(source.version(), seen, "a signal from another connection must be refused");

    // The watcher costs nothing while nothing changes: it waits for the signal.
    let before = cpu_ms();
    std::thread::sleep(Duration::from_secs(5));
    let cost = cpu_ms() - before;
    println!("the watcher costs {cost} ms of CPU in 5 s");
    assert!(cost < 50, "the watcher cost {cost} ms of CPU in 5 s");
}

/// The CPU time the process used, in milliseconds.
fn cpu_ms() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some((_, after)) = stat.rsplit_once(')') else { return 0 };
    let fields: Vec<u64> = after.split_whitespace().map(|f| f.parse().unwrap_or(0)).collect();
    // The fields after the command are the state (the first), then the times: utime and
    // stime are the twelfth and the thirteenth, in clock ticks (100 a second).
    (fields.get(11).copied().unwrap_or(0) + fields.get(12).copied().unwrap_or(0)) * 10
}
