//! Image layers and particle systems standing in a 3D scene's space (perspective pass).
//!
//! Proven by a synthetic wallpaper, no corpus fund needed: a far red plane, a near blue plane in
//! front of it, white particle dots placed at known world positions. The scene is perspective
//! (`fov` 50, camera 500 units in front of the planes), so:
//! - the far plane covers the centre but not the left/right strips (an ortho quad would cover all),
//! - the near plane covers the centre strip (in front of the red one — depth),
//! - a dot between camera and near plane shows at its projected position and moves with time,
//! - a dot behind the near plane stays hidden (billboards are depth-tested, drawn after the meshes).

use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{gpu_or_skip, Assets, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::env::var_os("WALLORA_3D_TEST_KEEP").is_none() {
            let _ = fs::remove_dir_all(&self.0);
        }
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

/// Two planes and one instantaneous particle dot per entry of `dots` (zero emitter radius, so the
/// world position is exact and nothing else moves); `drift` adds a -30 u/s velocity to every dot.
fn wallpaper(dir: &Path, dots: &[(&str, bool)]) {
    let mut objects = String::new();
    objects.push_str(r#"{"id":1,"image":"models/far.json","origin":"480 270 0","size":"400 300"},"#);
    objects.push_str(r#"{"id":2,"image":"models/near.json","origin":"480 270 250","size":"150 150"}"#);
    for (i, (origin, drift)) in dots.iter().enumerate() {
        let file = if *drift { "particles/dotdrift.json" } else { "particles/dot.json" };
        objects.push_str(&format!(r#",{{"id":{},"particle":"{file}","origin":"{origin}"}}"#, 10 + i as i64));
    }
    for (name, data) in [
        ("scene.json", format!(r#"{{
            "camera": {{"eye":"480 270 500","center":"480 270 0","up":"0 1 0"}},
            "general": {{"fov":50.0,"clearenabled":true,"clearcolor":"0.1 0.1 0.1","nearz":1.0,"farz":2000.0}},
            "objects": [{objects}]
        }}"#)),
        ("models/far.json", r#"{"material":"materials/far.json"}"#.into()),
        ("materials/far.json", r#"{"passes":[{"shader":"img","blending":"normal","textures":["red"]}]}"#.into()),
        ("models/near.json", r#"{"material":"materials/near.json"}"#.into()),
        ("materials/near.json", r#"{"passes":[{"shader":"img","blending":"normal","textures":["blue"]}]}"#.into()),
        ("particles/dot.json", r#"{"maxcount":4,"starttime":0,"material":"materials/dotmat.json",
            "emitter":[{"name":"sphererandom","rate":0,"instantaneous":1,"origin":"0 0 0","distancemin":0,"distancemax":0,"directions":"1 1 1"}],
            "initializer":[{"name":"lifetimerandom","min":3600,"max":3600},{"name":"sizerandom","min":20,"max":20}],
            "operator":[]}"#.into()),
        ("particles/dotdrift.json", r#"{"maxcount":4,"starttime":0,"material":"materials/dotmat.json",
            "emitter":[{"name":"sphererandom","rate":0,"instantaneous":1,"origin":"0 0 0","distancemin":0,"distancemax":0,"directions":"1 1 1"}],
            "initializer":[{"name":"lifetimerandom","min":3600,"max":3600},{"name":"sizerandom","min":20,"max":20},{"name":"velocityrandom","min":"-30 0 0","max":"-30 0 0"}],
            "operator":[]}"#.into()),
        ("materials/dotmat.json", r#"{"passes":[{"shader":"img","blending":"normal","textures":["white"]}]}"#.into()),
        ("shaders/img.vert", r#"
uniform mat4 g_ModelViewProjectionMatrix;
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
attribute vec4 a_Color;
varying vec2 uv;
varying vec4 col;
void main() {
    uv = a_TexCoord;
    col = a_Color;
    gl_Position = mul(vec4(a_Position, 1.0), g_ModelViewProjectionMatrix);
}
"#.into()),
        ("shaders/img.frag", r#"
varying vec2 uv;
varying vec4 col;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv) * col; }
"#.into()),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    // Textures are binary: written as bytes, not strings.
    for (name, pixel) in [("materials/red.tex", [255u8, 0, 0, 255]), ("materials/blue.tex", [0, 0, 255, 255]), ("materials/white.tex", [255, 255, 255, 255])] {
        fs::write(dir.join(name), tex(pixel)).unwrap();
    }
}

fn pixel(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
    let at = (y * 960 + x) * 4;
    <[u8; 4]>::try_from(&frame[at..at + 4]).unwrap()
}

fn render(dir: &Path, gpu: &wallora_render::Gpu, time: f32) -> (Vec<u8>, usize) {
    let assets = Assets::open(dir, None).unwrap();
    let scene: Scene = serde_json::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let layers = Layers::build(&scene, &assets, &UserValues::new(), time);
    let mut renderer = Renderer::new(gpu, Some(&assets));
    let (_, report) = renderer.render(&layers, 960, 540, time);
    let draws = (report.material_draws, report.particle_sprites, report.errors.clone(), report.shader_refusals.clone());
    let frame = gpu.read_target(&renderer);
    if let Ok(dump) = std::env::var("WALLORA_3D_TEST_DUMP") {
        let _ = fs::write(&dump, &frame);
        eprintln!("dump {dump}: draws={:?} sprites={} errors={:?} refusals={:?}", draws.0, draws.1, draws.2, draws.3);
    }
    (frame, draws.1)
}

#[test]
fn images_and_particles_stand_in_perspective_space() {
    let Some(gpu) = gpu_or_skip() else { return };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-3d-space-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // A static dot between camera and near plane, and one drifting left at 30 u/s from x=530.
    let a = Scratch(root.join("a"));
    wallpaper(&a.0, &[("480 270 350", false), ("530 270 350", true)]);
    // A dot behind the near plane only: the centre must stay blue.
    let b = Scratch(root.join("b"));
    wallpaper(&b.0, &[("480 270 100", false)]);

    let (frame, sprites) = render(&a.0, &gpu, 1.0);
    assert!(sprites >= 2, "particle sprites drawn: {sprites}");
    // Perspective projection: the far red plane (400×300 at z=0) covers px 248..712, the near
    // blue plane (150×150 at z=250) covers px 306..654 in front of it, the clear colour shows
    // outside both. An ortho quad would have covered the whole canvas instead.
    let blue = pixel(&frame, 400, 270);
    assert!(blue[2] > 200 && blue[0] < 60, "near plane at x=400: {blue:?}");
    let red = pixel(&frame, 270, 270);
    assert!(red[0] > 200 && red[2] < 60, "far plane at x=270: {red:?}");
    let red2 = pixel(&frame, 700, 270);
    assert!(red2[0] > 200 && red2[2] < 60, "far plane at x=700: {red2:?}");
    let clear = pixel(&frame, 900, 270);
    assert!(clear[0] < 60 && clear[2] < 60, "clear strip at x=900: {clear:?}");
    let centre = pixel(&frame, 480, 270);
    assert!(centre[0] > 200 && centre[1] > 200 && centre[2] > 200, "white dot at centre: {centre:?}");

    // The drifter starts at x=530 (screen 673), moves -30 u/s: after 1 s it covers px 557, and by
    // t=1.5 it covers px 499 instead (all inside the near plane's blue strip).
    let (frame15, _) = render(&a.0, &gpu, 1.5);
    let at_one = pixel(&frame, 557, 270);
    assert!(at_one[0] > 200 && at_one[1] > 200, "drifter at px 557 after 1 s: {at_one:?}");
    let left = pixel(&frame15, 557, 270);
    assert!(left[0] < 100, "drifter left px 557 by t=1.5: {left:?}");
    let moved = pixel(&frame15, 499, 270);
    assert!(moved[0] > 200 && moved[1] > 200, "drifter covers px 499 at t=1.5: {moved:?}");

    // A dot behind the near plane never shows: that pixel stays blue (depth-tested billboards).
    let (frame_b, sprites_b) = render(&b.0, &gpu, 1.0);
    assert_eq!(sprites_b, 1, "one sprite in scene b");
    let hidden = pixel(&frame_b, 480, 270);
    assert!(hidden[2] > 200 && hidden[0] < 60, "dot behind the near plane stays hidden: {hidden:?}");
}

/// A dot behind the near plane, projected inside the canvas near its bottom edge: the plane keeps
/// its colour at that pixel (billboards after meshes, depth-tested).
#[test]
fn particles_draw_after_the_meshes_and_behind_them() {
    let Some(gpu) = gpu_or_skip() else { return };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-3d-order-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let a = Scratch(root.join("a"));
    wallpaper(&a.0, &[("480 220 100", false)]);
    let (frame, sprites) = render(&a.0, &gpu, 0.0);
    assert_eq!(sprites, 1, "one sprite drawn");
    // (480,220,100) projects to px 480, row 342 — inside the canvas, on the near plane (which
    // stands 150 units closer to the camera there).
    let under = pixel(&frame, 480, 342);
    assert!(under[2] > 200 && under[0] < 60, "plane in front of the dot keeps its colour: {under:?}");
}
