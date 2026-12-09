//! When a session ends, the player is restarted before the next X server is there. It must
//! start the moment that server answers, not after a whole wait: here the player is started
//! on a display that does not exist yet, and an Xvfb of its own (never the user's screen)
//! comes up on it two seconds later. Without Xvfb the test says so and moves on.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// A display number with no server and no socket.
fn free_display() -> u32 {
    (150..250).find(|n| !std::path::Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() && !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists()).expect("a free display number")
}

#[test]
fn the_player_starts_as_soon_as_its_display_answers() {
    if Command::new("Xvfb").arg("-help").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        println!("skipped: Xvfb is missing");
        return;
    }
    let dir = tempfile_dir();
    std::fs::write(dir.join("project.json"), r#"{"title":"late display","type":"scene","file":"scene.json"}"#).unwrap();
    std::fs::write(dir.join("scene.json"), r#"{"general":{"orthogonalprojection":{"width":64,"height":64}},"objects":[]}"#).unwrap();
    let n = free_display();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut player = Kill(
        Command::new(env!("CARGO_BIN_EXE_wallora-view"))
            .arg(&dir)
            .args(["--desktop", "--no-sound", "--no-pause"])
            .env("DISPLAY", format!(":{n}"))
            .env("XAUTHORITY", "/dev/null")
            .env("WAYLAND_DISPLAY", "")
            .env("WALLORA_COMPOSITOR_WAIT", "30")
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the player runs"),
    );
    let (tx, rx) = mpsc::channel();
    let out = player.0.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    std::thread::sleep(Duration::from_secs(2));
    let _xvfb = Kill(Command::new("Xvfb").args([format!(":{n}").as_str(), "-nolisten", "tcp", "-screen", "0", "320x240x24"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let up = Instant::now();
    let mut seen = Vec::new();
    let came = loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) if line.starts_with("display there after") => break true,
            Ok(line) => seen.push(line),
            Err(mpsc::RecvTimeoutError::Timeout) if up.elapsed() < Duration::from_secs(10) => {}
            Err(_) => break false,
        }
    };
    std::fs::remove_dir_all(&dir).ok();
    assert!(came, "the player must see the display within seconds of it answering, not after the whole wait; it said: {seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("display absent or not ready")), "it must say it waits: {seen:?}");
}

fn tempfile_dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("wallora-late-display-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
