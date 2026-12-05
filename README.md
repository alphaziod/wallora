<p align="center"><img src="data/icons/hicolor/128x128/apps/io.github.wallora.Wallora.png" width="96" alt=""></p>

# Wallora — animated wallpapers for Linux

**Wallora** plays animated wallpapers on the Linux desktop, including the **scene, video and image
wallpapers of the Wallpaper Engine Steam Workshop**. It is written in Rust and renders each
wallpaper natively on the GPU (wgpu / Vulkan), with its effects, particles, puppets, scripts,
audio visualisers and user settings.

[Français](README.fr.md)

> **Status: early development.** Many scenes already play; some features are still missing
> (3D scenes, script-generated meshes, scene sounds). Not packaged yet.

## Features

- **Native Wayland**: GNOME through the bundled Shell extension; compositors with
  layer-shell (niri, Sway, Hyprland, KDE Plasma). X11 fallback.
- **Multi-monitor**: one window per screen, drawn at the screen's own resolution and refresh
  rate (up to 240 Hz), never above it.
- **Smart pausing**: behind maximized or fullscreen windows, while games run (GameMode),
  per application, and when the screens sleep — the same rules as Wallpaper Engine.
- **Wallpaper settings**: each wallpaper's own options (colours, sliders, switches, lists)
  in a GTK 4 / libadwaita app, applied live.
- **Quality presets**: Low (10 fps) to Ultra (30 fps), plus MAX up to 240 fps.
- **Workshop**: reads the wallpapers Steam downloaded for Wallpaper Engine. From the app:
  subscribe or unsubscribe (through the running Steam client), look up a collection or a
  wallpaper by number or address, and download subscriptions or a whole collection with
  steamcmd into Wallora's own folder, with a speed limit.
- **Steam account**: shown once when Wallora is first started, then in Settings → Steam. Log
  in once from the app. Your password is handed to steamcmd only
  and Wallora never stores it; steamcmd keeps the session key Steam gives it, in a folder only
  your user account can read, so later downloads do not ask again. "Log out" erases it. When
  steamcmd is missing, it gives the install commands for your distribution.
- **Workshop tab**: next to the library, in the same layout, with Wallpaper Engine's own
  filters in a side panel: show only (approved, audio responsive, customizable, HDR…), type,
  category, age rating, resolution and genre. Orders: popular today, this week, this month or
  this year, newest, last updated, most subscribed, top rated. Filters are remembered. Search
  page by page, with
  previews; subscribe, download or file a wallpaper in a collection from there. Needs the Steam
  client running. Only the start of each animated preview is fetched (128 KB at most).
- **Collections**: your own named sets of wallpapers, picked from the library menu. Right-click
  a wallpaper to file it, apply it, open its folder or its Workshop page, or delete a download
  (after confirmation). A Workshop collection can be kept as a local one. Local only: nothing is
  published to Steam.
- **Mature content**: wallpapers their author rated Questionable or Mature are hidden by
  default; Settings can list them, with blurred previews if you like.

## Requirements

- Linux with a Vulkan GPU driver (Mesa RADV, ANV, NVIDIA).
- **Wallpaper Engine on Steam** for Workshop wallpapers: the Workshop is only open to its
  owners, and scenes use the shaders shipped with it.
- GNOME 48–51 (with the extension) or a layer-shell Wayland compositor.

## Building

```sh
cargo build --release
```

Binaries: `wallora-app` (library and settings), `wallora-view` (player, GNOME and X11),
`wallora-wayland` (player, layer-shell).

## Test base (testers)

`tools/download-test-base.sh` downloads the wallpapers used to check the engine (188, 3.2 GB, plus
53 optional developer picks, 2.9 GB; all rated "Everyone"). It needs a Steam account that owns a Wallpaper Engine licence (Steam requires it; anonymous is
refused), but Wallpaper Engine never has to be installed or run: the script also fetches its shared
files through steamcmd when missing. It installs Valve's steamcmd if missing; your password is typed into steamcmd,
never into the script. Then pick "Base de test" at the top of the app's library.
`--uninstall` removes it, `--help` lists the options.

## Project layout

| Crate | Role |
|---|---|
| `wallora-formats` | `.pkg`, `.tex`, `.mdl` file readers |
| `wallora-scene` | Scene and project model, user properties |
| `wallora-shaders` | Shader translation to Vulkan (naga) |
| `wallora-script` | SceneScript (JavaScript) host |
| `wallora-render` | GPU renderer: layers, effects, particles, puppets, text, video |
| `wallora-desktop` | Desktop integration: screens, pause rules, settings |
| `wallora-audio` | Audio capture and spectrum for visualisers |
| `wallora-library` | Wallpaper library (Steam, Wallora, local folders) |
| `wallora-app` | GTK 4 / libadwaita application |
| `wallora-view`, `wallora-wayland` | Players |

## Legal

Wallora is an independent, free project under the **GPL-3.0-or-later** licence. It is not
affiliated with, endorsed by or connected to Wallpaper Engine, Kristjan Skutta or Valve.
It contains no code or assets from Wallpaper Engine; it reads the files a user's own copy
installed. Wallpaper Engine and Steam are trademarks of their owners.

**Keywords**: live wallpaper Linux, animated wallpaper, Wallpaper Engine for Linux,
Wallpaper Engine Wayland, GNOME live wallpaper, niri, Hyprland, KDE, Steam Workshop
wallpapers, video wallpaper, Rust, wgpu, GTK 4.
