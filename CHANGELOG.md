# Changelog

Changes awaiting release follow the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [Unreleased]

## [0.24a] - 2026-12-19

### Added
- Settings: « Convert videos that are too heavy », on by default. It only concerns computers whose ffmpeg has no H.264 decoder (openSUSE, Fedora's ffmpeg-free).

### Changed
- While such a video wallpaper is converted, a still notice in French and English is shown instead of the video, which no longer plays slowly on the processor meanwhile. The wallpaper and its sound start when it is ready.
- The converted video has the size the screens need: a 4K video on 1080p screens takes less than half the work.

### Fixed
- Update failed with « No such file or directory » when Wallora's own program had been replaced (a new build, a package update) while the app was open.
- Images cut into a mesh without bones in an old format (`MDLV0013`) were reported as an unreadable model and drawn as a plain picture.

## [0.23a] - 2026-12-19

### Fixed
- Video wallpapers took more than a processor core, and 4K ones played in slow motion, where ffmpeg comes without its H.264 decoder (openSUSE, Fedora's ffmpeg-free). Wallora now makes a VP9 copy of the video in the background the first time it plays, and uses it from then on.

## [0.22a] - 2026-12-19

### Fixed
- After an update, Wallora's entry in the applications menu had no icon. Wallora now adds it at start when it is missing.

## [0.21a] - 2026-12-19

### Fixed
- With OpenGL chosen as the renderer, no wallpaper started on niri, Sway, Hyprland and KDE under Wayland: Wallora said no graphics card was found. That message now appears only when there really is none.
- Steam login said « steamcmd kept no session » and asked for the password again when steamcmd had kept its session in `Steam/` instead of `.steam/` (a first login on a fresh install). Log out now erases that session too, and its folder is closed to other accounts.

## [0.20a] - 2026-12-16

### Added
- On KDE Plasma 6, Hyprland and Sway, Wallora can pause a covered screen and switch wallpapers when the foreground app changes. Shortcuts offers commands for Plasma and configuration lines for Sway and both Hyprland formats.
- On desktops without a systemd user manager, Wallora restarts a crashed wallpaper after three seconds, up to ten starts in four minutes. Playback and rotation also work when the session has no runtime directory.
- Safe mode in Settings → Library limits browsing, search, collections, rotation, shortcuts and trials to wallpapers for everyone. While it is on, right-click a library card to exclude a wallpaper yourself or undo the last exclusion in the library. Safe mode keeps the current wallpaper playing and remembers your previous preferences.
- Video wallpapers play their own sound track, with the wallpaper's « Son du fond » switch, the global volume and mute, and the pause, like the sounds of scenes. A video without a track stays silent.
- The library also finds Steam installed from Flathub and Steam in `$XDG_DATA_HOME/Steam`.

### Changed
- A wallpaper whose picture does not move is no longer drawn again at every frame: the screen keeps showing it, and it is presented once a second. Under GNOME, the compositor no longer composes the wallpaper's window for nothing. Anything that moves (time, video, particles, the pointer while it moves, sound) is drawn as before.
- The interface language follows `LANGUAGE`, `LC_ALL` and `LC_MESSAGES` as well as `LANG`, in the order gettext uses. A language chosen in Settings still wins.
- A video wallpaper is refused with a clear message when `ffmpeg` or `ffprobe` is missing, instead of stopping at start.
- When the only graphics device is the processor (no driver for the card), the app's journal says so after the wallpaper starts.
- GNOME screen tracking, pointer effects, desktop settings and GameMode use the built-in D-Bus and GSettings clients. Wallora also supports session buses on abstract sockets.
- One click on Update downloads the AppImage, checks its size and GitHub SHA-256, updates the desktop and any enabled login entries, then restarts Wallora. This also works for builds from source. Settings → Library → Updates lets you return to the previous version.

### Fixed
- Video wallpapers were silent: their sound track was never played.
- A Steam library file with a folder name that is not valid UTF-8 no longer hides every Steam library.
- Settings, the launcher and the wallpaper now agree when `XDG_CONFIG_HOME` is a relative path (it is ignored everywhere, as the XDG rules ask).
- `steamcmd.sh` on `PATH` and a Steam helper installed in another folder than the app are found.
- The app no longer starts without a home folder (`HOME` unset or relative), which wrote its settings in the folder it was started from.
- Connecting, moving, rotating or resizing a display keeps its wallpaper and framing without restarting playback. New Wayland outputs also receive a picture while playback is paused.

## [0.16a] - 2026-12-14

### Added
- The right-click menu of a card has « S'abonner » / « Se désabonner… » for Workshop wallpapers, and « Supprimer du disque… » for every wallpaper (Steam's folder, your own folders, the test base), not only those Wallora downloaded. A wallpaper subscribed in Steam's folder is unsubscribed first (Steam would download it again). Links and folders without a `project.json` are never deleted.
- « Télécharger et essayer » in the Workshop panel: once downloaded, the wallpaper is put on every screen and Wallora asks « Garder ? Oui / Non ». No brings back the wallpaper of before (and each screen's own one) and deletes the new one from the disk. Several asked at once download one after the other, and each one that has come waits until the question about the previous one is answered. No deletes every copy of it.

### Changed
- « Sensible » and « Mature » have their own switch in Settings → Bibliothèque: either can be hidden (« Sensible » follows the old mature switch until it is changed). The library, the Workshop's search and filters, collections, rotation, shortcuts and automatic switching follow both.
- The counts of the library menu (favourites, test base, « À signaler », collections) and of the Rotation page leave out the wallpapers hidden by those settings: 20 wallpapers, 5 of them hidden, read 15. The library's own count no longer says how many are hidden.
- Back on the library tab, the library is read again and the wallpaper playing is selected, its settings in the details panel. Back on the Workshop tab, the subscriptions, what is on the disk and the hidden ratings are read again.
- A wallpaper the Steam client downloads without a subscription is moved into Wallora's folder: Steam keeps no copy of it (it used to stay twice on the disk). Subscribed wallpapers stay in Steam's folder.

### Fixed
- The Workshop page no longer says « Déjà sur ce disque » for a wallpaper deleted since the page was opened: it looks at the disk each time.
- Animated parts (puppets) drawn with opaque blending no longer show a black rectangle around them (an eye of 3764725758 had a black box over the face): they are placed with their transparency, as Wallpaper Engine draws only their mesh.
- Soft edges of animated parts (puppets) are no longer darkened: their transparency was applied twice, which drew a dark line along them (the elbow of 3764725758).
- Animated parts that move past their layer's edges are no longer cut (an arm of 3764725758 stopped in a straight line): a puppet without effects is drawn over the whole area its mesh reaches.

## [0.15a] - 2026-12-13

### Added
- « Rayon de l'X-ray » in the settings of a wallpaper with the X-ray effect: makes the circle that shows the other picture under the cursor bigger or smaller (1 = the author's own).

### Fixed
- Cursor effects (X-ray, ripples) keep up with the cursor: while it moves, the wallpaper is drawn at the screen's refresh rate, and the GNOME extension reads the cursor every 4 ms instead of 16 (takes effect at the next login).
- With two screens showing the same wallpaper, the screen without the cursor no longer draws the cursor effects (X-ray, ripples) at the other screen's position: each screen sees the cursor where it is relative to itself.
- The cursor is given to shaders the right way up (0 at the top, as Wallpaper Engine gives it): the X-ray effect now shows under the cursor instead of mirrored vertically, and so do cursor ripples and eyes that follow the cursor.

### Changed
- « Télécharger » works as in Wallpaper Engine: no window any more. The wallpaper is in the library from the click on, its card filling up (percentage, megabytes done and in all), and the Workshop card and details panel show the same progress. Steam's password or Steam Guard code is asked in the details panel. A download goes on when the tab changes or the subscriptions window closes (closing that window used to stop it), can be cancelled or tried again from its card, and is written in the journal. « S'abonner » is unchanged.
- When the Steam client runs, it downloads the wallpaper itself, as with Wallpaper Engine (with its progress on the card), so Steam is no longer logged out by a download. A wallpaper not subscribed to is copied into Wallora's folder. steamcmd is only used when Steam is closed or offline.
- When Steam is offline, « S'abonner » says so in French and how to fix it (Steam menu → Go Online) instead of Steam's English error. steamcmd logs in with the same account and Steam logs its client out (« Session Replaced »); the details panel now says it while a download runs.
- Workshop previews are shown whole and sharper: square cards instead of cropped ones, previews fetched at 512 pixels instead of 384, and the details panel loads a 1024-pixel version of the picked wallpaper (Steam never enlarges: most previews are 860 to 900 pixels; animated GIF previews stay the size their author made them). Previews kept at the old size are removed and fetched again.

## [0.14a] - 2026-12-11

### Fixed

- A pause from the « pause » shortcut no longer stays hidden: it was kept across sessions, and the wallpaper stayed frozen with nothing saying why. Applying a wallpaper, by hand or at login, now lifts it, and the app shows a « paused » banner with a Resume button while it holds. New playback settings keep it.

## [0.13a] - 2026-12-11

### Changed

- The title bar's update button only updates: nearly see-through while Wallora is up to date, « Mettre à jour 0.xx » when a version is out, then « Redémarrer ». The release notes, the hourly search and going back to the previous version are in Settings › Library › Updates.

### Fixed

- Under an isolated GNOME session, start with the session found no wallpaper to play: the autostart entry now carries the app's own config, data and cache folders.
- The theme colour button shows the colour the desktop really gets (from the preview when the author left it black).
- A GNOME wallpaper left running after the GNOME session ended (another desktop, the login screen) no longer restarts every minute forever: it stops once no GNOME Shell of this user is running. A shell crash still brings it back.
- The portrait framing question no longer comes back at every apply after a centred choice or a closed question, and is not asked for wallpapers that are portrait themselves. A horizontal screen is never asked.

### Added

- **★ Favourites** can rotate like a collection (Rotation page, random-wallpaper shortcut, presentable mode, profiles): the starred wallpapers, with no collection to make.
- A problem report ends with the last 40 lines of Wallora's journal; the other wallpapers and the collection names are hidden.
- When Valve's Steam library is missing, the Workshop page (and the welcome page) ask whether to fetch it: a download of the steamworks-sys package from crates.io that Wallora is built with (4.4 MB, archive and library checked against pinned checksums, only that file kept, nothing done if the library is already there), a copy from this PC's Steam games, or a file you pick. The page then loads again.
- A Journal tab and `~/.local/state/wallora/journal.log`: one line per thing Wallora did (wallpapers, rotation, shortcuts, profiles, extension, updates, errors, crashes), from every Wallora program; the player's log in the same tab.
- A shared compatibility list (`docs/compatibility.tsv`), started with the 199 wallpapers of the test base.
- Under Hyprland, the Shortcuts page gives `bind` lines to copy into `hyprland.conf`.
- The AppImage build can use a local runtime offline and keeps the previous AppImage when packing fails. AUR and Flatpak recipes are kept for local tests only; releases ship the AppImage.
- Local Web wallpapers render HTML, CSS and JavaScript at 1280 × 720 on a private display. Only local resources are supported. Network access, sound and Wallpaper Engine callbacks are unavailable. Requires Bubblewrap, xvfb-run, Xauth, Python 3 with PyGObject and Cairo, GTK 3 and WebKitGTK 4.1.
- 3D materials using the standard tangent basis support RG88 and alpha/green normal maps.
- Older MDLV0013 puppet meshes now play their skeletal animation tracks. Event callbacks are ignored.
- Per-wallpaper framing for landscape and portrait screens, with a portrait preview in the library.
- Rotation by collection and screen, shuffled rounds or ordered playback, pause and back/forward history.
- Shortcuts show a brief desktop notification with the result of the action.
- Native X11 shortcuts work with the library closed. Set them in Shortcuts without editing the window manager configuration.
- A banner links to Settings to install or update the GNOME extension and restore the previous version.
- GNOME pauses a covered screen by default when its top window is maximized.
- Presentable mode remembers a wallpaper per screen and restores each rotation timer after a global or individual toggle.
- The local orientation filter uses cached scene, video or preview dimensions alongside text search.
- Each screen has Fill, Fit with blurred or coloured margins, Stretch and Center modes.
- The player and rotation can run without a systemd user manager.
- A local time range or the foreground application selects between two wallpapers per screen.
- A Shortcuts tab: keys to open Wallora, put a random wallpaper on every screen or one screen, take one from a collection, go back, pause, and the presentable mode. No key is set by default; `wallora-app --action NAME` runs them too. GNOME gets them as its own custom shortcuts; niri and Hyprland get lines to copy.
- Work, Game and Night profiles switch wallpapers and playback settings together with a shortcut.

## [0.12a] - 2026-12-10

### Changed

- Updates moved from Settings to a button in the title bar, next to « reload the library »: a download arrow that lights up with « Mise à jour » when a new version is out. It opens the same menu (version, notes, install, restart, going back, look at start). The banner is gone.

## [0.11a] - 2026-12-10

### Added

- Updates from GitHub, in Settings → Wallora: the new version's notes, then download, checksum check and install in one click (AppImage); the version replaced is kept and one click goes back to it. Wallora can look for a new version at start (a banner says it; can be turned off).
- Favourites: a star on every card and in the details, and a « Favourites » view.
- Colour picker: a button beside every colour setting of a wallpaper takes a colour from its picture.
- Settings → Wallpaper Engine files: says where they are found and copies them (about 85 MB) into Wallora, so that Wallpaper Engine can be uninstalled from Steam.

### Changed

- Lighter on the graphics card: effects are drawn at the size they are shown, render targets are reused, one submission per frame (a measured wallpaper: 10.6 ms -> 2.9 ms of GPU per frame).
- Games come first: the wallpaper's GPU work runs at a low priority, and the other screens slow to 30 frames per second while any fullscreen window shows (with or without GameMode).

### Fixed

- Openbox, i3, Xfce (X11): the wallpaper rests while the X server turns the screens off (it kept drawing with the screens off).
- A wallpaper follows a screen that is turned (landscape and portrait).
- The player starts as soon as the display answers after a session change.
- On a real X server, a game pauses the wallpaper only while it shows.

### Known limits

- 3D scenes cannot work 100 % yet.
- No start without systemd yet (planned for the next version).
- Updating from 0.01a: download this version by hand once; later updates come from the app.

## [0.01a] - 2026-12-09

First public alpha, as an AppImage (`Wallora-x86_64.AppImage`, glibc 2.39+).

### Added

- A welcome page on first start: what the system has, what is left to set up (GNOME extension, Wallpaper Engine, Steam account, Valve's `libsteam_api.so`), and the language.
- English translation of the whole app; the language is chosen in Settings.
- Choice of renderer in Settings (Vulkan by default, OpenGL), with an automatic fallback to OpenGL.
- Per-screen wallpapers and framing for vertical screens.
- Video frames converted from YUV to RGBA by the graphics card (4K video: ffmpeg 143 % -> 51 % of a core).
- A disk cache of translated shaders (second start of a wallpaper about ten times faster).

### Fixed

- The previous wallpaper no longer flashes between two wallpapers (GNOME and X11).
- Openbox (X11): the desktop's right-click menu opens again over the wallpaper.

### Known limits

- 3D scenes cannot work 100 % yet: they were written without a real 3D wallpaper to check them. Reports of 3D wallpapers are especially welcome.
- No start without systemd yet (planned for 0.03a).


### Added

#### 2026-12-07

- `GetState` reports what every live copy shows (its screen and the Wallora window's process), and the launcher checks after a wallpaper change that every screen really shows the new one, restarting the service once when a copy did not follow (GNOME extension, `wallora-app`, `wallora-desktop`).
- `tools/check-all.sh` gates a build, the workspace tests, clippy, the privacy and docs checks, and the GPU-backed renderer tests as their own reported step.
- `tools/check-privacy.sh` and `tools/check-docs.sh` (with `tools/privacy-allow.txt` and `tools/docs-banned-words.txt`), keeping personal information and banned wording out of the tree.
- A GitHub Actions CI building in an Arch Linux container, with a cache for the prebuilt V8 static library.
- Packaging: an AUR `PKGBUILD` (namcap-checked), an AppImage build script, and the GNOME extension pack script.
- `WALLORA_ALLOW_GPU_SKIP`: a missing GPU adapter fails the GPU tests unless the skip is asked for explicitly, and the shared `gpu_or_skip` guard keeps every GPU test on the same rule; the `GPU-tests` step enumerates the guarded targets from the sources so new GPU test files are covered.
- `tools/install-local.sh` and `tools/uninstall-local.sh` for a manifest-tracked user installation.

#### 2026-12-08

- Under GNOME's Wayland session the wallpaper follows the mouse again: the extension reports where the pointer is, and the presses made on the wallpaper itself, over the session bus, and the player hands them to the scene (mouse parallax, cursor and click effects). The pointer is only read while a Wallora window exists, and the shell loads the new extension at the next login (`GetState` says whether the one it runs does).
- `gnome-extension/tests/pointer-relay.test.mjs` runs the extension's pointer relay outside GNOME Shell (Node 22.15 or later; not part of `tools/check-all.sh`).
- `gnome-extension/tests/get-state.test.mjs` runs what `GetState` reports (the screens, the windows that can cover them, what every live copy shows) and how the copies follow a wallpaper change outside GNOME Shell; `gnome-extension/tests/harness.mjs` loads the extension for both tests (Node 22.15 or later; not part of `tools/check-all.sh`).
- `perspective: true` image layers that left the canvas plane (a depth, or a tilt about X or Y) are drawn in perspective, at their place among the flat layers, through a camera fitted to the canvas (`perspectiveoverridefov`, 90° without it). A layer lying in the canvas plane stays a flat layer as before (`wallora-render`).

### Fixed

#### 2026-12-09

- The wallpaper service to start is one the systemd manager does not know: a unit left active or half loaded by the previous wallpaper made `systemd-run` fail ("A unit with this name already exists"), and no wallpaper could be applied any more until the session ended (`wallora-app`).
- A launch whose lock cannot be taken does not go through: the wallpaper used to start without its lock, and two of them could start at once (`wallora-app`).
- The last wallpaper applied is written in one step: a file cut short by a crash was read as no wallpaper at all, and `--apply` without a folder then failed (`wallora-app`).
- The bugs, the collections and the Workshop previews are written through a temporary file of their own: a link left where it went was written through (`wallora-app`).
- The launcher's source holds no NUL byte: the file was "binary" for grep and ripgrep, and went missing from every search (`wallora-app`).
- Two identical screens (a mirror) are matched one by one: the second monitor was always taken for the first one, and a fullscreen window on the second screen paused the wrong one (`wallora-desktop`).
- The extension's state is read even when it reports no window: the screens, the copies and the overview were lost with it, and the app took the extension for absent (`wallora-desktop`).
- The wallpaper brought back on the screen that did not follow is read from a player only: a process that had taken the old player's pid gave another program's folder (`wallora-app`).
- The `first frame on screen` line is printed only once a window has really presented an image: a frame that could not be presented was announced all the same, and the launcher stopped the previous wallpaper too early (`wallora-view`, `wallora-wayland`, `wallora-desktop`).
- The launcher reads the player's log by a token it gives to the player: a script error that happened to say `first frame on screen` was taken for a frame on screen, and the two streams of the log, opened in two modes on one file, could overwrite each other (`wallora-app`, `wallora-desktop`, `wallora-view`, `wallora-wayland`).
- The still of the wallpaper is written in GNOME Shell's own home, and read at the path the shell sees: it was written in the reader's home, where the shell's user could not read it (`wallora-view`, `wallora-desktop`).
- The screen of a window is looked up again when the window is resized: without the extension the scene was drawn for the old resolution and stretched (`wallora-view`).
- A wallpaper replaced while its still was being captured does not give GNOME its picture any more: the old still was written after the new one, and the overview showed the old background (`wallora-view`, `wallora-desktop`).

#### 2026-12-08

- Give the engine's shaders the layer's tint in the 3D pass (`g_Color4`, `g_Color`, `g_Alpha`): the engine's image shaders multiply their texture by it, so an image layer of a 3D scene, and a `perspective: true` one, drew nothing at all (`wallora-render`).
- The AppImage build script fetches the crates before building offline, so a fresh clone no longer fails on its first dependency (`packaging/appimage`).
- Placing and minimising a Wallora window no longer throws into GNOME Shell's own handlers: a failure (a screen unplugged between two reads) is reported and the extension goes on (GNOME extension).
- Read GNOME's screens again when the extension reports a monitor the player does not know (a screen plugged in, a resolution changed since the player started): until then every window of that screen was taken for a window of no screen, and a fullscreen one paused nothing (`wallora-desktop`).
- A screen whose scale is not a positive number is left out of the screens read from GNOME: a scale of 0 made its logical size infinite, and such a screen held every pointer position and every window (`wallora-desktop`).
- Size-gate every uniform block of a shader's stages, not only the first one: a second, huge block used to pass the gate and reach the driver's compiler (`wallora-render`).
- Mask any environment assignment in a report, however short its variable name: `TZ=Europe/Paris` used to pass and told where the reporter lives (`wallora-report`).
- When the extension's copies do not follow a new wallpaper, the older wallpaper is started again on the screen that did not follow, next to the new one: stopping everything to restart the new one left a bare desktop for about ten seconds (`wallora-app`).

#### 2026-12-07

- Pin the player's `XDG_CONFIG_HOME` and `XDG_DATA_HOME` to the folders the app itself uses: a unit inherits the session's environment, and in an isolated session (own `XDG_CONFIG_HOME`/`DCONF_PROFILE`) the player watched an empty properties folder while the app saved to the real one — saved properties (background choices…) never reached it, neither at start-up nor live (`wallora-app`).
- Stop the previous wallpaper only after the new one has become GNOME's own picture: during the live copies' handover the desktop picture was exposed, and it was still the older wallpaper for a second or two (`wallora-app`).
- Render snapshots with the settings saved in the app, like the player does: a wallpaper with switched properties (background choices…) was snapshotted with the bare defaults (`wallora-report`).
- Wait a few seconds for the Wallora GNOME extension when GNOME Shell has just started: at login its bus name is not owned yet, and the wallpaper took the X11 fallback instead of the extension's native Wayland path (`wallora-app`).
- In the extension mode too, give GNOME a still of the current wallpaper as its desktop picture: between two wallpapers, and everywhere a live copy fails to follow, the fallback was a still left by an earlier wallpaper (`wallora-view`).
- Restart the wallpaper service when the renderer dies (a screen changing mid-frame killed one through a surface reconfiguration), instead of leaving GNOME's own picture up for the rest of the session (`wallora-app`).
- Bound the format readers by the real input: hostile counts declared by a `.mdl` file and compressed-texture block dimensions can no longer drive gigabyte reservations (`wallora-formats`), and a declared LZ4 size is refused past a ratio the format cannot reach.
- Keep a UTF-8 character split across two steamcmd reads whole instead of decoding it as two replacement characters (`wallora-library`).
- Refuse uniform blocks over 64 KiB before anything is created: a Workshop shader's constant array compiled to a span driving a gigabyte allocation on every drawn frame (`wallora-render`).
- Reject an empty Workshop identifier as a collection title, and an empty `ok`/`fail` identifier as a change result (`wallora-library`).
- Fail cleanly on a texture whose first image has no first mip instead of panicking in the inspector (`wallora-formats`, `wallora-inspect`).
