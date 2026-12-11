//! Point and spot lights of a 3D scene (directional lights were already drawn).
//!
//! A synthetic static model (`MDLV0017` floor, normals up) lit by the engine's own `generic4`
//! shader (`LIGHTING` on) proves, without any corpus fund (none of the 93 has a point/spot light):
//! - a directional light alone tints the floor uniformly (the near and far samples match),
//! - adding a point light above the floor brings a falloff: the sample under the light is clearly
//!   brighter than the one 400 units away (the engine's `ComputePBRLightShadow` radius falloff and
//!   the cosine term both shrink with distance),
//! - a spot light aimed down lights the cone's centre and leaves the far sample (69° off axis,
//!   beyond the 60° outer cone) at the unlit level — direction and cone angles both matter.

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

/// A static `MDLV0017` model: one horizontal quad at y=0, 1000×600 units, normals up.
fn floor_mdl() -> Vec<u8> {
    let mut m = b"MDLV0017\0".to_vec();
    m.extend(0x0000_000Fu32.to_le_bytes()); // flags: static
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
    let corners = [[-500.0f32, 0.0, -300.0], [-500.0, 0.0, 300.0], [500.0, 0.0, 300.0], [500.0, 0.0, -300.0]];
    let uvs = [[0.0f32, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    m.extend((corners.len() as u32 * 48).to_le_bytes()); // vertex block size
    for (p, uv) in corners.iter().zip(uvs.iter()) {
        m.extend(p.map(|v| v.to_le_bytes()).iter().flatten()); // position
        for v in [0.0f32, 1.0, 0.0] {
            m.extend(v.to_le_bytes()); // normal up
        }
        for v in [1.0f32, 0.0, 0.0, 1.0] {
            m.extend(v.to_le_bytes()); // tangent
        }
        m.extend(uv.map(|v| v.to_le_bytes()).iter().flatten());
    }
    m.extend(12u32.to_le_bytes()); // index block: 6 u16
    for i in [0u16, 1, 2, 0, 2, 3] {
        m.extend(i.to_le_bytes());
    }
    m.push(0); // trailing zero byte
    m
}

/// The floor, lit by the scene's lights. `extra`: the light objects added to the directional one.
fn wallpaper(dir: &Path, extra: &[&str]) {
    let mut objects = r#"{"id":1,"model":"models/floor.mdl","origin":"0 0 0"},
        {"id":2,"light":"directionallight","angles":"-1.5708 0 0","color":"0.4 0.4 0.4"}"#.to_string();
    for (i, light) in extra.iter().enumerate() {
        objects.push_str(&format!(r#",{light}"#).replace("ID", &format!("{}", 10 + i)));
    }
    for (name, data) in [
        ("scene.json", format!(r#"{{
            "camera": {{"eye":"0 600 700","center":"0 0 0","up":"0 1 0"}},
            "general": {{"fov":50.0,"clearenabled":true,"clearcolor":"0 0 0","nearz":1.0,"farz":5000.0,"ambientcolor":"0.05 0.05 0.05","skylightcolor":"0.05 0.05 0.05"}},
            "objects": [{objects}]
        }}"#)),
        ("materials/lit.json", r#"{"passes":[{"shader":"generic4","blending":"normal","combos":{"LIGHTING":1},"textures":["grid"]}]}"#.into()),
        ("models/.keep", String::new()),
        ("materials/.keep", String::new()),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fs::write(dir.join("models/floor.mdl"), floor_mdl()).unwrap();
    fs::write(dir.join("materials/grid.tex"), tex([255, 255, 255, 255])).unwrap();
}

/// The engine shaders (`shaders/generic4.*`) come from the Wallpaper Engine assets; without them
/// the whole engine-material path is unavailable and this test proves nothing.
fn we_assets() -> Option<std::path::PathBuf> {
    wallora_render::we_assets_or_skip("shaders/generic4.vert")
}

fn render(dir: &Path, gpu: &wallora_render::Gpu, shared: &Path) -> Vec<u8> {
    let assets = Assets::open(dir, Some(shared.to_path_buf())).unwrap();
    let scene: Scene = serde_json::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(gpu, Some(&assets));
    renderer.render(&layers, 960, 540, 0.0);
    gpu.read_target(&renderer)
}

fn pixel(frame: &[u8], x: usize, y: usize) -> u8 {
    frame[(y * 960 + x) * 4]
}

const POINT: &str = r#"{"id":ID,"light":"pointlight","origin":"0 150 0","color":"1 1 1","intensity":2,"radius":800,"exponent":1}"#;
const SPOT: &str = r#"{"id":ID,"light":"spotlight","origin":"0 300 0","angles":"-1.5708 0 0","color":"1 1 1","intensity":2,"radius":2000,"exponent":1,"innerangle":40,"outerangle":60}"#;

#[test]
fn point_and_spot_light_falloff_and_cones() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = we_assets() else { return };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-3d-lights-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();

    // Directional only: the two floor samples get the same light (no distance falloff).
    let a = Scratch(root.join("a"));
    wallpaper(&a.0, &[]);
    let directional = render(&a.0, &gpu, &shared);
    let (near_dir, far_dir) = (pixel(&directional, 480, 270), pixel(&directional, 731, 270));
    assert!(near_dir.abs_diff(far_dir) <= 6, "directional light is uniform: near {near_dir} far {far_dir}");

    // Point light 150 units above the centre: the centre is clearly brighter than 400 units away.
    let b = Scratch(root.join("b"));
    wallpaper(&b.0, &[POINT]);
    let point = render(&b.0, &gpu, &shared);
    let (near_pt, far_pt) = (pixel(&point, 480, 270), pixel(&point, 731, 270));
    eprintln!("POINT LIGHT: near {near_pt} far {far_pt} (directional-only {near_dir})");
    assert!(near_pt > far_pt + 20, "point light attenuates: near {near_pt} far {far_pt}");
    assert!(near_pt > near_dir, "the point light adds light over the directional-only floor: {near_pt} vs {near_dir}");

    // Spot aimed down: the centre (on axis) is lit, the 69°-off-axis sample is not.
    let c = Scratch(root.join("c"));
    wallpaper(&c.0, &[SPOT]);
    let spot = render(&c.0, &gpu, &shared);
    let (near_sp, far_sp) = (pixel(&spot, 480, 270), pixel(&spot, 731, 270));
    eprintln!("SPOT LIGHT: near {near_sp} far {far_sp}");
    assert!(near_sp > far_sp + 20, "spot cone lights the centre only: near {near_sp} far {far_sp}");

}

#[test]
fn tangent_space_normals_follow_the_floor_in_both_texture_encodings() {
    let Some(gpu) = gpu_or_skip() else { return };
    let Some(shared) = we_assets() else { return };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!("wallora-normals-{}-{nonce}", std::process::id())));
    wallpaper(&dir.0, &[POINT]);
    let center = || pixel(&render(&dir.0, &gpu, &shared), 480, 270);
    let bare = center();
    assert!(bare > 100, "the floor must be lit: {bare}");
    fs::write(dir.0.join("materials/lit.json"),
        r#"{"passes":[{"shader":"generic4","blending":"normal","combos":{"LIGHTING":1,"NORMALMAP":1},"textures":["grid","normal"]}]}"#).unwrap();
    let sample = |x, y, rg| {
        // RG88 stores XY in red/green. Uncompressed RGBA uses alpha/green.
        let mut bytes = tex([0, y, 0, x]);
        if rg {
            bytes[18..22].copy_from_slice(&8u32.to_le_bytes());
            let n = bytes.len();
            bytes.truncate(n - 8);
            bytes.extend(2u32.to_le_bytes());
            bytes.extend([x, y]);
        }
        fs::write(dir.0.join("materials/normal.tex"), bytes).unwrap();
        center()
    };
    for rg in [true, false] {
        let neutral = sample(128, 128, rg);
        let side = sample(255, 128, rg);
        eprintln!("RG={rg}, bare={bare}, neutral={neutral}, side={side}");
        assert!(neutral.abs_diff(bare) <= 4, "flat normal must preserve lighting: {neutral} vs {bare}");
        assert!(side < bare / 2, "a sideways normal must lose direct light: {side}");
    }
}
