# Wallora diagnostic reports

[Français](diagnostic-report.fr.md)

A report records how Wallora loaded a wallpaper and where the renderer put its layers. It stays local. Review the report before sharing a copy with a bug report.

## Create and find a report

In the app, select a wallpaper and press **Report a problem** in the details panel. The page shows the whole report as text before anything leaves the machine. **Copy the report** puts it on the clipboard; **Copy the name and number** copies only the title and Workshop number. The page uses the report of the last playback when there is one. Otherwise it computes one offscreen, without your screens: apply the wallpaper for a minute and open the page again for the full report.

The GNOME, X11 and layer-shell players save a report after presenting the first frame. They update it at most once a minute during playback and once at orderly shutdown, including SIGINT and SIGTERM. A forced kill can leave the last completed update in the cache.

The cache location is `$XDG_CACHE_HOME/wallora/reports/<id>.json`. Its default is `~/.cache/wallora/reports/<id>.json`. Each wallpaper folder name identifies one report. A successful write replaces the previous file atomically. The new file is readable and writable only by its owner.

Run `wallora-report` to collect a report without creating a PNG or presenting a window. With no `--out`, the command prints the report to standard output. Add `--text` for the text format. It uses Wallora's asset discovery and the saved values for the selected wallpaper.

```sh
wallora-report /path/to/wallpaper --out report.json
wallora-report /path/to/wallpaper --text --out report.txt
```

`--from` reads a saved report instead of a wallpaper, scrubs it again and prints it, for example as text:

```sh
wallora-report --from ~/.cache/wallora/reports/<id>.json --text
```

Add `--report` to the existing offscreen screenshot command to capture its exact image geometry. Build both commands with the workspace or with `cargo build --release -p wallora-report`.

```sh
wallora-snapshot /path/to/wallpaper out.png --assets ~/.local/share/wallora/assets --width 640 --time 3 --report report.json
```

## Schema 1

| Section | Contents |
| --- | --- |
| `machine` | Distribution (`NAME`, `VERSION_ID`, `ID`), kernel, desktop and display protocol, CPU model and core counts, memory in KiB, selected GPU and driver, backend and Vulkan API version, screen sizes, scales, refresh rates and orientations. |
| `wallora` | Package version, Git commit at build time when available, reader, and saved values for `preset`, `fps`, `playbackmaximized`, `playbackfullscreen`, `playbackfocus`, `playbackonbattery`, `gamescreen` and the library's display settings. |
| `wallpaper` | Numeric Workshop ID when available, title, type, content rating, package, scene, texture and model versions encountered, object counts, and changed saved wallpaper properties. |
| `anchors` | Scene size, declared and applied projection, output sizes and cover transforms, plus per-object visibility, origin, scale, angles, size, alignment, parallax depth, blend, effects and rectangles. |
| `engine` | Shader refusals, unavailable resources, deduplicated script errors, ignored objects, skipped effect passes and frame statistics. |

A value is `null` when unavailable. The text export uses the same sanitized values and field names as JSON.

### Rectangles and timing

Coordinates start at the top left of each output. `rect_px` is the projected `[x, y, width, height]` before clipping. `clipped_rect_px` is the portion within the output. The list of rectangles on each object follows the order of `anchors.outputs`. Screens in `machine.screens` describe the display session. A snapshot has one output for its PNG. A live sample includes the surfaces presented in that frame. Hidden, unsupported or empty geometry can have null rectangles.

The renderer calculates bounds from the same scene quads and particle corners it supplies to the GPU, using the same presentation crop. A texture's transparent areas, shader-driven vertex displacement and effects that spread pixels can change the visible footprint. Wallora records a perspective declaration when present. Its current scene drawing uses an orthographic projection.

CPU time covers frame preparation and command submission. GPU time sums timestamped scene commands and is sampled asynchronously in live playback. An unavailable or incomplete GPU sample leaves the average empty. Live timing covers the latest reporting interval. Offscreen render time uses a single measured frame, with FPS left empty. Script errors keep up to 160 characters after redaction and carry occurrence counts. The report keeps up to 512 distinct script errors and counts further occurrences separately.

## Included data and privacy

The report omits account configuration, network interface details, raw environment values, and other wallpapers. Redaction covers the local login and machine names, recognized IP and MAC addresses, Steam IDs, and Steam names known locally or labelled as account names. The collector reads Steam's local account list only to identify names to redact.

Home paths use `~` and login-name segments use `<user>`. Other absolute paths are masked. The export can include author-written wallpaper names, layer names and selected custom properties. Review them before sharing if they contain personal text.
