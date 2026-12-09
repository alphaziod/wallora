# Wallora bug hunt: instructions for an AI coding agent

You are helping a Wallora user report a wallpaper that shows badly. Your job: find the most likely
cause **from the terminal**, then write one short, precise report the user will post. You are not
asked to fix it (a fix is welcome as a suggestion, never as a commit or a push).

## Budget first: the user pays for your tokens

- Aim for **about 25 commands**. At 40, stop and write the report with what you have.
- Never print whole big files (`scene.json` can be megabytes, scripts are long). Use `grep`,
  `head`, `python3 -c` one-liners that print only what you need.
- Check the **known causes** table below before digging: if the symptom is there, confirm it in
  two or three commands and write the report.
- One wallpaper per session. If the user lists several, ask which one matters most.

## Hard rules

- **Never start the app or a player** (`wallora-app`, `wallora-view`, `wallora-wayland`): they take
  over the user's desktop. Everything below runs offscreen.
- **Never write** in the Steam folders, in `~/.local/share/wallora/` or in `~/.config/wallora/`.
  Work in a temporary folder (`mktemp -d`).
- Never install packages, never run `sudo`, never push or commit.
- Before reading images, check with the user: rendered wallpapers may show content they would
  rather not share. Numbers (brightness grids, column checks) usually answer the question.

## What Wallora is (in 30 seconds)

Wallora plays Wallpaper Engine Workshop wallpapers natively on Linux (Rust, wgpu/Vulkan). A scene
wallpaper is a folder `<workshop id>/` with `project.json` (title, user properties) and
`scene.pkg` (a package holding `scene.json`, textures `.tex`, puppets `.mdl`, materials, effects,
shaders, scripts). Shared engine files (`effects/`, `shaders/`, `materials/` common to all
wallpapers) come from the user's Wallpaper Engine install, linked as `~/.local/share/wallora/assets`.

| Crate | Role |
|---|---|
| `wallora-formats` | `.pkg`, `.tex` (textures, videos, sprite sheets), `.mdl` (puppets) readers |
| `wallora-scene` | `scene.json` and `project.json` model, user properties |
| `wallora-render` | Renderer: `layers.rs` (scene → layers, parallax, textures), `gpu.rs` (draws, effects, samplers), `particles.rs`, `puppet.rs`, `text.rs`, `video.rs` |
| `wallora-shaders` | Translation of the engine's GLSL shaders to Vulkan |
| `wallora-script` | SceneScript (JavaScript) host |
| `wallora-report` | The diagnostic report |

## Setup (once)

```sh
git clone https://github.com/alphaziod/wallora && cd wallora
cargo build --release          # a few minutes the first time
```

Find the wallpaper folder (the number is in its Workshop address, or in the report's title line):

```sh
ID=1234567890
for d in ~/.local/share/Steam/steamapps/workshop/content/431960/$ID \
         ~/.local/share/wallora/steam/steamapps/workshop/content/431960/$ID; do [ -d "$d" ] && W=$d; done; echo "$W"
A=~/.local/share/wallora/assets
```

## The tools (all offscreen)

1. **What the engine saw**: `target/release/wallora-report "$W" --text | head -150`
   Start with **FINDINGS**: the known causes Wallora spots itself (video textures, frames of 0 s,
   strong parallax, layers drawn off screen, pictures to choose, sounds, 3D, script errors,
   slowness). Then TEXTURES (one line each: format, size, flags), ENGINE (`resource_issues`,
   `script_errors`, `skipped_effect_passes`, `shader_refusals`, `ignored_objects`) and LAYERS (one
   line each: position, size, depth, blend, effects, and where it lands on each screen, `OFF SCREEN`
   included). When the user played the wallpaper, layers and speed come from their real screens.
   Several folders give one report (`wallora-report DIR1 DIR2 … --text`), the machine once.
2. **The user's own report**: often already pasted in the issue (« Créer le rapport » in the app).
   Read its FINDINGS before running anything.
3. **A render, with the list of layers drawn**:
   `target/release/wallora-snapshot "$W" /tmp/x/out.png --assets $A --width 1280 --time 3 --verbose`
   Each `drawn:` line gives the layer name, blend mode and its four corners in scene pixels; the
   last line compares the render with the author's preview (lower is closer; random wallpapers vary
   by ±1.5 from run to run).
4. **Hide layers** to find the guilty one: `WALLORA_HIDE=12,34 target/release/wallora-snapshot …`
   (object ids from `scene.json`).
5. **Read the scene** without the app: extract `scene.pkg` (format: u32-prefixed strings; header
   string, entry count, then per entry name / offset / size, then the data):

```python
# python3 -I pkgx.py scene.pkg OUTDIR   — extracts every file of the package
import struct, sys, os
d = open(sys.argv[1], 'rb').read(); p = 0
def u():
    global p; v = struct.unpack_from('<I', d, p)[0]; p += 4; return v
def s():
    global p; n = u(); v = d[p:p + n]; p += n; return v.decode()
s(); entries = [(s(), u(), u()) for _ in range(u())]; base = p
for name, off, size in entries:
    assert '..' not in name
    f = os.path.join(sys.argv[2], name); os.makedirs(os.path.dirname(f), exist_ok=True)
    open(f, 'wb').write(d[base + off:base + off + size])
```

   Then print only what matters, e.g. the top-level objects:
   `python3 -c "import json;[print(o.get('id'),o.get('name'),o.get('image') or o.get('particle') or ('text' if 'text' in o else ''),o.get('origin'),o.get('parallaxDepth')) for o in json.load(open('OUT/scene.json'))['objects']]"`
6. **Test a hypothesis** by copying the extracted folder (plus `project.json`) and editing its
   `scene.json` (hide an effect: `"visible": false`), then render that folder: a folder without
   `scene.pkg` is read as loose files.
7. **Check pixels with numbers** (PIL/numpy): a brightness grid
   (`img.convert('L').resize((32,18))` printed as characters), a full-height thin line (a column
   whose difference with its neighbours is large on ~100 % of rows), the colour of a region.

## Known causes: check these first

| Symptom the user describes | Likely cause | Where | Status |
|---|---|---|---|
| Thin lines along the edges of a layer | Texture or effect buffer sampled with repeated edges | `gpu.rs` `sampler_for`, `clamp_sampler` | Fixed 2026-12; report if still seen |
| A still image shown as a huge blurry close-up | Texture flagged animated whose frames all last 0 s | `layers.rs` `frame_at`, first frame `uv` | Fixed 2026-12 |
| Very slow, low fps, a CPU core busy | Video texture (`.tex` flag `0x20`, an MP4 inside), large or high frame rate | `video.rs` `Stream`; `cpu_ms_per_frame` in the saved report | Decoding capped at 60 fps; still heavy above 2560 px |
| Clock or text missing, or off-screen, moves a lot with the mouse | Camera parallax with a large `parallaxDepth` (e.g. 4) pushes it out: offset = (origin − camera point) × `cameraparallaxamount` × depth | `layers.rs` `parallax` and its use in `build_with` | Open: the formula fits normal depths, not large ones |
| Character (puppet) missing, or "model unreadable" in the report | `.mdl` version not read (`MDLV`, `MDLS`, `MDLA` tags) | `wallora-formats/src/mdl.rs` | v16–v23 read; give the exact tags |
| Puppet blink or mouth looks wrong | Bone opacity tracks or the second per-bone float track of `MDLA0006` (meaning unknown) | `mdl.rs` `animations`, `puppet.rs` | Open |
| Plain colour background and a switch, "customizable" in the title | The wallpaper wants pictures chosen by the user (`scenetexture` properties) | Wallpaper settings → pick « Image » | Not a bug |
| `script error … Unexpected token` | Often a typo in the author's script (`}}}`): Wallpaper Engine refuses it too | `script_errors` | Not a Wallora bug if the source is broken |
| Fire or heat-haze particles nearly invisible on a dark background | Refracting particles multiply the background (as the engine does) | `gpu.rs` `fs_refract_add` | Expected |
| "scene sound not played" | Scene sounds are not played yet | `layers.rs` | Missing feature |
| 3D scene (perspective camera, models, lights) looks wrong: camera too close or far, wrong lighting, missing shadow, flat or black material | Partial support written without a real 3D wallpaper to check it: camera placement, light key names (`radius`, `exponent`, `innerangle`, `outerangle`), the axis a directional light shines along (`WALLORA_LIGHT_AXIS=+z/-y/…` to try others), normal maps (`NORMALMAP=1` renders ambient only), `MDLV0013` models refused | `scene3d.rs` `build`, `gpu.rs` `draw_scene3d` | Open: every 3D report helps. Quote the camera and light objects of `scene.json` with their raw keys, and the model tags |
| Meshes made by scripts | Not supported yet | — | Missing feature |

## The report to write (paste-ready, under 40 lines)

```
Wallpaper: <title> (<workshop id>)
What looks wrong (user's words): …
Screenshot/video: <ask the user to attach one: it helps a great deal>
Engine report: <the 3–6 relevant lines of wallora-report, not all of it>
Likely cause: <one sentence> — evidence: <commands run and their key numbers>
Where in the code: <file:function>
How to reproduce offscreen: <the one command>
Not checked / unsure: …
```

Give it to the user, remind them to add the screenshot and to post it with the
"Wallpaper shows badly" form at https://github.com/alphaziod/wallora/issues/new/choose.
