# Packaging

Releases ship **the AppImage only** (`packaging/appimage/build.sh`). The AUR and Flatpak recipes
below are kept for local tests: they are not published, signed or announced.

## AppImage (release)

Run `packaging/appimage/build.sh` with Podman. It builds inside a Debian 13 container and writes
`target/appimage/Wallora-x86_64.AppImage`; a failed pack keeps the previous AppImage. Building
the container needs network access. Set `APPIMAGE_RUNTIME_FILE` to a local x86-64 runtime to pack
without downloading it.

## AUR (local test only)

Run `makepkg --nosign` in `packaging/aur`. It builds `wallora-git` and the optional
`wallora-steam-git`; Valve's `libsteam_api.so` is not included and must be supplied separately.
systemd and the Web wallpaper tools are optional dependencies.

## Flatpak (local test only)

Run `packaging/flatpak/build.sh` after the AppImage build: it repackages the Debian release
binaries from `target/appimage/build/release`. It needs Flatpak, jq and GNOME Platform 50, checks
the linked libraries inside the runtime, and writes an unsigned bundle to `target/flatpak`. Each
build folder keeps the manifest and the staged binaries. Not checked inside the sandbox yet: host
services (systemd user units, the GNOME extension), Web wallpapers and Steam.
