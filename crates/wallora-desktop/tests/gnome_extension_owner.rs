//! The extension's name on the bus: only the state and the pointer of GNOME Shell itself
//! are read. A fake shell and an impostor stand in for the two on a private session bus
//! (`dbus-run-session`), so the test never touches the user's own bus and needs no
//! extension. The fake is a small Python script (PyGObject); without it the test says so
//! and moves on.

mod common;

use common::Fake;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wallora_desktop::gnome::{self, PointerSource, PointerState};

/// The state the fake answers with: a window of its own, and the two flags the client reads.
const STATE: &str = r#"{"monitors":[],"windows":[{"monitor":0,"wmclass":"Shell"}],"pointer":true,"relay":true}"#;

/// The state of an impostor: it must never be read.
const FORGED: &str = r#"{"monitors":[],"windows":[{"monitor":0,"wmclass":"Impostor"}],"pointer":true,"relay":true}"#;

fn command_v(tool: &str) -> bool {
    Command::new("sh").arg("-c").arg(format!("command -v {tool} >/dev/null")).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Whether python3 can speak D-Bus (the fake shell needs it).
fn python_speaks_dbus() -> bool {
    Command::new("python3").arg("-c").arg("import gi; gi.require_version('Gio', '2.0')").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// The private bus the inner test runs on.
fn private_bus() -> String {
    std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("the private bus's address")
}

/// Whether the inner test runs on a private bus (the marker).
fn inner() -> bool {
    std::env::var("WALLORA_OWNER_INNER").as_deref() == Ok("1")
}

#[test]
fn only_the_shell_state_and_pointer_are_read() {
    for tool in ["dbus-run-session", "busctl", "python3"] {
        if !command_v(tool) {
            println!("skipped: {tool} is missing, the owner of the name cannot be exercised");
            return;
        }
    }
    if !python_speaks_dbus() {
        println!("skipped: python3 has no PyGObject, the fake shell cannot be built");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    for test in [
        "inner_the_shell_state_is_read",
        "inner_the_shell_pointer_is_relayed",
        "inner_another_process_state_is_refused",
        "inner_another_process_signal_is_refused",
        "inner_a_state_read_while_the_name_changed_hands_is_refused",
    ] {
        let status = Command::new("dbus-run-session")
            .arg("--")
            .arg(&exe)
            .arg("--exact")
            .arg(test)
            .env("WALLORA_OWNER_INNER", "1")
            .status()
            .expect("dbus-run-session");
        assert!(status.success(), "the owner test failed on the private bus: {test}");
    }
}

/// Only ever entered through `dbus-run-session` (the marker): the name of the extension
/// must never be taken on a user's own session bus.
#[test]
fn inner_the_shell_state_is_read() {
    if !inner() {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = private_bus();
    // The extension loaded by GNOME Shell owns the name, and the shell owns its own.
    let _shell = Fake::start(&["org.gnome.Shell", "org.wallora.Shell"], STATE);
    let mut known = Vec::new();
    let state = gnome::shell_windows(&bus, &mut known).expect("the shell's state is read");
    assert!(state.windows.iter().any(|w| w.names == ["shell".to_string()]), "the shell's window is missing: {state:?}");
    assert!(gnome::extension_relays(&bus), "the shell's relay was refused");
    assert!(gnome::extension_feeds_pointer(&bus), "the shell's pointer was refused");
}

/// The shell's own pointer signal reaches the watcher.
#[test]
fn inner_the_shell_pointer_is_relayed() {
    if !inner() {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = private_bus();
    let mut shell = Fake::start(&["org.gnome.Shell", "org.wallora.Shell"], STATE);
    let source = PointerSource::start(&bus).expect("the watcher starts");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !source.received() {
        shell.send(r#"{"x":12,"y":34}"#);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(source.received(), "the shell's pointer never arrived");
    assert_eq!(source.state(), PointerState { position: Some([12.0, 34.0]), left: false, right: false });
}

/// Another process of the session took the name first: its state must not be read.
#[test]
fn inner_another_process_state_is_refused() {
    if !inner() {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = private_bus();
    // The shell is there, but the impostor holds the extension's name.
    let _shell = Fake::start(&["org.gnome.Shell"], STATE);
    let _impostor = Fake::start(&["org.wallora.Shell"], FORGED);
    let mut known = Vec::new();
    assert!(gnome::shell_windows(&bus, &mut known).is_none(), "the impostor's state was read");
    assert!(!gnome::extension_relays(&bus), "the impostor's relay was believed");
    assert!(!gnome::extension_feeds_pointer(&bus), "the impostor's pointer was believed");
    assert!(PointerSource::start(&bus).is_none(), "the pointer relay was started for the impostor");
}

/// The name changes hands while the state is read (the shell gives it up, another process
/// takes it): the answer that was coming must be thrown away.
#[test]
fn inner_a_state_read_while_the_name_changed_hands_is_refused() {
    if !inner() {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = private_bus();
    // The shell owns the name when the client checks it, and gives it up when the state is
    // asked for; the impostor takes it, and only then does the shell answer.
    let _shell = Fake::start_handing_over(&["org.gnome.Shell", "org.wallora.Shell"], STATE, "org.wallora.Shell");
    let _impostor = Fake::start_waiting(&["org.wallora.Shell"], FORGED);
    std::thread::sleep(Duration::from_millis(300));
    let mut known = Vec::new();
    assert!(gnome::shell_windows(&bus, &mut known).is_none(), "a state read while the name changed hands was believed");
    assert!(!gnome::extension_relays(&bus), "a relay read while the name changed hands was believed");
    assert!(!gnome::extension_feeds_pointer(&bus), "a pointer read while the name changed hands was believed");
}

/// The name is the shell's, but another process sends the signal: it must not be relayed.
#[test]
fn inner_another_process_signal_is_refused() {
    if !inner() {
        println!("skipped: only run on the private bus (through the outer test)");
        return;
    }
    let bus = private_bus();
    let _shell = Fake::start(&["org.gnome.Shell", "org.wallora.Shell"], STATE);
    let mut forger = Fake::start(&[], STATE);
    let source = PointerSource::start(&bus).expect("the watcher starts");
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        forger.send(r#"{"x":10,"y":20}"#);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!source.received(), "the forged pointer was relayed");
    assert_eq!(source.state(), PointerState::default());
}
