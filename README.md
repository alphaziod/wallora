<p align="center"><img src="data/icons/hicolor/128x128/apps/io.github.wallora.Wallora.png" width="96" alt=""></p>

# Wallora — animated wallpapers for Linux

**Wallora** plays animated wallpapers on the Linux desktop, including the **scene, video and image
wallpapers of the Wallpaper Engine Steam Workshop**. It is written in Rust and renders each
wallpaper natively on the GPU (wgpu / Vulkan), with its effects, particles, puppets, scripts,
audio visualisers and user settings.

[Français](README.fr.md)

---

## 🐞 Read this first: your bug reports are what make Wallora work

> **Wallora rebuilds a whole wallpaper engine from scratch, without its source code.** Every
> Workshop wallpaper uses its own mix of effects, puppets, scripts, videos and tricks, and there
> are hundreds of thousands of them. Nobody can test them all. Each wallpaper that shows badly
> and gets reported is one more thing fixed **for everyone**. This is hard, slow work: the more
> reports come in, the faster Wallora gets better. **Thank you for taking two minutes.**

Two ways to report, pick one. Both are made for beginners.

### Method A: by hand, in 3 steps (2 minutes)

**1. Mark the wallpaper.** Click the wallpaper that shows badly, then tick
**Something's wrong** in the panel on the right (framed in red in the screenshots).

![Step 1: pick the wallpaper, tick Something's wrong](docs/images/report-1-mark.png)

Every wallpaper you tick moves to **To report** (the menu next to "Library", top left), and is
hidden everywhere else meanwhile. Untick it once it is fixed: it goes back where it was
(library, test base, your collections).

![The list To report, picked in the menu at the top left](docs/images/report-2-list.png)

**2. Make the full report.** Apply each marked wallpaper and let it run for a minute (the report
then includes your screens and the measured speed). Come back to **To report** and click
**Create the report**: one report for every wallpaper of the list, your
machine written once. Each wallpaper starts with what Wallora spotted itself (likely causes).

![Step 2: Create the report, in To report](docs/images/report-3-open.png)

Then **Copy the report**. It holds your CPU, graphics card, system and
screens, but no name, no machine name, no folder of yours, no Steam account and no list of your
wallpapers. Read it anyway before you share it.

![Step 2: Copy the report](docs/images/report-4-copy.png)

**3. Post the problem.** Open **[a new bug report](https://github.com/alphaziod/wallora/issues/new?template=wallpaper-bug.md)**, then:

- say in your own words what looks wrong (black, misplaced, frozen, wrong colours, slow…);
- **add a screenshot or a short video of the bug**: it helps a great deal, often more than
  the text (drag the file into the text box);
- paste the report (Ctrl+V) where the form says so, and send.

### Method B: with an AI assistant (for the curious)

If you use a coding assistant (Claude Code, Codex, Cursor…), it can look for the cause itself and
write a much more precise report. Give it this file to read first:
**[docs/agent-bug-hunt.md](docs/agent-bug-hunt.md)**. It explains how Wallora works, how to test a
wallpaper in a terminal **without opening the app**, the causes already known (so it does not
spend your tokens finding them again), when to stop, and the report to write. Then post that
report as in step 3, **with your screenshot**.

---

> **Status: alpha (V0.23a).** Many scenes already play. **3D scenes cannot work 100 % yet**:
> models, lights, shadows and particles in 3D are drawn, but they were written without a real 3D
> wallpaper to check them against, so the camera, the lights or the materials may be off. **Reports
> of 3D wallpapers are especially welcome**: each one shows what the real engine expects. Still
> missing: script-generated meshes and scene sounds. See the box above to report what shows badly.

## Features

- **Wallpaper types**: scenes (2D and 3D, with normal maps and animated MDLV0013 models), videos,
  and local Web wallpapers (HTML, CSS and JavaScript at 1280 × 720, isolated, without network,
  sound or Wallpaper Engine callbacks; they need Bubblewrap, xvfb-run, Xauth, Python 3 with
  PyGObject and Cairo, GTK 3 and WebKitGTK 4.1).
- **Native Wayland**: GNOME through the bundled Shell extension; compositors with
  layer-shell (niri, Sway, Hyprland, KDE Plasma). X11 fallback.
- **Multi-monitor**: one window per screen, drawn at the screen's own resolution and refresh
  rate (up to 240 Hz), never above it.
- **Smart pausing**: as long as the wallpaper can be seen, it plays; it pauses only behind a
  fullscreen window that covers its screen, while games run (GameMode), and when the screens sleep.
- **Wallpaper settings**: each wallpaper's own options (colours, sliders, switches, lists)
  in a GTK 4 / libadwaita app, applied live.
- **Quality presets**: Low (10 fps) to Ultra (30 fps), plus MAX up to 240 fps. A picture that
  does not move is not drawn again: it costs nothing while it stays still.
- **Sound**: the sounds of scenes and the sound track of videos, with a switch per wallpaper,
  a global volume and mute; they hold their place while the wallpaper is paused.
- **Updates in one click**: Update downloads the new AppImage, checks it against GitHub's
  SHA-256, points the app's launchers at it and restarts. Settings → Updates goes back to the
  previous version. It works the same from a build made from source.
- **Safe mode** (Settings → Library): one switch for work, school or a shared screen. The
  library, the Workshop, collections, rotation and shortcuts keep to wallpapers for everyone;
  a right-click leaves out a wallpaper you find unsuitable.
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

What comes next: [ROADMAP.md](ROADMAP.md).

## Shortcuts

On native X11, set your keys in **Shortcuts**. Wallora registers only the combinations you choose.
A small helper follows changes and starts at login separately from the wallpaper. Clear all keys to stop it.
On GNOME, Wallora uses the desktop’s custom shortcuts. The desktop notification service briefly shows the result.

## GNOME extension

If the extension is missing or outdated, open **Settings** from the banner. Expand **Wallora's GNOME extension** to install or update it. Sign out and back in to load it. After an update you can restore the previous version from the same row.

By default, the extension pauses a screen when its top window is maximized and covers the work area. A smaller window on top or the overview resumes playback. Your explicit playback settings take precedence.

## Display mode per screen

Select a screen in the library, then open its display mode and click **Apply**. **Fill** uses the saved crop. **Fit** shows the entire picture with blurred margins or a colour you choose. **Stretch** uses the full screen without preserving proportions. **Center** uses the original size, with black margins or cropping as needed. Switching modes keeps your saved crop.

## Starting without systemd

Wallora uses the systemd user manager when available. Otherwise the player and rotation run as detached processes. The usual **Stop** button and `wallora-app --stop` still work. Detached mode needs Linux with pidfd support for safe shutdown. If the player crashes, Wallora retries after three seconds, with a limit of ten starts in four minutes. Login starts the last wallpaper through XDG autostart.

To test detached mode, set `WALLORA_NO_SYSTEMD=1` for both launch and stop. Wallora keeps its PID files and locks in `$XDG_RUNTIME_DIR`, or in a private `wallora/runtime` directory under your cache when necessary.

## Time and foreground application

On **Rotation**, choose a screen and expand **Time or application**. Select a local time range in whole hours, including ranges across midnight, or an exact executable name or app ID. Choose one wallpaper for a match and another for all other times. **Save rule** starts Wallora at login and suspends the collection timer on this screen. Save **No rule** to resume it. Foreground detection uses GNOME with the extension, niri, Sway, Hyprland, KDE Plasma 6 or native X11. If detection stops responding, the current wallpaper stays in place.

## Work, Game and Night profiles

Set up the wallpapers and playback settings you want. In **Shortcuts → Profiles**, use **Save current** to replace one of the three slots. Use **Apply** or assign a shortcut to recall it. Each slot stores the base wallpaper, screen assignments and modes, rotation schedules, foreground and time rules, quality, sound and playback settings. Collection contents and library preferences stay independent. Exit presentable mode before switching profiles.

## Orientation filter

Choose **Portrait** or **Landscape** beside the local search field. Wallora checks the scene or video size in the background, using the preview if needed. Square and unknown sizes appear under **All orientations**. Refresh the library to read changed files.

## Presentable mode

In **Shortcuts**, choose a presentable wallpaper for each screen or leave the automatic collection choice. Use **Toggle** or assign a shortcut for one screen or all screens. Toggle again to restore the previous wallpapers and resume their timers. Turn off the global mode before toggling individual screens.

## Rotation

Open **Rotation**, choose a screen and a local collection, set 1 to 1,440 minutes and select **Apply**.
Each collection shares its interval and play order across screens. **Random** plays each wallpaper once
before reshuffling and avoids repeating the last one when there is a choice. **List** runs in either direction.
Choose **Single wallpaper** and apply to stop the timer on that screen.
**★ Favourites** is offered like a collection: the starred wallpapers rotate, with no collection to make.

Enabling rotation turns on start at login. The user service keeps running after the window closes.
**Pause** freezes the remaining time. **Previous** and **Next** move through each screen’s history.
Use **Vertical framing…** on a horizontal wallpaper to save a portrait crop before applying it.

## Journal

The **Journal** tab says what Wallora did and why, one line per event: wallpapers started and
stopped, rotation and time/app changes, shortcuts, profiles, GNOME extension, updates, errors and
crashes. Every Wallora program writes there (the window, the rotation timer, the shortcuts). The
file is `~/.local/state/wallora/journal.log`, kept under 1 MB (the previous part is
`journal.old.log`); the home folder is written as `~`. The same tab shows the log of the
wallpaper's player. A problem report ends with the last 40 lines of the journal, the other
wallpapers and the collection names hidden.

## Tested on

| Desktop | Display server | Player |
| --- | --- | --- |
| GNOME (with the Wallora extension) | Wayland | `wallora-view --gnome` |
| niri | Wayland | `wallora-wayland` (layer-shell) |
| Openbox | X11 | `wallora-view --desktop` |

**KDE Plasma 6, Hyprland and Sway** use the same layer-shell player as niri. On these three
desktops the wallpaper pauses by default on the output where the front window covers the
work area. Wallora reads Sway and Hyprland over their local sockets. On Plasma it loads a
temporary KWin script over D-Bus. If the desktop stops answering, the wallpaper keeps
playing and foreground switching waits. Tests used virtual outputs.

In **Shortcuts**, choose your keys. Copy the Sway lines into `~/.config/sway/config` and reload,
or copy the Hyprland block matching your `hyprland.lua` or `hyprland.conf`. On Plasma, paste
each command separately into **System Settings › Keyboard › Shortcuts** and assign its keys.

Graphics cards tested:

| Card | Driver | Tested with |
| --- | --- | --- |
| **AMD Radeon RX 9060 XT** | Mesa (RADV for Vulkan, radeonsi for OpenGL) | the three desktops above |
| **NVIDIA GeForce GTX 1070** (laptop) | NVIDIA 580, Vulkan | niri on openSUSE Tumbleweed, two 1080p screens: scenes and videos, decoded by the card |

OpenGL on NVIDIA and Intel cards have not been tested yet: reports are welcome.

Wallora draws through wgpu, with Vulkan by default and OpenGL as a fallback or by choice
(Settings → Playback → Quality → Renderer). A CUDA renderer could be added if someone writes it
cleanly: contributions are welcome.

## Requirements

- Linux with a Vulkan or OpenGL GPU driver (Mesa RADV, ANV, radeonsi, iris, NVIDIA).
- **Wallpaper Engine on Steam** for Workshop wallpapers: the Workshop is only open to its
  owners, and scenes use the shaders shipped with it. Settings → « Copy into Wallora » keeps
  a copy of those files (about 85 MB) for Wallora alone: Wallpaper Engine can then be uninstalled.
- GNOME 48–51 (with the extension) or a layer-shell Wayland compositor.

## Building

```sh
cargo build --release
```

Binaries: `wallora-app` (library and settings), `wallora-view` (player, GNOME and X11),
`wallora-wayland` (player, layer-shell).

## Test base (testers)

`tools/download-test-base.sh` downloads the wallpapers used to check the engine (199, 3.4 GB). It needs a Steam account that owns a Wallpaper Engine licence (Steam requires it; anonymous is
refused), but Wallpaper Engine never has to be installed or run: the script also fetches its shared
files through steamcmd when missing. It installs Valve's steamcmd if missing; your password is typed into steamcmd,
never into the script. Then pick "Base de test" at the top of the app's library.
`--uninstall` removes it, `--help` lists the options.

Which wallpapers play, and how well: the [compatibility list](docs/compatibility.md). Corrections
are welcome as pull requests.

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
| `wallora-engine` | The players and diagnostic tools as one program (for the AppImage) |

## Built with AI

Wallora is developed with the help of four AI assistants:

- **MiniMax**
- **Codex**
- **Claude**
- **Zcode**

## Legal

Wallora is an independent, free project under the **GPL-3.0-or-later** licence. It is not
affiliated with, endorsed by or connected to Wallpaper Engine, Kristjan Skutta or Valve.
It contains no code or assets from Wallpaper Engine; it reads the files a user's own copy
installed. Wallpaper Engine and Steam are trademarks of their owners.

Wallora is not affiliated with, endorsed by or connected to Arch Linux. The icon features
Arch-chan, a fan-made character, simply because the developer likes her. Arch Linux and the
Arch Linux logo are trademarks of their owners.

**Keywords**: live wallpaper Linux, animated wallpaper, Wallpaper Engine for Linux,
Wallpaper Engine Wayland, GNOME live wallpaper, niri, Hyprland, KDE, Steam Workshop
wallpapers, video wallpaper, Rust, wgpu, GTK 4.
