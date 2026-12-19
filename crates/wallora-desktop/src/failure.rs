//! Why a player cannot run on this machine at all, said once in its log for the app to read.
//!
//! The player prints one of these lines and exits with [`EXIT`]; the service is told not to
//! restart on that status, and the app turns the line into a message in the user's language
//! instead of the last lines of an English log.

/// No graphics device wgpu can use (no Vulkan driver, a VM without one).
pub const NO_GPU: &str = "wallora-failure: no-gpu";
/// A Wayland compositor without `zwlr_layer_shell_v1`: a wallpaper surface cannot be made.
pub const NO_LAYER_SHELL: &str = "wallora-failure: no-layer-shell";
/// Not a failure: the only device is a software renderer (llvmpipe, lavapipe). The wallpaper
/// plays, slowly; the app says why.
pub const SOFTWARE: &str = "wallora-notice: software-renderer";
/// Not a failure: this ffmpeg decodes H.264 slowly, the video is being copied to VP9.
pub const CONVERTING: &str = "wallora-notice: converting-video";
/// The exit status of such a failure (`EX_CONFIG`): restarting would fail the same way.
pub const EXIT: i32 = 78;

/// Prints `line` and ends the player with [`EXIT`].
pub fn give_up(line: &str, detail: &str) -> ! {
    eprintln!("{line} ({detail})");
    std::process::exit(EXIT)
}
