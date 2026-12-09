//! What the tests of this crate share: the fake shell, a stand-in for GNOME Shell that
//! owns the extension's name on the bus of the test and sends the signals the test asks
//! for.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The fake shell: it owns the names of `WALLORA_FAKE_NAMES`, answers `GetState`, and
/// sends the signals written on its standard input.
const FAKE: &str = include_str!("../fake_shell.py");

/// The fake shell, on the bus of the test, owning `names` and answering `state`.
pub struct Fake {
    child: Child,
}

impl Fake {
    /// Starts the fake and waits for it to own its names.
    pub fn start(names: &[&str], state: &str) -> Self {
        Self::start_with(names, state, None)
    }

    /// The fake, owning `names`, answering `state`, and answering mutter's
    /// `GetCurrentState` with the file `current` (when the test gave one).
    pub fn start_with(names: &[&str], state: &str, current: Option<&std::path::Path>) -> Self {
        Self::spawn(names, state, current, &[], true)
    }

    /// The fake that gives `name` up when it is asked for its state, and answers only
    /// once another connection owns the name: the name changes hands while the answer is read.
    #[allow(dead_code)] // one test binary uses it; the others include this module too
    pub fn start_handing_over(names: &[&str], state: &str, name: &str) -> Self {
        Self::spawn(names, state, None, &[("WALLORA_FAKE_HAND_OVER", name)], true)
    }

    /// The fake that takes its names as soon as they are free, without the caller waiting for
    /// it: an impostor waiting for the shell to give the name up.
    #[allow(dead_code)] // one test binary uses it; the others include this module too
    pub fn start_waiting(names: &[&str], state: &str) -> Self {
        Self::spawn(names, state, None, &[("WALLORA_FAKE_WAIT_NAME", "1")], false)
    }

    /// The fake itself: `env` is added to its own, and it says when its names are taken
    /// unless the caller does not wait for it.
    fn spawn(names: &[&str], state: &str, current: Option<&std::path::Path>, env: &[(&str, &str)], wait_ready: bool) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("wallora-fake-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).expect("the fake's folder");
        let script = dir.join("fake_shell.py");
        std::fs::write(&script, FAKE).expect("the fake's script");
        let mut command = Command::new("python3");
        command
            .arg(&script)
            .env("WALLORA_FAKE_NAMES", names.join(","))
            .env("WALLORA_FAKE_STATE", state)
            .env("WALLORA_FAKE_CURRENT", current.map(|p| p.display().to_string()).unwrap_or_default());
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("python3");
        if wait_ready {
            // The names are taken when the fake's loop runs: it says so.
            let mut ready = String::new();
            BufReader::new(child.stdout.take().expect("the fake's answer")).read_line(&mut ready).expect("the fake's answer");
            assert!(ready.contains("ready"), "the fake did not take its names: {ready}");
        }
        Self { child }
    }

    /// Sends a signal to the fake: the line is the payload of a `Pointer` signal, a line
    /// starting with `!Member ` names another member of the extension's interface, and a
    /// line starting with `@` names a signal of mutter's display configuration.
    pub fn send(&mut self, payload: &str) {
        let mut stdin = self.child.stdin.take().expect("the fake's input");
        stdin.write_all(format!("{payload}\n").as_bytes()).expect("the fake's input");
        stdin.flush().expect("the fake's input");
        self.child.stdin = Some(stdin);
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
