//! Desktop integration: when the wallpaper should stop drawing.
//!
//! A game started through Feral GameMode (`gamemoderun %command%` in Steam, Lutris, Heroic…)
//! pauses the wallpaper so it takes no GPU time from the game. GameMode's client count is read
//! every two seconds with `busctl`, on a separate thread.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Watches GameMode; `paused()` is true while at least one game uses it.
pub struct GameWatch {
    paused: Arc<AtomicBool>,
}

/// Number of programs GameMode is serving now (None: GameMode not reachable).
pub fn gamemode_clients() -> Option<u32> {
    let out = Command::new("busctl")
        .args(["--user", "get-property", "com.feralinteractive.GameMode", "/com/feralinteractive/GameMode", "com.feralinteractive.GameMode", "ClientCount"])
        .output()
        .ok()?;
    parse_client_count(&String::from_utf8_lossy(&out.stdout))
}

/// `busctl` prints `i 2`.
fn parse_client_count(s: &str) -> Option<u32> {
    let mut it = s.split_whitespace();
    (it.next()? == "i").then_some(())?;
    it.next()?.parse::<i64>().ok().map(|n| n.max(0) as u32)
}

impl GameWatch {
    pub fn start() -> Self {
        let paused = Arc::new(AtomicBool::new(false));
        let flag = paused.clone();
        std::thread::spawn(move || {
            loop {
                let game = gamemode_clients().is_some_and(|n| n > 0);
                if flag.swap(game, Ordering::Relaxed) != game {
                    println!("{}", if game { "game running (GameMode): wallpaper paused" } else { "game over: wallpaper playing" });
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Self { paused }
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_busctl_output() {
        assert_eq!(parse_client_count("i 0\n"), Some(0));
        assert_eq!(parse_client_count("i 2"), Some(2));
        assert_eq!(parse_client_count("Failed to get property"), None);
    }
}
