//! The X-ray effect (Wallpaper Engine's `effects/xray`): around the pointer, a second picture
//! shows through the layer. A blue layer with the effect revealing red: the red must sit where
//! the pointer is, round, and nowhere else.
//!
//! The effect's shaders are the engine's own (copied into the wallpaper, as wallpapers ship
//! them); `common_blending.h` and the `particle/halo_6` sprite come from the shared assets.

use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{gpu_or_skip, Assets, Cache, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("wallora-xray-{name}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// A raw 1×1 RGBA8 texture (`TEXV0005` + `TEXB0001`).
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

fn shared() -> Option<PathBuf> {
    wallora_render::we_assets_or_skip("effects/xray/shaders/effects/xray.frag")
}

/// A `w`×`h` canvas filled by one blue layer whose X-ray effect (sprite scaled by `size`)
/// reveals red.
fn wallpaper(dir: &Path, shared: &Path, w: u32, h: u32, size: f32) -> Scene {
    let xray = shared.join("effects/xray");
    for name in ["materials/effects/xray.json", "shaders/effects/xray.frag", "shaders/effects/xray.vert"] {
        let to = dir.join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(xray.join(name), to).unwrap();
    }
    let to = dir.join("effects/xray/effect.json");
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::copy(xray.join("effect.json"), to).unwrap();
    for (name, data) in [
        ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
        ("materials/layer.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["blue"]}]}"#),
        ("shaders/img.vert", "
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
uniform mat4 g_ModelViewProjectionMatrix;
void main() { uv = a_TexCoord; gl_Position = mul(vec4(a_Position, 1.0), g_ModelViewProjectionMatrix); }
"),
        ("shaders/img.frag", "
varying vec2 uv;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv); }
"),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fs::write(dir.join("materials/blue.tex"), tex([0, 0, 255, 255])).unwrap();
    fs::write(dir.join("materials/red.tex"), tex([255, 0, 0, 255])).unwrap();
    serde_json::from_str(&format!(
        r#"{{"general":{{"orthogonalprojection":{{"width":{w},"height":{h}}},"clearcolor":"0 0 0"}},
            "objects":[{{"id":1,"image":"models/layer.json","origin":"{} {} 0","size":"{w} {h}",
              "effects":[{{"file":"effects/xray/effect.json","id":2,"passes":[{{"id":3,
                "constantshadervalues":{{"multiply":1.0,"size":{size}}},"textures":[null,"red",null]}}]}}]}}]}}"#,
        w / 2,
        h / 2
    ))
    .unwrap()
}

/// The frame drawn with the pointer at `pointer` (0..1 from the top left).
fn frame(gpu: &wallora_render::Gpu, assets: &Assets, scene: &Scene, w: u32, h: u32, pointer: [f32; 2]) -> Vec<u8> {
    frame_with(gpu, assets, scene, w, h, pointer, &UserValues::new())
}

fn frame_with(gpu: &wallora_render::Gpu, assets: &Assets, scene: &Scene, w: u32, h: u32, pointer: [f32; 2], user: &UserValues) -> Vec<u8> {
    let mut cache = Cache::default();
    cache.pointer = Some(pointer);
    let layers = Layers::build_with(scene, assets, user, 0.0, &mut cache);
    assert_eq!(layers.ignored, Vec::<(usize, &'static str)>::new(), "the layer must be drawn");
    let mut renderer = Renderer::new(gpu, Some(assets));
    renderer.set_pointer(Some(pointer));
    let (_, report) = renderer.render(&layers, w, h, 0.0);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.shader_refusals.is_empty(), "{:?}", report.shader_refusals);
    gpu.read_target(&renderer)
}

/// Where the red is: its centre (x, y from the top left, in pixels), its width and height, and
/// how many pixels.
fn red_spot(f: &[u8], w: u32, h: u32) -> Option<(f32, f32, u32, u32, usize)> {
    let (mut n, mut sx, mut sy) = (0usize, 0f32, 0f32);
    let (mut x0, mut x1, mut y0, mut y1) = (u32::MAX, 0, u32::MAX, 0);
    for y in 0..h {
        for x in 0..w {
            let p = &f[((y * w + x) * 4) as usize..][..4];
            // More red than blue: the X-ray shows there.
            if p[0] > p[2] {
                n += 1;
                sx += x as f32;
                sy += y as f32;
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            }
        }
    }
    (n > 0).then(|| (sx / n as f32, sy / n as f32, x1 - x0 + 1, y1 - y0 + 1, n))
}

#[test]
fn the_xray_shows_under_the_pointer() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = shared() else { return };
    let root = scratch("square");
    let (w, h) = (64, 64);
    let scene = wallpaper(&root.0, &shared, w, h, 0.25);
    let assets = Assets::open(root.0.clone(), Some(shared)).unwrap();
    for pointer in [[0.25f32, 0.25], [0.75, 0.25], [0.25, 0.75], [0.5, 0.5]] {
        let f = frame(&gpu, &assets, &scene, w, h, pointer);
        let spot = red_spot(&f, w, h);
        println!("pointer {pointer:?} -> red {spot:?}");
        let (cx, cy, sw, sh, n) = spot.unwrap_or_else(|| panic!("no X-ray at all for the pointer {pointer:?}"));
        assert!((cx - pointer[0] * w as f32).abs() < 3.0 && (cy - pointer[1] * h as f32).abs() < 3.0, "pointer {pointer:?}: red centred at ({cx}, {cy})");
        assert!(n < (w * h / 2) as usize, "pointer {pointer:?}: red over {n} pixels, not a spot");
        assert!(sw.abs_diff(sh) <= 2, "pointer {pointer:?}: a {sw}×{sh} spot is not round");
    }
}

#[test]
fn the_xray_follows_the_pointer_on_a_wide_layer() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = shared() else { return };
    let root = scratch("wide");
    // The wallpaper of the report is 8002×5658, shown on a 16:9 screen.
    let (w, h) = (96, 54);
    let scene = wallpaper(&root.0, &shared, w, h, 0.25);
    let assets = Assets::open(root.0.clone(), Some(shared)).unwrap();
    for pointer in [[0.25f32, 0.25], [0.75, 0.7]] {
        let f = frame(&gpu, &assets, &scene, w, h, pointer);
        let spot = red_spot(&f, w, h);
        println!("pointer {pointer:?} -> red {spot:?}");
        let (cx, cy, sw, sh, _) = spot.unwrap_or_else(|| panic!("no X-ray at all for the pointer {pointer:?}"));
        assert!((cx - pointer[0] * w as f32).abs() < 3.0 && (cy - pointer[1] * h as f32).abs() < 3.0, "pointer {pointer:?}: red centred at ({cx}, {cy})");
        assert!(sw.abs_diff(sh) <= 2, "pointer {pointer:?}: a {sw}×{sh} spot is not round");
    }
}

#[test]
fn a_pointer_over_another_screen_shows_no_xray() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = shared() else { return };
    let root = scratch("outside");
    let (w, h) = (64, 64);
    let scene = wallpaper(&root.0, &shared, w, h, 0.25);
    let assets = Assets::open(root.0.clone(), Some(shared)).unwrap();
    // A screen showing the same wallpaper, the pointer on the screen to its left or right: it
    // sees the pointer outside its picture, and its X-ray must not show anywhere.
    for pointer in [[-0.6f32, 0.5], [1.6, 0.3], [0.5, -0.7]] {
        let f = frame(&gpu, &assets, &scene, w, h, pointer);
        assert_eq!(red_spot(&f, w, h), None, "pointer {pointer:?} is off this screen");
    }
}

#[test]
fn the_users_xray_radius_scales_the_circle() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = shared() else { return };
    let root = scratch("radius");
    let (w, h) = (64, 64);
    let scene = wallpaper(&root.0, &shared, w, h, 0.25);
    let assets = Assets::open(root.0.clone(), Some(shared)).unwrap();
    let width = |factor: Option<f64>| {
        let mut user = UserValues::new();
        if let Some(f) = factor {
            user.insert(wallora_scene::xray::XRAY_SIZE_KEY.into(), serde_json::json!(f));
        }
        let f = frame_with(&gpu, &assets, &scene, w, h, [0.5, 0.5], &user);
        let (cx, cy, sw, _, _) = red_spot(&f, w, h).expect("a circle");
        assert!((cx - 32.0).abs() < 3.0 && (cy - 32.0).abs() < 3.0, "still under the cursor: ({cx}, {cy})");
        sw
    };
    let (own, double, half) = (width(None), width(Some(2.0)), width(Some(0.5)));
    println!("author {own}, x2 {double}, x0.5 {half}");
    assert!(double.abs_diff(own * 2) <= 3, "twice the radius: {own} -> {double}");
    assert!(half.abs_diff(own / 2) <= 2, "half the radius: {own} -> {half}");
}
