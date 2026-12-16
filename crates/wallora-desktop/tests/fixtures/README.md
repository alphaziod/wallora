# Wayland playback fixtures

Recorded with a synthetic GTK window ("test-window") on private virtual outputs.
No session, user window or Workshop data is needed.

- Sway 1.12 with two headless outputs. `swaymsg -r -t get_tree` after requesting fullscreen on the first output. The other workspace is empty.
- Hyprland 0.57.2 inside KWin. `hyprctl -j monitors`, `clients` and `activewindow` on a 2× output. The client address was replaced consistently in both replies.
- KWin 6.8.4 with two virtual outputs. The snapshot is the callback payload from `src/wayland/kwin.js` with the test window maximized. Run `node --test crates/wallora-desktop/tests/kwin.test.mjs` from the repository root to exercise the script's filtering and stacking order.
