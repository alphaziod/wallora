//! The offscreen tool on a wallpaper without a scene: the Wallpaper Engine web wallpapers have
//! none (the Workshop folder `1443084990` for one). The player says why it cannot play it and
//! keeps the wallpaper it had; the tool must do the same, not panic.

use std::io::Read;
use std::process::{Command, Stdio};

/// A wallpaper folder of its own, without a `scene.json`.
fn wallpaper(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wallora-play-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), r#"{"type":"web","file":"index.html","title":"no scene"}"#).unwrap();
    std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
    dir
}

/// The tool on a wallpaper without a scene: it fails and says why, without panicking.
#[test]
fn a_wallpaper_without_a_scene_is_refused_without_a_panic() {
    let dir = wallpaper("no-scene");
    let frames = dir.with_file_name(format!("wallora-play-frames-{}.out", std::process::id()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_wallora-play"))
        .arg(&dir)
        .arg("--stream")
        .stdout(Stdio::from(std::fs::File::create(&frames).unwrap()))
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
                assert!(start.elapsed() < std::time::Duration::from_secs(30), "the tool must stop on a wallpaper without a scene");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => panic!("cannot wait for the tool: {error}"),
        }
    };
    let errors = reader.join().unwrap();
    let written = std::fs::metadata(&frames).map(|m| m.len()).unwrap_or(0);
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_file(&frames).ok();
    assert!(!errors.contains("panicked"), "the tool must not panic: {errors}");
    assert_eq!(status.code(), Some(1), "the tool must fail: {errors}");
    assert!(errors.contains("no scene.json"), "the tool must say why it cannot play it: {errors}");
    assert_eq!(written, 0, "no frame is sent for a wallpaper that cannot be played");
}
