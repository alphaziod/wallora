//! The marker the app and the player agree on.
//!
//! The app starts the player with a token it alone knows, and the player prints it in the
//! lines the app looks for. A scene script cannot produce that token — the script runtime
//! has no access to the environment — so a script error that happens to say the same words
//! is never taken for a frame on screen.

use std::fmt::Write as _;
use std::io::Read;

/// The variable the token is passed through.
pub const TOKEN_ENV: &str = "WALLORA_FRAME_TOKEN";

/// The line the player prints when GNOME's own picture is the wallpaper's still.
pub const STILL_LINE: &str = "GNOME desktop picture: still of the wallpaper (overview)";

/// The token the app gave this launch, if any: the player prints it in the lines the app
/// looks for.
pub fn token() -> Option<String> {
    std::env::var(TOKEN_ENV).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// The token to add to a line the app looks for: it says which launch the line belongs to.
pub fn suffix() -> String {
    suffix_of(token().as_deref())
}

/// The token to add to a line the app looks for, for a known token.
pub fn suffix_of(token: Option<&str>) -> String {
    match token {
        Some(t) => format!(" [{t}]"),
        None => String::new(),
    }
}

/// The marker of one launch: the app generates the token, gives it to the player, and looks
/// for it in the player's log.
pub struct Marker {
    token: String,
}

impl Default for Marker {
    fn default() -> Self {
        Marker::new()
    }
}

impl Marker {
    /// A marker with a token nothing else can produce.
    pub fn new() -> Self {
        Marker { token: new_token() }
    }

    /// The token itself.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The environment the player is started with.
    pub fn env(&self) -> String {
        format!("{TOKEN_ENV}={}", self.token)
    }

    /// Whether the player's log says a frame is on screen.
    pub fn on_screen(&self, log: &str) -> bool {
        log.contains(&self.token)
    }

    /// Whether the player's log says GNOME's own picture is the wallpaper's still.
    pub fn still_set(&self, log: &str) -> bool {
        log.contains(STILL_LINE) && log.contains(&self.token)
    }
}

/// The "first frame on screen" marker, in the player: it is printed once, and only when a
/// window has really presented an image — a frame that could not be presented is not on
/// screen.
#[derive(Default)]
pub struct Frame {
    /// A window has presented an image.
    image: bool,
    /// The line has been printed.
    shown: bool,
}

impl Frame {
    /// A marker that has not been printed yet.
    pub fn new() -> Self {
        Frame { image: false, shown: false }
    }

    /// A window has presented an image: the marker may be due.
    pub fn presented(&mut self) {
        self.image = true;
    }

    /// Whether the marker is due: a window has presented an image, and the line has not
    /// been printed yet.
    pub fn due(&mut self) -> bool {
        if !self.image || self.shown {
            return false;
        }
        self.shown = true;
        true
    }
}

/// A token nothing else can produce: random bytes, hex-written.
fn new_token() -> String {
    let mut bytes = [0u8; 12];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        // Without random bytes the clock and the process still tell this launch apart.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        bytes[..8].copy_from_slice(&nanos.to_le_bytes());
        bytes[8..].copy_from_slice(&(std::process::id() as u64).to_le_bytes());
    }
    let mut token = String::from("wallora-frame-");
    for b in bytes {
        let _ = write!(token, "{b:02x}");
    }
    token
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_error_is_not_a_frame_on_screen() {
        let marker = Marker::new();
        // The words a script error can contain, without the token: not a frame on screen.
        assert!(!marker.on_screen("script error: first frame on screen\n"));
        // The line the player prints, with the token: a frame on screen.
        let log = format!("[1.20 s] first frame on screen (that frame took 0.40 s) [{}]\n", marker.token());
        assert!(marker.on_screen(&log));
        // Another launch's token is not this launch's marker.
        assert!(!marker.on_screen(&format!("first frame on screen [{}]", Marker::new().token())));
    }

    #[test]
    fn the_marker_is_due_only_once_and_only_after_an_image_was_presented() {
        let mut frame = Frame::new();
        // No window has presented an image: the app must not be told the wallpaper is on
        // screen.
        assert!(!frame.due());
        // The first image presented: the marker is due, once.
        frame.presented();
        assert!(frame.due());
        assert!(!frame.due());
    }

    #[test]
    fn the_still_is_only_taken_for_the_line_the_player_prints() {
        let marker = Marker::new();
        assert!(marker.still_set(&format!("{STILL_LINE} [{}]\n", marker.token())));
        // The line printed when it could not be set.
        assert!(!marker.still_set(&format!("GNOME desktop picture not set [{}]", marker.token())));
        // A still of another launch.
        assert!(!marker.still_set(&format!("{STILL_LINE} [{}]", Marker::new().token())));
    }

    #[test]
    fn the_token_is_the_one_the_player_is_given() {
        let marker = Marker::new();
        let env = marker.env();
        let (name, value) = env.split_once('=').expect("name=value");
        assert_eq!(name, TOKEN_ENV);
        assert_eq!(value, marker.token());
        assert!(value.starts_with("wallora-frame-"));
        // Two launches never share a token.
        assert_ne!(Marker::new().token(), marker.token());
    }
}
