//! The player on a wallpaper it cannot play: the Wallpaper Engine web wallpapers have no
//! `scene.json` (the Workshop folder `1443084990` for one), a folder may have no readable
//! `project.json`, and the folder itself may not open. The player says why it cannot play it
//! and stops: no window is opened, and it never panics.

use std::path::PathBuf;
use std::process::Command;

/// A wallpaper folder of its own, with the files `what` names.
fn wallpaper(name: &str, what: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wallora-wayland-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    for file in what {
        match *file {
            "project.json" => std::fs::write(dir.join("project.json"), r#"{"type":"web","file":"index.html","title":"no scene"}"#).unwrap(),
            "index.html" => std::fs::write(dir.join("index.html"), "<html></html>").unwrap(),
            "broken-project.json" => std::fs::write(dir.join("project.json"), "{ not json").unwrap(),
            other => panic!("unknown file {other}"),
        }
    }
    dir
}

/// The player on `dir`: what it says on its error output, and how it stopped. The wait for a
/// compositor is cut short, so that a player that should have stopped cannot hang the test.
fn play(dir: &std::path::Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wallora-wayland"))
        .arg(dir)
        .env("WALLORA_COMPOSITOR_WAIT", "1")
        .output()
        .expect("the player runs");
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_wallpaper_without_a_scene_is_refused_without_a_panic() {
    let dir = wallpaper("no-scene", &["project.json", "index.html"]);
    let (code, errors) = play(&dir);
    std::fs::remove_dir_all(&dir).ok();
    assert!(!errors.contains("panicked"), "the player must not panic: {errors}");
    assert_eq!(code, Some(1), "the player must fail: {errors}");
    assert!(errors.contains("no scene.json"), "the player must say why it cannot play it: {errors}");
}

#[test]
fn a_wallpaper_whose_project_cannot_be_read_is_refused_without_a_panic() {
    // No project.json at all, then one that is not JSON.
    for (name, files) in [("no-project", vec![]), ("broken-project", vec!["broken-project.json"])] {
        let dir = wallpaper(name, &files);
        let (code, errors) = play(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(!errors.contains("panicked"), "the player must not panic ({name}): {errors}");
        assert_eq!(code, Some(1), "the player must fail ({name}): {errors}");
        assert!(errors.contains("project.json"), "the player must say what it could not read ({name}): {errors}");
    }
}

#[test]
fn a_folder_that_does_not_open_is_refused_without_a_panic() {
    let dir = std::env::temp_dir().join(format!("wallora-wayland-absent-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let (code, errors) = play(&dir);
    assert!(!errors.contains("panicked"), "the player must not panic: {errors}");
    assert_eq!(code, Some(1), "the player must fail: {errors}");
    assert!(errors.contains("wallpaper not loaded"), "the player must say it could not open the folder: {errors}");
}
