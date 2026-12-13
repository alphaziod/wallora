//! The injected pointer must reach the wallpaper. This is the offscreen end of the pointer
//! relay: whatever feeds it (the GNOME extension's D-Bus signals, winit's events on the X11
//! paths) ends in the same two places — `Cache::pointer`, which drives the camera parallax,
//! and `Renderer::set_pointer`, which feeds the shaders (`g_PointerPosition`). The same scene
//! at the same time must draw its layers exactly where the injected cursor puts them.

use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{gpu_or_skip, Assets, Cache, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

const SIZE: usize = 16;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A minimal raw 1×1 RGBA8 texture (`TEXV0005` + `TEXB0001`).
fn tex(pixel: [u8; 4]) -> Vec<u8> {
    let mut t = b"TEXV0005\0TEXI0001\0".to_vec();
    for word in [0u32, 0, 1, 1, 1, 1, 0] {
        t.extend(word.to_le_bytes());
    }
    t.extend(b"TEXB0001\0");
    for word in [1u32, 1, 1, 1, 4] {
        t.extend(word.to_le_bytes());
    }
    t.extend(pixel);
    t
}

/// A wallpaper with one red 4×4 layer in the middle of a 16×16 canvas, whose material uses
/// `fragment`; `general` and `layer` complete the scene.
fn wallpaper(dir: &Path, general: &str, layer: &str, fragment: &str) -> Scene {
    for (name, data) in [
        ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
        ("materials/layer.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["dot"]}]}"#),
        // The layer is placed by the engine's matrix (a shader that ignored it would fill the
        // whole canvas whatever the layer's position).
        ("shaders/img.vert", "
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
uniform mat4 g_ModelViewProjectionMatrix;
void main() { uv = a_TexCoord; gl_Position = mul(vec4(a_Position, 1.0), g_ModelViewProjectionMatrix); }
"),
        ("shaders/img.frag", fragment),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fs::write(dir.join("materials/dot.tex"), tex(RED)).unwrap();
    // `general` and `layer` complete the scene (each with its leading comma, or empty).
    let (general, layer) = (if general.is_empty() { String::new() } else { format!(",{general}") }, if layer.is_empty() { String::new() } else { format!(",{layer}") });
    serde_json::from_str(&format!(
        r#"{{"general":{{"orthogonalprojection":{{"width":16,"height":16}},"clearcolor":"0 0 0"{general}}},
            "objects":[{{"id":1,"image":"models/layer.json","origin":"8 8 0","size":"4 4"{layer}}}]}}"#
    ))
    .unwrap()
}

/// The frame drawn for `pointer` (0..1 from the top left, None: the centre): a fresh cache
/// every time, as a still render does, so that nothing but the pointer differs between calls.
fn frame(gpu: &wallora_render::Gpu, assets: &Assets, scene: &Scene, pointer: Option<[f32; 2]>) -> Vec<u8> {
    let mut cache = Cache::default();
    cache.pointer = pointer;
    let layers = Layers::build_with(scene, assets, &UserValues::new(), 0.0, &mut cache);
    assert_eq!(layers.ignored, Vec::<(usize, &'static str)>::new(), "the layer must be drawn");
    let mut renderer = Renderer::new(gpu, Some(assets));
    renderer.set_pointer(pointer);
    let (_, report) = renderer.render(&layers, SIZE as u32, SIZE as u32, 0.0);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    gpu.read_target(&renderer)
}

/// The pixel of column `x`, row `y` (rows counted from the top).
fn px(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
    let at = 4 * (y * SIZE + x);
    <[u8; 4]>::try_from(&frame[at..at + 4]).unwrap()
}

const PARALLAX: &str = r#""cameraparallax":true,"cameraparallaxamount":1.0,"cameraparallaxdelay":0.0,"cameraparallaxmouseinfluence":1.0"#;
const TEXTURED: &str = "
varying vec2 uv;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv); }
";

#[test]
fn the_camera_parallax_follows_the_injected_pointer() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-pointer-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _keep = Scratch(root.clone());
    // The camera sits on the pointer (influence 1, no easing), and the layer — depth 1 — moves
    // the whole way with it: by (its origin − the camera) × the amount.
    let scene = wallpaper(&root, PARALLAX, r#""parallaxDepth":"1 1 0""#, TEXTURED);
    let assets = Assets::open(&root, None).unwrap();
    let shot = |p: Option<[f32; 2]>| frame(&gpu, &assets, &scene, p);

    let centre = shot(None);
    assert_eq!(centre.len(), SIZE * SIZE * 4);
    // No cursor (and the cursor in the middle): the layer where it was placed, 6..9 × 6..9.
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if (6..10).contains(&x) && (6..10).contains(&y) { RED } else { BLACK };
            assert_eq!(px(&centre, x, y), expected, "no cursor, pixel ({x},{y})");
        }
    }
    assert_eq!(shot(Some([0.5, 0.5])), centre, "the cursor in the middle is no cursor");

    // Cursor at the right edge: the camera goes 8 pixels right, the layer 8 pixels left — its
    // centre on the canvas's left edge, half of it outside.
    let right = shot(Some([1.0, 0.5]));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if x < 2 && (6..10).contains(&y) { RED } else { BLACK };
            assert_eq!(px(&right, x, y), expected, "cursor right, pixel ({x},{y})");
        }
    }
    // Cursor at the left edge: the layer sits against the right edge.
    let left = shot(Some([0.0, 0.5]));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if x >= 14 && (6..10).contains(&y) { RED } else { BLACK };
            assert_eq!(px(&left, x, y), expected, "cursor left, pixel ({x},{y})");
        }
    }
    // Cursor at the top edge (0..1 from the top): the layer sits against the top of the frame.
    let top = shot(Some([0.5, 1.0]));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if y < 2 && (6..10).contains(&x) { RED } else { BLACK };
            assert_eq!(px(&top, x, y), expected, "cursor top, pixel ({x},{y})");
        }
    }
    // Cursor at the bottom edge: against the bottom.
    let bottom = shot(Some([0.5, 0.0]));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if y >= 14 && (6..10).contains(&x) { RED } else { BLACK };
            assert_eq!(px(&bottom, x, y), expected, "cursor bottom, pixel ({x},{y})");
        }
    }
    // The same cursor twice draws the same frame.
    assert_eq!(shot(Some([1.0, 0.5])), right, "the same cursor must draw the same frame");
}

#[test]
fn without_camera_parallax_the_pointer_moves_nothing() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-pointer-noparallax-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _keep = Scratch(root.clone());
    // Same layer, the scene's camera parallax off: the cursor changes nothing (what moved the
    // layer above is the parallax, nothing else).
    let scene = wallpaper(&root, "", r#""parallaxDepth":"1 1 0""#, TEXTURED);
    let assets = Assets::open(&root, None).unwrap();
    let centre = frame(&gpu, &assets, &scene, None);
    assert_eq!(px(&centre, 7, 7), RED, "the layer sits in the middle");
    assert_eq!(frame(&gpu, &assets, &scene, Some([0.0, 0.0])), centre);
    assert_eq!(frame(&gpu, &assets, &scene, Some([1.0, 1.0])), centre);
}

#[test]
fn the_shaders_see_the_injected_pointer() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-pointer-uniform-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _keep = Scratch(root.clone());
    // A layer that paints the pointer instead of its texture: red where the cursor is right of
    // the middle, green where it is below it (`g_PointerPosition` is 0..1 from the top left, as
    // the engine's own pointertrack shader reads it).
    let scene = wallpaper(
        &root,
        "",
        "",
        "
uniform vec2 g_PointerPosition;
void main() {
    gl_FragColor = vec4(g_PointerPosition.x > 0.5 ? 1.0 : 0.0,
                        g_PointerPosition.y > 0.5 ? 1.0 : 0.0, 0.0, 1.0);
}
",
    );
    let assets = Assets::open(&root, None).unwrap();
    let yellow = [255, 255, 0, 255];
    // No cursor: the middle, neither right nor above.
    assert_eq!(px(&frame(&gpu, &assets, &scene, None), 8, 8), BLACK, "no cursor is the middle");
    assert_eq!(px(&frame(&gpu, &assets, &scene, Some([0.5, 0.5])), 8, 8), BLACK);
    // Bottom right quarter of the window: right of and below the middle.
    assert_eq!(px(&frame(&gpu, &assets, &scene, Some([0.75, 0.75])), 8, 8), yellow, "cursor bottom right");
    // Top left quarter.
    assert_eq!(px(&frame(&gpu, &assets, &scene, Some([0.25, 0.25])), 8, 8), BLACK, "cursor top left");
    // Bottom left: below the middle only.
    assert_eq!(px(&frame(&gpu, &assets, &scene, Some([0.25, 0.75])), 8, 8), [0, 255, 0, 255], "cursor bottom left");
    // Top right: right of the middle only.
    assert_eq!(px(&frame(&gpu, &assets, &scene, Some([0.75, 0.25])), 8, 8), RED, "cursor top right");
}
