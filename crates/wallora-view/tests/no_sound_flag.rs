//! The player started without a wallpaper folder: it prints its usage and stops, before any
//! window and before any sound. The usage names the sound the wallpapers themselves carry
//! (`--no-sound`) next to the sound that is analysed for the reactive wallpapers (`--audio`).

use std::process::Command;

#[test]
fn the_usage_names_the_wallpapers_own_sound() {
    let out = Command::new(env!("CARGO_BIN_EXE_wallora-view")).args(["--no-sound", "--audio", "song.mp3"]).output().expect("the player runs");
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!errors.contains("panicked"), "the player must not panic: {errors}");
    assert_eq!(out.status.code(), Some(2), "no wallpaper folder: {errors}");
    assert!(errors.contains("--no-sound"), "the usage must name --no-sound: {errors}");
    assert!(errors.contains("--audio SOUND_FILE"), "the usage must keep --audio: {errors}");
}
