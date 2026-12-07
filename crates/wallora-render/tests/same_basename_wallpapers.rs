use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{gpu_or_skip, Assets, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

/// The chantier 4 discriminant: two wallpapers that use the SAME texture
/// basename (`materials/same.tex`) with DIFFERENT content must each render
/// their own picture. Reported as a suspected basename mapping bug ("wrong
/// wallpaper image shown"); the resolution chain is by full path at every
/// stage — the package/directory lookup (`Assets::get`, `assets.rs`), the
/// per-wallpaper texture cache (`Cache::names`, keyed inside one wallpaper's
/// playback only), and `load`'s `materials/{name}.tex` reconstruction — so
/// this must stay green. A red run means a cross-wallpaper collision was
/// introduced.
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

fn wallpaper(dir: &Path, pixel: [u8; 4]) {
    for (name, data) in [
        ("scene.json", r#"{
            "general":{"orthogonalprojection":{"width":16,"height":16},"clearcolor":"0 0 0"},
            "objects":[{"id":1,"image":"models/layer.json","origin":"8 8 0","size":"16 16"}]
        }"#),
        ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
        ("materials/layer.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["same"]}]}"#),
        ("shaders/img.vert", "
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
void main() { uv = a_TexCoord; gl_Position = vec4(a_Position, 1.0); }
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
    fs::write(dir.join("materials/same.tex"), tex(pixel)).unwrap();
}

fn centre(assets: &Assets, gpu: &wallora_render::Gpu) -> [u8; 4] {
    let scene: Scene = serde_json::from_str(&String::from_utf8_lossy(&assets.get("scene.json").unwrap())).unwrap();
    let layers = Layers::build(&scene, assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(gpu, Some(assets));
    renderer.render(&layers, 16, 16, 0.0);
    let frame = gpu.read_target(&renderer);
    let at = 4 * (8 * 16 + 8);
    <[u8; 4]>::try_from(&frame[at..at + 4]).unwrap()
}

#[test]
fn two_wallpapers_sharing_a_texture_basename_each_render_their_own() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-basename-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _keep = Scratch(root.clone());
    let (red, blue) = (root.join("red"), root.join("blue"));
    fs::create_dir(&red).unwrap();
    fs::create_dir(&blue).unwrap();
    wallpaper(&red, [255, 0, 0, 255]);
    wallpaper(&blue, [0, 64, 255, 255]);
    // Fresh `Assets` and a fresh `Cache` per wallpaper, the way every player
    // does (one process per wallpaper): the second render must not inherit
    // the first one's picture.
    let red_assets = Assets::open(&red, None).unwrap();
    let blue_assets = Assets::open(&blue, None).unwrap();
    assert_eq!(centre(&red_assets, &gpu), [255, 0, 0, 255], "the red wallpaper must show its own texture");
    assert_eq!(centre(&blue_assets, &gpu), [0, 64, 255, 255], "the blue wallpaper must show its own texture, not the red one's");
}
