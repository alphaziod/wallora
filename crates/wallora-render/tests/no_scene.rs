//! A scene project with a missing scene must be refused without a panic.

use std::io::Read;
use std::process::{Command, Stdio};

/// A wallpaper folder of its own, without a `scene.json`.
fn wallpaper(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wallora-play-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), r#"{"type":"scene","file":"scene.json","title":"no scene"}"#).unwrap();
    dir
}

/// The tool on a wallpaper without a scene: it fails and says why, without panicking.
#[test]
fn a_wallpaper_without_a_scene_is_refused_without_a_panic() {
    let dir = wallpaper("no-scene");
    let mut child = Command::new(env!("CARGO_BIN_EXE_wallora-play"))
        .arg(&dir)
        .arg("--stream")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // What the tool says is read as it says it: the pipe must not fill up.
    let errors = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let mut pipe = errors;
        let mut buffer = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut buffer) {
            if n == 0 {
                break;
            }
            text.push_str(&String::from_utf8_lossy(&buffer[..n]));
        }
        text
    });
    // The tool must stop on its own: one that plays on is killed, and the test fails.
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= std::time::Duration::from_secs(30) {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the tool must stop on a wallpaper without a scene");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => panic!("cannot wait for the tool: {error}"),
        }
    };
    let errors = reader.join().unwrap();
    let written = child.stdout.take().unwrap().read(&mut [0]).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert!(!errors.contains("panicked"), "the tool must not panic: {errors}");
    assert_eq!(status.code(), Some(1), "the tool must fail: {errors}");
    assert!(errors.contains("no scene.json"), "the tool must say why it cannot play it: {errors}");
    assert_eq!(written, 0, "no frame is sent for a wallpaper that cannot be played");
}
