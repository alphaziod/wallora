# Working on Wallora

## Checks

Run these commands from the repository root. Cargo uses cached dependencies in offline mode; a fresh clone has no cache yet, so run `cargo fetch` once before any `--offline` command. The first build downloads the prebuilt V8 static library (network required); later builds reuse the copy under `target/`.

```sh
cargo build --offline --release
cargo test --offline --release --workspace
cargo clippy --offline --release --workspace --all-targets -- -D warnings
cargo metadata --offline --format-version 1 --no-deps
tools/check-privacy.sh
tools/check-docs.sh
tools/check-all.sh
```

`tools/check-all.sh` runs all of the above and reports the GPU-backed renderer tests as their own `GPU-tests` line: without a Vulkan adapter they only pass because `WALLORA_ALLOW_GPU_SKIP=1` is set, never silently. Keep configuration, data, cache and Steam folders read-only during development, and launch players from `target/release/`. Never run `tools/install-local.sh` or `tools/uninstall-local.sh`: they write into `~/.local` where the user's installed Wallora lives.

## Workspace

| Crate | Role and executable |
| --- | --- |
| wallora-app | GTK library, Workshop and settings. `wallora-app`. |
| wallora-audio | Sample capture and audio spectrum. Library. |
| wallora-desktop | Desktop and output detection, settings and playback rules. Library. |
| wallora-formats | Readers for Wallpaper Engine containers, textures and models. Library. |
| wallora-inspect | Dumps supported binary formats. `wallora-inspect`. |
| wallora-library | Library discovery, saved wallpaper values and Steam protocol parsing. Library. |
| wallora-render | GPU renderer and asset lookup. `wallora-play`. |
| wallora-report | Diagnostics: schema, export, live collection, redaction. `wallora-report` and `wallora-snapshot`. |
| wallora-scene | Project, scene and animated property models. Library. |
| wallora-script | SceneScript runtime in V8, QuickJS as fallback (`WALLORA_JS=quickjs`). Library. |
| wallora-shaders | Shader translation and validation. Library. |
| wallora-steam | Optional Steamworks helper. `wallora-steam`. |
| wallora-view | GNOME and X11 reader. `wallora-view`. |
| wallora-wayland | Wayland layer-shell reader. `wallora-wayland`. |

## Local files

- Configuration in `${XDG_CONFIG_HOME:-~/.config}/wallora`. Settings are in `config.json`, collection membership in `collections.json`, and per-wallpaper overrides in `proprietes/<id>.json`.
- Data in `${XDG_DATA_HOME:-~/.local/share}/wallora`. Wallora's downloads and SteamCMD login data live under this directory.
- Cache in `${XDG_CACHE_HOME:-~/.cache}/wallora`. This includes playback logs and Workshop previews. Treat the user's config, data, cache and Steam folders as read-only during development.

## Contributions

- Keep existing formatting. Use targeted changes and avoid workspace-wide formatting.
- Write user guides in English and French. Keep developer documentation and commit messages in English.
- Use synthetic test inputs. Keep Wallpaper Engine and Workshop assets out of the repository, and keep personal information out of files and command output.
- Run offscreen tests by default. Launch desktop players, act on the Steam account, install packages or publish only with explicit authorization.
