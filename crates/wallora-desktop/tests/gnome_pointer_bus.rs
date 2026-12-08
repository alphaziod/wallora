//! The extension's pointer relay, against a real D-Bus: the watcher and an emitter the size
//! of the extension's signals run on a private session bus (`dbus-run-session`), so the test
//! never touches the user's own bus and needs no extension. The tools it needs are part of
//! every dbus installation; without them the test says so and moves on.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wallora_desktop::gnome::{PointerSource, PointerState};

fn command_v(tool: &str) -> bool {
    Command::new("sh").arg("-c").arg(format!("command -v {tool} >/dev/null")).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn pointer_signals_reach_the_watcher() {
    for tool in ["dbus-run-session", "dbus-send", "dbus-monitor"] {
        if !command_v(tool) {
            println!("skipped: {tool} is missing, the relay cannot be exercised");
            return;
        }
    }
    let exe = std::env::current_exe().unwrap();
    let status = Command::new("dbus-run-session")
        .arg("--")
        .arg(exe)
        .arg("--exact").arg("inner_pointer_relay")
        .env("WALLORA_POINTER_INNER", "1")
        .status()
        .expect("dbus-run-session");
    assert!(status.success(), "the relay test failed on the private bus");
}

/// Only ever entered through `dbus-run-session` (the marker): emitting `org.wallora.Shell`
/// signals must not happen on a user's own session bus.
#[test]
fn inner_pointer_relay() {
    if std::env::var("WALLORA_POINTER_INNER").as_deref() != Ok("1") {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("the private bus's address");
    let source = PointerSource::start(&bus).expect("the watcher starts on the private bus");
    // An old extension sends nothing: until a signal arrives the state stays unknown.
    assert_eq!(source.state(), PointerState::default());

    let emitter = std::thread::spawn(|| {
        // An unrelated signal first (same interface, another member): the watcher must let it pass.
        let pass = Command::new("dbus-send").arg("--session").arg("--type=signal")
            .arg("/org/wallora/Shell").arg("org.wallora.Shell.Other").arg(r#"string:"{}""#)
            .status().map(|s| s.success()).unwrap_or(false);
        assert!(pass, "dbus-send (other member) failed");
        for json in [r#"{"x":10,"y":20}"#, r#"{"x":30,"y":40,"left":true}"#, r#"{"x":50,"y":60,"right":true}"#] {
            let pass = Command::new("dbus-send").arg("--session").arg("--type=signal")
                .arg("/org/wallora/Shell").arg("org.wallora.Shell.Pointer").arg(format!("string:{json}"))
                .status().map(|s| s.success()).unwrap_or(false);
            assert!(pass, "dbus-send failed");
            std::thread::sleep(Duration::from_millis(150));
        }
    });
    // Only the latest state is kept (the player reads it once per frame): it must end on the
    // last signal, buttons included, within a few seconds of it.
    let deadline = Instant::now() + Duration::from_secs(5);
    let want = PointerState { position: Some([50.0, 60.0]), left: false, right: true };
    while Instant::now() < deadline && source.state() != want {
        std::thread::sleep(Duration::from_millis(10));
    }
    emitter.join().unwrap();
    assert_eq!(source.state(), want, "the last pointer signal never reached the watcher");
    assert!(source.received());
    // Stopping the watcher kills its dbus-monitor: starting another one must work at once. The
    // new watcher subscribes in its own time (it is a process of its own), so the signal is
    // repeated until it shows — as the extension repeats the pointer's position.
    drop(source);
    let again = PointerSource::start(&bus).expect("the watcher starts again");
    assert!(!again.received());
    let send = |json: &str| {
        Command::new("dbus-send").arg("--session").arg("--type=signal")
            .arg("/org/wallora/Shell").arg("org.wallora.Shell.Pointer").arg(format!("string:{json}"))
            .status().map(|s| s.success()).unwrap_or(false)
    };
    let want_again = PointerState { position: Some([1.0, 2.0]), left: true, right: false };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !again.received() {
        assert!(send(r#"{"x":1,"y":2,"left":true}"#), "dbus-send after restart failed");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(again.received(), "a restarted watcher receives nothing");
    assert_eq!(again.state(), want_again);
    // A signal that is not a pointer leaves the last one in place (the watcher is subscribed
    // for certain now, so this one was seen and refused).
    for json in [r#"{"left":true}"#, "not json", r#"{"x":"1","y":2}"#] {
        assert!(send(json), "dbus-send (malformed) failed");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(again.state(), want_again, "{json} must be refused");
    }
    // The monitor dies (a shell restart takes its bus down, or it stops on its own): the watcher
    // must start another one, or the cursor stays dead until the next wallpaper is applied.
    let killed = Command::new("pkill").arg("-f").arg(format!("dbus-monitor --address {bus}")).status();
    assert!(killed.map(|s| s.success()).unwrap_or(false), "the watcher's dbus-monitor could not be killed");
    let want_back = PointerState { position: Some([70.0, 80.0]), left: false, right: false };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && again.state() != want_back {
        assert!(send(r#"{"x":70,"y":80}"#), "dbus-send after the monitor died failed");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(again.state(), want_back, "the watcher did not come back after its monitor died");
}
