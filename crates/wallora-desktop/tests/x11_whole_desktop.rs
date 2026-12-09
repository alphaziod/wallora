//! A real X server (here Xvfb, as under Openbox, i3 or Xfce) shows every window of the desktop
//! to Wallora: there, a game's window says whether it shows, and GameMode must not pause the
//! wallpaper for a game that is minimized or left with Alt+Tab. The test runs its own Xvfb on a
//! free display (never the user's); without Xvfb it says so and moves on.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use wallora_desktop::X11Windows;

#[test]
fn a_real_x_server_shows_the_whole_desktop() {
    let Ok(mut xvfb) = Command::new("Xvfb")
        .args(["-displayfd", "1", "-nolisten", "tcp", "-screen", "0", "640x480x24"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        println!("skipped: Xvfb is missing, no X server to look at");
        return;
    };
    let mut line = String::new();
    BufReader::new(xvfb.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let display = format!(":{}", line.trim());
    let windows = X11Windows::connect(Some(&display));
    let whole = windows.as_ref().map(X11Windows::sees_whole_desktop);
    xvfb.kill().ok();
    xvfb.wait().ok();
    assert_eq!(whole, Some(true), "Xvfb on {display} is a real X server: every window is seen");
}
