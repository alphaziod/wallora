//! Shadow mapping: a `directionallightshadow` casts, a plain `directionallight` never does.
//!
//! A synthetic floor (`MDLV0017`) with a vertical wall on it at x=-200, lit from the -x side by
//! the engine's `generic4` (LIGHTING on) with shine (0.29, -0.91, 0.29): the floor strip between
//! the wall and 137 units to its +x side sits in the wall's shadow; beyond is lit. The scene
//! renders twice, with the shadow-casting kind and with the plain kind at the same angles — the
//! difference is the map.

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

/// A static `MDLV0017` model of one quad, from explicit corners, normals up.
fn quad_mdl(corners: [[f32; 3]; 4]) -> Vec<u8> {
    let mut m = b"MDLV0017\0".to_vec();
    m.extend(0x0000_000Fu32.to_le_bytes());
    m.extend(1u32.to_le_bytes()); // groups
    m.extend(1u32.to_le_bytes()); // meshes
    for b in b"materials/lit.json\0" {
        m.push(*b);
    }
    m.extend(0u32.to_le_bytes()); // mesh flags
    for _ in 0..6 {
        m.extend(0f32.to_le_bytes()); // bounds
    }
    m.extend(0x0000_000Fu32.to_le_bytes()); // vertex flags: Static
    let uvs = [[0.0f32, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    m.extend((corners.len() as u32 * 48).to_le_bytes());
    for (p, uv) in corners.iter().zip(uvs.iter()) {
        m.extend(p.map(|v| v.to_le_bytes()).iter().flatten());
        for v in [0.0f32, 1.0, 0.0] {
            m.extend(v.to_le_bytes());
        }
        for v in [1.0f32, 0.0, 0.0, 1.0] {
            m.extend(v.to_le_bytes());
        }
        m.extend(uv.map(|v| v.to_le_bytes()).iter().flatten());
    }
    m.extend(12u32.to_le_bytes()); // index block: 6 u16
    for i in [0u16, 1, 2, 0, 2, 3] {
        m.extend(i.to_le_bytes());
    }
    m.push(0);
    m
}

/// The engine shaders come from the Wallpaper Engine assets; without them nothing to prove.
fn we_assets() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("WALLORA_ASSETS").map(std::path::PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".local/share/wallora/assets")));
    path.filter(|p| p.join("shaders/generic4.vert").is_file())
}

fn wallpaper(dir: &Path, light: &str) {
    for (name, data) in [
        ("scene.json", format!(r#"{{
            "camera": {{"eye":"700 420 520","center":"-200 0 0","up":"0 1 0"}},
            "general": {{"fov":50.0,"clearenabled":true,"clearcolor":"0 0 0","nearz":1.0,"farz":5000.0,"ambientcolor":"0.05 0.05 0.05","skylightcolor":"0.05 0.05 0.05"}},
            "objects": [
                {{"id":1,"model":"models/floor.mdl","origin":"0 0 0"}},
                {{"id":2,"model":"models/wall.mdl","origin":"-200 0 0"}},
                {light}
            ]
        }}"#)),
        ("materials/lit.json", r#"{"passes":[{"shader":"generic4","blending":"normal","combos":{"LIGHTING":1},"textures":["grid"]}]}"#.into()),
        ("models/.keep", String::new()),
        ("materials/.keep", String::new()),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    // Floor 1000×600 at y=0, wall 600 wide × 200 high standing on it at x=0.
    fs::write(dir.join("models/floor.mdl"), quad_mdl([[-500.0, 0.0, -300.0], [-500.0, 0.0, 300.0], [500.0, 0.0, 300.0], [500.0, 0.0, -300.0]])).unwrap();
    fs::write(dir.join("models/wall.mdl"), quad_mdl([[0.0, 0.0, -300.0], [0.0, 0.0, 300.0], [0.0, 200.0, 300.0], [0.0, 200.0, -300.0]])).unwrap();
    fs::write(dir.join("materials/grid.tex"), tex([255, 255, 255, 255])).unwrap();
}

fn render(dir: &Path, gpu: &wallora_render::Gpu) -> Vec<u8> {
    let assets = Assets::open(dir, we_assets()).unwrap();
    let scene: Scene = serde_json::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(gpu, Some(&assets));
    renderer.render(&layers, 960, 540, 0.0);
    gpu.read_target(&renderer)
}

fn pixel(frame: &[u8], x: usize, y: usize) -> u8 {
    frame[(y * 960 + x) * 4]
}

const ANGLES: &str = r#""angles":"-1.1519 -2.3562 0","color":"1 1 1","intensity":1"#;

#[test]
fn a_shadow_light_casts_and_a_plain_light_does_not() {
    let Some(gpu) = gpu_or_skip() else { return };
    if we_assets().is_none() {
        eprintln!("skipping: Wallpaper Engine assets are unavailable (need shaders/generic4.*)");
        return;
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-3d-shadow-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();

    // The shadow-casting kind: the floor behind the wall is darker than in front of it.
    let a = Scratch(root.join("a"));
    wallpaper(&a.0, &format!(r#"{{"id":3,"light":"directionallightshadow",{ANGLES}}}"#));
    let shadowed = render(&a.0, &gpu);
    let (lit, dark) = (pixel(&shadowed, 579, 334), pixel(&shadowed, 488, 275));
    eprintln!("SHADOW LIGHT: lit {lit} dark {dark}");
    assert!(lit > dark + 15, "the wall casts a shadow: lit {lit} dark {dark}");

    // The plain kind at the same angles lights both sides evenly (no map, no shadow).
    let b = Scratch(root.join("b"));
    wallpaper(&b.0, &format!(r#"{{"id":3,"light":"directionallight",{ANGLES}}}"#));
    let plain = render(&b.0, &gpu);
    let (lit_p, dark_p) = (pixel(&plain, 579, 334), pixel(&plain, 488, 275));
    eprintln!("PLAIN LIGHT: lit {lit_p} dark {dark_p} (shadowed was {lit}/{dark})");
    assert!(lit_p.abs_diff(dark_p) <= 6, "a plain directional casts no shadow: {lit_p} vs {dark_p}");
    assert!(dark_p > dark + 15, "the dark side is dark only under the shadow kind: {dark} vs plain {dark_p}");
}
