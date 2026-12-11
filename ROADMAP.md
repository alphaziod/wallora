# Wallora roadmap

[Français](ROADMAP.fr.md)

Where Wallora is heading, step by step. Nothing is promised for a date: the order may change
with your reports. Wallora stays free and runs no server of its own: the Workshop goes through
your Steam client, and whatever is shared lives on GitHub.

## Soon (0.13a – 0.15a)

**Implemented** — Rotation by collection and screen, pause and two-way history.

- Shortcuts show a brief desktop notification with the result of the action.
- Native X11 shortcuts work with the library closed. Set them in Shortcuts without editing the window manager configuration.
- A banner links to Settings to install or update the GNOME extension and restore the previous version.
- GNOME pauses a covered screen by default when its top window is maximized.
- Presentable mode remembers a wallpaper per screen and restores each rotation timer after a global or individual toggle.
- The local orientation filter uses cached scene, video or preview dimensions alongside text search.
- Each screen has Fill, Fit with blurred or coloured margins, Stretch and Center modes.
- The player and rotation can run without a systemd user manager.
- A local time range or the foreground application selects between two wallpapers per screen.
- Work, Game and Night profiles switch wallpapers and playback settings together with a shortcut.

## Next (0.2 – 0.3)

- Local Web wallpapers render HTML, CSS and JavaScript at 1280 × 720 on a private display. Only local resources are supported. Network access, sound and Wallpaper Engine callbacks are unavailable. Requires Bubblewrap, xvfb-run, Xauth, Python 3 with PyGObject and Cairo, GTK 3 and WebKitGTK 4.1.
- 3D materials using the standard tangent basis support RG88 and alpha/green normal maps.
- Older MDLV0013 puppet meshes now play their skeletal animation tracks. Event callbacks are ignored.

## Towards 1.0

1. **Packages**: AUR, Flatpak, signed AppImage.
2. **More desktops, natively**: KDE and Hyprland.
3. **A shared compatibility list**: which wallpapers work, kept in the GitHub repository and
   grown from your reports.
4. **Translations**: made by AI, improved by you. A fix is proposed on GitHub.

## Taking part

Most useful: report a wallpaper that shows badly (see the [README](README.md)). Fixes to the
translations and to the compatibility list are welcome as pull requests.
