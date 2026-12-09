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
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("wallora-fake-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).expect("the fake's folder");
        let script = dir.join("fake_shell.py");
        std::fs::write(&script, FAKE).expect("the fake's script");
        let mut child = Command::new("python3")
            .arg(&script)
            .env("WALLORA_FAKE_NAMES", names.join(","))
            .env("WALLORA_FAKE_STATE", state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3");
        // The names are taken when the fake's loop runs: it says so.
        let mut ready = String::new();
        BufReader::new(child.stdout.take().expect("the fake's answer")).read_line(&mut ready).expect("the fake's answer");
        assert!(ready.contains("ready"), "the fake did not take its names: {ready}");
        Self { child }
    }

    /// Sends a signal to the fake: the line is the payload of a `Pointer` signal, and a
    /// line starting with `!Member ` names another member.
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
