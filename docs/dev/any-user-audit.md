# Any user can open the app — portability audit

Read-only audit of `main` at `4286b2a`. Every finding is a place where Wallora works on the
machine it was written on and could behave differently for **another user on another Linux**
(Arch, Fedora, Ubuntu, Debian; GNOME, KDE, Sway, Hyprland, niri, X11 with Openbox).

Nothing here was changed in the code. Part B of the same task (the "Required programs" group in
Settings) is separate.

## Follow-up for 0.17a — 0fbd747

The findings below describe the original snapshot. A1, A2, A3 and A13 are resolved in the launcher.

| Finding | Current behaviour and evidence |
| --- | --- |
| A1 | `crates/wallora-app/src/launch.rs` bounds service commands and falls back to a supervisor. A private Xvfb run with a stalled `systemd-run` reached the first frame and stopped. |
| A2 | `launch/detached.rs` tracks the session leader and current player by PID and launch token. The player can restart without losing the running state. The isolated launcher test uses an empty tool directory and a simulated service manager. |
| A3 | `launch.rs::lock_dir` chooses an owned runtime directory or creates a private directory under the cache. An Xvfb run without `XDG_RUNTIME_DIR` covered playback, rotation, a crash and stopping during the restart delay. This also qualifies the original observation in A40. |
| A13 | `launch.rs::terminate_player` signals leftover players directly. Detached shutdown uses a verified pidfd and no external `kill` program. |

The existing XDG login entry runs `--apply` in both modes. Actual login on a non-systemd distribution remains to be verified.

## GNOME and GameMode follow-up for 0.17a — dd12b20

| Finding | Current behaviour and evidence |
| --- | --- |
| A9 | GDBus reads Mutter's typed display state, sleep mode, GameMode client count and the shell extension's state. Private bus tests include ownership changes during a call. |
| A10 | Native signal subscriptions track the pointer and display changes. Tests cover a replacement shell, malformed pointer data and signals from another connection. |
| A11 | The application and player use GSettings with the shell's schema directories and dconf profile. An isolated dconf service with an empty executable search path covered the cursor, accent, picture, extension list and shortcut changes. The worker times out after five seconds if the backend stalls. GNOME schemas and the dconf backend remain necessary. |
| A22 | GDBus receives the complete address including GUIDs and alternative transports. The Mutter and GameMode test uses a private abstract Unix socket. |

The tests use stand-ins for GNOME Shell, Mutter and GameMode. A real login and the packaged application still need verification.

## Status of A4–A31 for 0.17a

Checked against the code after `3c9b13f`. **Fixed** means the "Another user" case no longer
happens; **partial** that the user is told but the feature still drops; **open** is left on
purpose, with the reason.

| Finding | Status | Where, or why it is left |
| --- | --- | --- |
| A4 | fixed | `wallora-app/src/main.rs` `main`: a `HOME` that is not absolute stops the app with one translated line. |
| A5 | fixed | `wallora-wayland` gives up with `failure::NO_LAYER_SHELL` (exit 78, no restart); `launch.rs::start_failure` says it in the user's language. |
| A6, A7 | fixed | `launch.rs::apply_in`: a video wallpaper without `ffmpeg` or `ffprobe` on `PATH` is refused with a translated message naming the program; both are listed in Settings → Required programs. |
| A8 | partial | Listed in Required programs (`wallora-desktop/src/programs.rs`); at run time the spectrum stays flat with an English log line. |
| A9–A11, A22 | fixed | See the GNOME follow-up above (GIO instead of `busctl`, `dbus-monitor`, `gsettings`). |
| A12 | partial | Listed in Required programs; a text that needs a system font is still left out silently. |
| A13 | fixed | See the follow-up above (`libc::kill` / pidfd). |
| A14 | fixed | `wallora-library/src/steam.rs::steamcmd` also finds `steamcmd.sh` on `PATH`; `$XDG_DATA_HOME/steamcmd` was already read. |
| A15 | — | Not a program the app runs. |
| A16 | open | Adwaita's icons are still looked for under `/usr/share` (or the shell's root): the recoloured folders are cosmetic, the failure costs nothing but blue folders. |
| A17 | open | GNOME and GTK read `~/.icons`; moving the theme is a behaviour change for every user, not a portability fix. |
| A18 | open | A message would be repeated at every call of `shell_root()`; needs a once-per-run guard first. |
| A19 | fixed | `wallora-library/src/lib.rs::steam_libraries` also reads `$XDG_DATA_HOME/Steam` and Flathub's `~/.var/app/com.valvesoftware.Steam/data/Steam`. |
| A20 | open | The refusal is translated but does not list the folders tried. |
| A21 | fixed | `steam_libraries` reads `libraryfolders.vdf` as bytes and decodes it lossily. |
| A23 | fixed | `wallora-app/src/settings.rs::path` and `wallora-desktop/src/settings.rs::path` ignore a relative `XDG_CONFIG_HOME`, like the launcher. |
| A24 | fixed | `wallora-app/src/settings.rs::system_language`: `LANGUAGE` (unless the locale is `C`), then `LC_ALL`, `LC_MESSAGES`, `LANG`, as gettext; unit-tested. |
| A25 | open | Kept on purpose (libadwaita's palette); to be said in the user guide. |
| A26 | fixed | The "no graphical desktop" refusal goes through `tr()`. |
| A27 | open | Needs the player's X connection error recognised in its log; not small. |
| A28 | fixed | `failure::NO_GPU`: the player exits once, the app says which driver package to install. |
| A29 | open | Scaling the 4 GiB budget needs the adapter's memory, which wgpu does not report; measure first. |
| A30 | fixed | `Gpu::software` (`DeviceType::Cpu`); the players print `failure::SOFTWARE` and the app writes a translated warning in its journal after the launch. |
| A31 | — | No effect on the wallpaper; nothing to do. |

## How sure each finding is

| Mark | Meaning |
| --- | --- |
| **run** | Reproduced on this machine (a command was run and its output read). |
| **code** | Read in the code; the behaviour follows from what the code does. |
| **code?** | Read in the code, but the surrounding behaviour (a caller, a desktop) was not traced. |

No finding below is marked **run**: reproducing them would mean uninstalling programs or
removing environment variables from the development session, which the task forbids.

## Summary

- **40 findings**: 15 on external programs, 6 on paths, 6 on environment variables, 4 on the
  GPU, 9 on first start and permissions.
- Five of them stop the wallpaper altogether: A1 (`systemd-run`), A2 (`systemctl`),
  A3 (`XDG_RUNTIME_DIR`), A5 (no layer-shell), A28 (no Vulkan adapter).

---

## 1. External programs

### A1 — `systemd-run` is required and its absence is reported in French, untranslated

- **Where**: `crates/wallora-app/src/launch.rs:509` (and the whole launcher, `launch.rs:452-560`).
- **Assumed**: `systemd-run` is on `PATH` and a `systemd --user` manager answers.
- **Another user**: on a distribution without systemd (Devuan, Artix, Void, Alpine, Slackware)
  or in a session with no user manager (Openbox started from `.xinitrc`, a container), the spawn
  fails with `ENOENT` and `apply()` returns
  `"systemd-run n'a pas pu être lancé (No such file or directory) : Wallora a besoin de systemd."`.
  The bottom bar shows its first line (`crates/wallora-app/src/main.rs:143`). Nothing can be
  applied, stopped or restarted; the app itself still opens.
- **Sure**: **code**.
- **Fix**: look the program up before launching and say so in the user's language (done in Part B).

### A2 — `systemctl --user` missing while `systemd-run` is present makes a running wallpaper look dead

- **Where**: `crates/wallora-app/src/launch.rs:78-111`, `:85`, `:102`, `:513-517`, `:374-386`.
- **Assumed**: `systemctl` can be spawned.
- **Another user**: `active()` is `status().is_ok_and(success)` and `unit_state()` is
  `output().ok()`, so both degrade to "not running / not known" when `systemctl` cannot be
  spawned. The wait loop then breaks at once on `!active(unit)`, `start_failure` reports
  *"Le fond s'est arrêté au démarrage"*, and `apply()` stops the unit and restores the previous
  wallpaper — although the player did start. The user is told the wallpaper died when it did not.
- **Sure**: **code**.
- **Fix**: check `systemctl --user` once, before the launch, and refuse with a clear message.

### A3 — `XDG_RUNTIME_DIR` missing refuses every launch with a message about a lock

- **Where**: `crates/wallora-app/src/launch.rs:246-247`, `:447`, `:242`.
- **Assumed**: `XDG_RUNTIME_DIR` is set and names a directory.
- **Another user**: a session without `pam_systemd` (`startx`, `su`, a container, a cron job)
  has no runtime folder. `apply()` returns *"Le verrou de lancement est indisponible : aucun fond
  ne peut être lancé."* before touching anything else. The user has never heard of that lock.
- **Sure**: **code**.
- **Fix**: fall back to a private folder under `$XDG_CACHE_HOME` and name the real cause.

### A4 — `HOME` unset turns every base folder into a relative path

- **Where**: `crates/wallora-app/src/launch.rs:33-54`, `crates/wallora-library/src/lib.rs:170`,
  `crates/wallora-app/src/settings.rs:47`, `crates/wallora-app/src/browse.rs:110-113`.
- **Assumed**: `HOME` is set.
- **Another user**: `home()` returns an empty `PathBuf`, so `config_base()` is `.config` and
  `wallora_library::home()` is `""`. The app writes `./.config/wallora/config.json` (relative
  to the working directory) and looks for Steam in `.local/share/Steam`. Settings are silently
  lost between two starts made from different folders.
- **Sure**: **code**.
- **Fix**: refuse to start when `HOME` is not an absolute path, with a one-line message.

### A5 — A Wayland compositor without `zwlr_layer_shell_v1` makes the player panic

- **Where**: `crates/wallora-wayland/src/main.rs:890`.
- **Assumed**: the compositor offers layer-shell.
- **Another user**: `launch.rs:174-181` picks `wallora-wayland` for *every* Wayland compositor
  that is not GNOME. On a compositor without layer-shell, `LayerShell::bind(...).expect(...)`
  panics. `systemd-run` restarts it every 3 s, up to 10 times in 240 s
  (`launch.rs:493-495`), then gives up. The bottom bar says the wallpaper stopped; the log is
  full of the same panic.
- **Sure**: **code** for the panic; which compositors lack layer-shell was not checked here.
- **Fix**: look for the `zwlr_layer_shell_v1` global before choosing the player, and say which
  desktops need the GNOME extension.

### A6 — `ffmpeg` missing: video wallpapers fail, one path silently

- **Where**: `crates/wallora-render/src/video.rs:59` (`frame_at`), `:132` (`Stream::start`),
  `crates/wallora-audio/src/lib.rs:177`, `:224`.
- **Assumed**: `ffmpeg` is on `PATH`.
- **Another user**: `frame_at` returns `Err("ffmpeg not available: …")` (English). But
  `Stream::start` does `let Ok(mut child) = child else { return }` — no child, no message:
  a streamed video simply shows nothing, with no line in the log.
- **Sure**: **code**.
- **Fix**: say once, in the user's language, that videos need `ffmpeg`.

### A7 — `ffprobe` missing refuses every video wallpaper

- **Where**: `crates/wallora-render/src/video.rs:75` (`probe_duration`), `:102-107`
  (`Stream::open`).
- **Assumed**: `ffprobe` is on `PATH`.
- **Another user**: `probe_duration` returns `None`, so the loop is no longer bounded
  (`time.max(0.0)`); `Stream::open` maps the spawn error to `Err("ffprobe not available: …")`
  and the whole wallpaper fails. `ffprobe` ships with `ffmpeg` on every distribution checked
  here, so this only shows up on a hand-built or split install.
- **Sure**: **code**.
- **Fix**: same as A6, listing `ffprobe` with `ffmpeg`.

### A8 — `parec` missing: audio-reactive wallpapers are flat, with no message

- **Where**: `crates/wallora-audio/src/lib.rs:164-172`.
- **Assumed**: `parec` (PulseAudio or PipeWire's Pulse layer) is on `PATH`.
- **Another user**: `Capture::system()` returns `Err("parec not available: …")`. The wallpaper
  then plays with a silent spectrum: an audio-reactive wallpaper looks dead and nothing says why.
- **Sure**: **code**; **code?** for what the players do with the error.
- **Fix**: say once that audio-reactive wallpapers need `parec`.

### A9 — `busctl` missing: GNOME's screens, cursor and accent are all off

- **Where**: `crates/wallora-desktop/src/gnome.rs:477-482` (every D-Bus read), `:84`
  (`set_shell_accent`), `crates/wallora-desktop/src/lib.rs:44-49` (GameMode).
- **Assumed**: `busctl` (systemd) is on `PATH`.
- **Another user**: `shell_pid()` still finds GNOME through `/proc` (`gnome.rs:14-22`) and
  `bus()` still finds the bus through `/proc/<pid>/environ`, but every *read* goes through
  `busctl`: `shell_windows`, `screens`, `extension_relays`, `set_shell_accent` and
  `gamemode_clients` all return `None`/`false`. `launch.rs:153-172` then takes the X11
  fallback (or plain Wayland), so the wallpaper may start in the wrong mode, the pause rules and
  GameMode detection never fire, and the accent colour never follows the wallpaper.
- **Sure**: **code**.
- **Fix**: report `busctl` as a feature loss (Part B).

### A10 — `dbus-monitor` missing: the cursor parallax and the screen-change watcher are dead

- **Where**: `crates/wallora-desktop/src/gnome.rs:605-616`, `:667`, `:817`.
- **Assumed**: `dbus-monitor` (package `dbus`) is on `PATH`.
- **Another user**: `spawn_monitor_for` returns `None`, so `PointerSource::start` and
  `MonitorSource::start` return `None`. The cursor no longer drives the parallax, and a screen
  plugged in later gets no wallpaper window until the next apply. The player prints one English
  line (`crates/wallora-view/src/main.rs:465`); the app says nothing.
- **Sure**: **code**.
- **Fix**: report `dbus-monitor` as a feature loss (Part B).

### A11 — `gsettings` missing, or its schemas elsewhere: the accent and GNOME's picture never change

- **Where**: `crates/wallora-desktop/src/gnome.rs:218-231`, `:235`, `:253`, `:274`, `:294`.
- **Assumed**: `gsettings` is on `PATH`, the schemas are in
  `<root>/usr/share/glib-2.0/schemas`, and `dconf` is the backend.
- **Another user**: a system without `gsettings` (a minimal install), with schemas under another
  prefix (Nix, `/usr/local`, a split `/usr`), or with `GSETTINGS_BACKEND=memory` forced by the
  session makes every `get`/`set` return `None`/`false`.
  `crates/wallora-app/src/folders.rs:143-171` and `crates/wallora-app/src/accent.rs` then do
  nothing, silently, and the GNOME desktop picture is never set.
- **Sure**: **code**.
- **Fix**: report `gsettings` as a feature loss (Part B).

### A12 — `fc-match` missing: wallpapers using a system font show no text

- **Where**: `crates/wallora-render/src/text.rs:516-524`.
- **Assumed**: `fc-match` (fontconfig) is on `PATH`.
- **Another user**: `load_font` returns `None` and the text object is not drawn. A clock or a
  title in a wallpaper simply disappears.
- **Sure**: **code**.
- **Fix**: report `fc-match` as a feature loss (Part B).

### A13 — `kill` missing: a player that left its unit keeps drawing

- **Where**: `crates/wallora-app/src/launch.rs:349`, `:355`.
- **Assumed**: `kill` (procps) is on `PATH`.
- **Another user**: `let _ = Command::new("kill")…` ignores every error. Without `kill` (a
  restricted `PATH`, a container without procps), `stop()` still stops the units, but a stray
  player keeps drawing over the desktop and nothing says so.
- **Sure**: **code**.
- **Fix**: call `libc::kill` directly instead of a program.

### A14 — `steamcmd` missing, or installed where Wallora does not look

- **Where**: `crates/wallora-library/src/steam.rs:172-182`, `crates/wallora-app/src/steam.rs:98`,
  `crates/wallora-app/src/workshop.rs:576`.
- **Assumed**: `~/.local/share/steamcmd/steamcmd.sh`, or `steamcmd` on `PATH`, or
  `/usr/games/steamcmd`.
- **Another user**: a copy in `/opt`, `/usr/bin/steamcmd.sh`, a Flatpak or a Nix store is not
  found and Workshop downloads are refused. The message is already translated.
- **Sure**: **code**.
- **Fix**: also look at `/usr/bin/steamcmd.sh` and `$XDG_DATA_HOME/steamcmd`.

### A15 — `sh` is **not** a program the application runs

- **Where**: `crates/wallora-app/src/steam.rs:236` (inside `#[cfg(test)]`),
  `crates/wallora-desktop/tests/gnome_monitors_bus.rs:25`, `…/gnome_pointer_bus.rs:19`,
  `…/gnome_extension_owner.rs:21`.
- **Assumed**: nothing — it is only a test helper.
- **Another user**: no effect. Listed here because the task names `sh` among the external
  programs: it must **not** appear in the "Required programs" list, or every user without
  `/bin/sh` in `PATH` (impossible in practice) would see a false warning.
- **Sure**: **code** (a search over `crates/*/src` finds no production call).
- **Fix**: none.

---

## 2. Paths

### A16 — Adwaita's folder icons are looked for in one fixed place

- **Where**: `crates/wallora-app/src/folders.rs:106-110`, `:114`.
- **Assumed**: `/usr/share/icons/Adwaita/scalable/places` exists (or the same path under the
  GNOME shell's root).
- **Another user**: on a system where the icons come from another prefix (`/usr/local`, a Nix
  store, a Flatpak), or where Adwaita ships no `scalable/places` folder, `adwaita_places()`
  returns `None`, `build()` fails with *"Adwaita's icons are not there"*, printed on stderr
  only. The folders stay blue; nothing in the window says why.
- **Sure**: **code**.
- **Fix**: search `$XDG_DATA_DIRS/icons/Adwaita` too, and skip quietly when none is found.

### A17 — The recoloured icon theme is written to `~/.icons` only

- **Where**: `crates/wallora-app/src/folders.rs:19-21`, `:143-171`.
- **Assumed**: GNOME and GTK programs search `$HOME/.icons`.
- **Another user**: a user with `XDG_DATA_HOME` pointing elsewhere and no `~/.icons` gets a theme
  nobody reads.
- **Sure**: **code**.
- **Fix**: write to `$XDG_DATA_HOME/icons` first, `~/.icons` as fallback.

### A18 — The GNOME shell's root is read through `/proc/<pid>/root`

- **Where**: `crates/wallora-desktop/src/gnome.rs:136-144`.
- **Assumed**: `/proc` is mounted and the shell's `/proc/<pid>/root` is readable.
- **Another user**: with `hidepid=2`, or in a container where `/proc/<pid>/root` is not
  accessible, `shell_root()` falls back to `/` and a shell in a container is read from the
  wrong root: the still picture, the icon theme and the schemas all land in the wrong place.
- **Sure**: **code**.
- **Fix**: say once that the shell's own root could not be read.

### A19 — Steam is looked for in two home folders only

- **Where**: `crates/wallora-library/src/lib.rs:189-206`, `:212-222`, `:225-235`.
- **Assumed**: `~/.local/share/Steam` or `~/.steam/steam`.
- **Another user**: a Flatpak Steam (`~/.var/app/com.valvesoftware.Steam/data/Steam`), a Snap, or
  `/opt/Steam` is not read. The library is empty, `we_assets()` finds nothing, and every scene
  is refused with *"Dossier de Wallpaper Engine introuvable"* (`launch.rs:459-462`).
- **Sure**: **code**.
- **Fix**: also read `~/.var/app/com.valvesoftware.Steam/data/Steam` and `$XDG_DATA_HOME/Steam`.

### A20 — `WALLORA_ASSETS` must hold a `shaders` folder

- **Where**: `crates/wallora-library/src/lib.rs:212-222`,
  `crates/wallora-render/src/gpu.rs:2013-2022`.
- **Assumed**: the assets folder has a `shaders` sub-folder.
- **Another user**: a Wallpaper Engine install with another layout is refused, and the message
  names neither the paths tried nor the variable.
- **Sure**: **code**.
- **Fix**: list the paths tried in the error.

### A21 — `libraryfolders.vdf` must be valid UTF-8

- **Where**: `crates/wallora-library/src/lib.rs:194`.
- **Assumed**: `read_to_string` succeeds.
- **Another user**: a library path with bytes that are not UTF-8 (rare, but possible on a
  filesystem mounted with another encoding) makes the whole file unreadable: every Steam library
  disappears at once.
- **Sure**: **code**.
- **Fix**: read the file as bytes and decode lossily.

---

## 3. Environment variables

### A22 — The session bus must be `unix:path=`

- **Where**: `crates/wallora-desktop/src/gnome.rs:148-160`.
- **Assumed**: `DBUS_SESSION_BUS_ADDRESS` holds a `unix:path=` entry.
- **Another user**: a bus reached through `unix:abstract=` (common in containers and with some
  `dbus-launch` setups) makes `bus()` return `None`: the Wallora extension is treated as
  absent and the launcher takes the X11 fallback.
- **Sure**: **code**.
- **Fix**: accept `unix:abstract=` as well.

### A23 — A relative `XDG_CONFIG_HOME` is read differently by the app and by the player

- **Where**: `crates/wallora-app/src/settings.rs:47` and
  `crates/wallora-desktop/src/settings.rs:155` (no `is_absolute()` filter) against
  `crates/wallora-app/src/launch.rs:41-42`, `crates/wallora-desktop/src/assign.rs:41-48` and
  `crates/wallora-library/src/lib.rs:375-380` (filter present).
- **Assumed**: `XDG_CONFIG_HOME` is absolute, or unset.
- **Another user**: with `XDG_CONFIG_HOME=conf` (relative, which the XDG specification forbids),
  the app reads and writes `conf/wallora/config.json` while the launcher hands the player
  `$HOME/.config` (`launch.rs:228-233`). Quality, pauses and language set in the window have no
  effect on the wallpaper. `screens.json` follows the *other* rule.
- **Sure**: **code**.
- **Fix**: add `.filter(|p| p.is_absolute())` to both readers.

### A24 — The language is read from `LANG` only

- **Where**: `crates/wallora-app/src/settings.rs:102-105`.
- **Assumed**: `LANG` says what the user wants.
- **Another user**: `LANGUAGE=fr`, `LC_ALL=fr_FR.UTF-8` or `LC_MESSAGES=fr_FR.UTF-8` with
  `LANG=en_US.UTF-8` gives an English interface. The choice saved in the window still wins.
- **Sure**: **code**.
- **Fix**: read `LANGUAGE`, then `LC_ALL`, then `LC_MESSAGES`, then `LANG`.

### A25 — `GTK_THEME` is removed for the whole process

- **Where**: `crates/wallora-app/src/main.rs:113-118`.
- **Assumed**: a `GTK_THEME` set by the desktop is a cosmetic choice.
- **Another user**: a user who relies on a GTK theme for readability (high contrast, large
  fonts) loses it in Wallora's window, with no way to get it back.
- **Sure**: **code**.
- **Fix**: keep the removal, and say in the guide that Wallora uses libadwaita's own style.

### A26 — `DISPLAY` and `WAYLAND_DISPLAY` are read from the app's own environment

- **Where**: `crates/wallora-app/src/launch.rs:174-184`,
  `crates/wallora-desktop/src/session.rs:10-18`, `crates/wallora-desktop/src/lib.rs:196`.
- **Assumed**: the app runs in the session it draws on.
- **Another user**: started from `sudo`, from an `ssh -X` shell or from a service, the app either
  refuses ("Aucun bureau graphique trouvé") or attaches to the wrong server. The message is
  right; it is only untranslated.
- **Sure**: **code**.
- **Fix**: none beyond translating the message.

### A27 — `XAUTHORITY` is passed through as it is

- **Where**: `crates/wallora-app/src/launch.rs:210`, `:217`,
  `crates/wallora-desktop/src/gnome.rs:192-199`.
- **Assumed**: for X11 the app's own `XAUTHORITY` is enough; for GNOME's Xwayland the
  `.mutter-Xwaylandauth.*` file is in the runtime folder.
- **Another user**: an X server over TCP, or one whose cookie file is elsewhere, gives a player
  that cannot connect; the log says so, the window does not.
- **Sure**: **code**.
- **Fix**: say "the X server refused the connection" in the user's language.

---

## 4. GPU

### A28 — No Vulkan adapter: the player dies with an English wgpu message

- **Where**: `crates/wallora-render/src/gpu.rs:158-180`.
- **Assumed**: `request_adapter` finds a device.
- **Another user**: a machine with no Vulkan driver (no `mesa-vulkan-drivers`, an old GPU, a VM
  without a Vulkan-capable device) gets `e.to_string()` from wgpu in the log, and
  *"Le fond n'a pas affiché sa première image en 10 s"* in the bottom bar. Nothing says "no
  graphics card".
- **Sure**: **code**.
- **Fix**: detect "no adapter" and say so in the user's language.

### A29 — The device is requested with the adapter's own limits

- **Where**: `crates/wallora-render/src/gpu.rs:171-176`.
- **Assumed**: `adapter.limits()` is a safe ceiling.
- **Another user**: on an old or software adapter this asks for the maximum it supports, and the
  4 GiB VRAM budget (`crates/wallora-render/src/assets.rs:44`) is not reduced for it: a software
  renderer can swap heavily on the first 4K wallpaper.
- **Sure**: **code**; not measured.
- **Fix**: scale the budget to the adapter's reported memory.

### A30 — A software renderer is never detected

- **Where**: `crates/wallora-render/src/gpu.rs:179`.
- **Assumed**: the adapter is a real GPU.
- **Another user**: `Gpu` keeps only `adapter_name`; `device_type` is never read. On llvmpipe or
  lavapipe the MAX and ULTRA presets run at one or two frames a second with no hint.
- **Sure**: **code**.
- **Fix**: warn once when the adapter is a CPU device.

### A31 — `vulkan_version()` assumes the Vulkan backend

- **Where**: `crates/wallora-render/src/gpu.rs:186-194`.
- **Assumed**: wgpu picked Vulkan.
- **Another user**: on a GL backend `as_hal::<Vulkan>()` returns `None` and the diagnostic report
  has no Vulkan version. No effect on the wallpaper.
- **Sure**: **code**.
- **Fix**: none needed.

---

## 5. First start and permissions

### A32 — A first start with no configuration folder works

- **Where**: `crates/wallora-app/src/atomic.rs:15-47` (`create_dir_all` on the parent),
  `crates/wallora-app/src/settings.rs:47-65`.
- **Assumed**: nothing.
- **Another user**: no problem; the folders are created on the first write. This is a positive
  result, kept here so it is not re-checked.
- **Sure**: **code**.
- **Fix**: none.

### A33 — A failed write is printed on stderr only

- **Where**: `crates/wallora-app/src/settings.rs:63`, `crates/wallora-app/src/collections.rs:80`,
  `crates/wallora-app/src/bugs.rs:37`, `crates/wallora-app/src/accent.rs:213`.
- **Assumed**: the configuration folder is writable.
- **Another user**: a read-only home, a full disk or a folder owned by another account makes every
  setting silently ineffective: the switches move, nothing is saved, and the window says nothing.
- **Sure**: **code**.
- **Fix**: show the write error in the bottom bar.

### A34 — An empty library (no Steam, no Wallpaper Engine)

- **Where**: `crates/wallora-library/src/lib.rs:236-252`.
- **Assumed**: at least one readable library folder.
- **Another user**: `scan_folders` skips unreadable folders and the grid is empty. What the window
  shows then (an empty grid or a message) was not traced in this audit.
- **Sure**: **code?** for the window.
- **Fix**: check the empty state and, if it is bare, point at the Workshop page.

### A35 — No Wallpaper Engine: scenes are refused, in French only

- **Where**: `crates/wallora-app/src/launch.rs:459-462`.
- **Assumed**: Wallpaper Engine is installed in Steam.
- **Another user**: a scene wallpaper is refused with *"Dossier de Wallpaper Engine introuvable :
  installe Wallpaper Engine dans Steam"*. Videos still play. The message is not translated.
- **Sure**: **code**.
- **Fix**: pass the message through `tr()`.

### A36 — The Steam helper must sit next to `wallora-app`

- **Where**: `crates/wallora-app/src/steam.rs:60-72`.
- **Assumed**: `current_exe().parent()/wallora-steam` exists.
- **Another user**: a package that installs the two programs in different folders, or an AppImage
  where `current_exe()` points into the bundle, gives `Failure::NoHelper`. The message is already
  translated.
- **Sure**: **code**.
- **Fix**: look in `PATH` as a second place.

### A37 — `kill` reaches other installations' players

- **Where**: `crates/wallora-app/src/launch.rs:299-350`.
- **Assumed**: every process named `wallora-view`/`wallora-wayland` with the right flags belongs
  to this installation.
- **Another user**: on a machine with several accounts, another user's player cannot be killed
  (the `kill` fails and is ignored): no harm, but a stray stays. With `hidepid=1` the other
  user's players are invisible, which is the same outcome.
- **Sure**: **code**.
- **Fix**: none needed.

### A38 — `wallora-report` reads the machine's names

- **Where**: `crates/wallora-report/src/privacy.rs:62-65`,
  `crates/wallora-report/src/machine.rs:197-238`.
- **Assumed**: `/proc` and `/etc/hostname` are readable.
- **Another user**: a missing `/proc` gives empty fields; the redaction still applies. No crash
  (`unwrap_or_default` everywhere).
- **Sure**: **code**.
- **Fix**: none needed.

### A39 — A user name with spaces or non-ASCII characters

- **Where**: `crates/wallora-app/src/autostart.rs:52-67` (`exec_quoted` quotes the path),
  `crates/wallora-app/src/launch.rs:487-507` (one argv element per `--setenv` and per
  `--property`), `crates/wallora-app/src/main.rs:143-147`.
- **Assumed**: nothing special.
- **Another user**: no problem found. Paths are quoted in the autostart entry, passed as single
  arguments to `systemd-run`, and `failed()` replaces `HOME` on a UTF-8 string.
- **Sure**: **code**.
- **Fix**: none.

### A40 — A home on another disk

- **Where**: `crates/wallora-app/src/atomic.rs:39-46` (the parent folder is synced),
  `crates/wallora-app/src/launch.rs:255-268`.
- **Assumed**: nothing special.
- **Another user**: no problem found. The launch lock lives in `XDG_RUNTIME_DIR`, never on the
  home disk.
- **Sure**: **code**.
- **Fix**: none.

---

## What Part B covers

A1, A2, A6, A7, A8, A9, A10, A11, A12, A14 (as a `PATH` lookup only) become a "Required
programs" group in Settings → « Lecture », and A1/A2 get a translated message in the bottom bar
instead of a raw error.
