//! A wallpaper that does not move is not drawn again (`still`): the key of its picture stays
//! the same from frame to frame, and the pixels are the same; a shader reading the time gives
//! no key; one reading the pointer gives a key that follows it.

use std::{fs, path::{Path, PathBuf}};
use wallora_render::{gpu_or_skip, layers::Cache, Assets, Layers, Renderer};
use wallora_scene::{framing::Frame, Scene, UserValues};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A raw 2×1 RGBA8 texture: red then blue.
fn tex() -> Vec<u8> {
    let mut t = b"TEXV0005\0TEXI0001\0".to_vec();
    for word in [0u32, 0, 2, 1, 2, 1, 0] {
        t.extend(word.to_le_bytes());
    }
    t.extend(b"TEXB0001\0");
    for word in [1u32, 1, 2, 1, 8] {
        t.extend(word.to_le_bytes());
    }
    t.extend([255, 0, 0, 255, 0, 0, 255, 255]);
    t
}

/// One image layer drawn with a fragment shader whose body is `body`.
fn wallpaper(dir: &Path, uniforms: &str, body: &str) {
    let frag = format!("varying vec2 uv;\nuniform sampler2D g_Texture0;\n{uniforms}\nvoid main() {{ {body} }}\n");
    for (name, data) in [
        ("scene.json", r#"{
            "general":{"orthogonalprojection":{"width":16,"height":16},"clearcolor":"0 0 0"},
            "objects":[{"id":1,"image":"models/layer.json","origin":"8 8 0","size":"16 16"}]
        }"#.to_string()),
        ("models/layer.json", r#"{"material":"materials/layer.json"}"#.to_string()),
        ("materials/layer.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["pic"]}]}"#.to_string()),
        ("shaders/img.vert", "attribute vec3 a_Position;\nattribute vec2 a_TexCoord;\nvarying vec2 uv;\nvoid main() { uv = a_TexCoord; gl_Position = vec4(a_Position, 1.0); }\n".to_string()),
        ("shaders/img.frag", frag),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fs::write(dir.join("materials/pic.tex"), tex()).unwrap();
}

/// Plays `dir` as the player does (one cache for every frame): the key read before each frame
/// is drawn, and the pixels drawn, at the times given with the pointer given.
fn play(dir: &Path, frames: &[(f32, Option<[f32; 2]>)], gpu: &wallora_render::Gpu) -> Vec<(Option<u64>, Vec<u8>)> {
    let assets = Assets::open(dir, None).unwrap();
    let scene: Scene = wallora_scene::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let mut cache = Cache::live();
    let mut renderer = Renderer::new(gpu, Some(&assets));
    let mut out = Vec::new();
    for &(time, pointer) in frames {
        let layers = Layers::build_with(&scene, &assets, &UserValues::new(), time, &mut cache);
        renderer.set_pointer(pointer);
        let key = renderer.still_key(&layers, (16, 16), (16, 16));
        renderer.render(&layers, 16, 16, time);
        out.push((key, gpu.read_target(&renderer)));
    }
    out
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("wallora-still-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

#[test]
fn a_still_picture_keeps_its_key_and_its_pixels() {
    let Some(gpu) = gpu_or_skip() else { return };
    let dir = scratch("plain");
    wallpaper(&dir.0, "", "gl_FragColor = texSample2D(g_Texture0, uv);");
    let frames = play(&dir.0, &[(0.0, None), (0.5, None), (1.0, None), (7.0, None)], &gpu);
    // The first key is read before anything was drawn; from the second on, the same one.
    let keys: Vec<_> = frames.iter().map(|f| f.0).collect();
    assert!(keys[1].is_some(), "a still picture has a key");
    assert_eq!(keys[1], keys[2]);
    assert_eq!(keys[2], keys[3]);
    // And the frames it would skip are the same pixels.
    assert_eq!(frames[0].1, frames[3].1, "seven seconds later, the same picture");
    assert!(frames[0].1.chunks(4).any(|p| p[0] > 100) && frames[0].1.chunks(4).any(|p| p[2] > 100), "the picture is drawn (red and blue, filtered)");

    // The same layers at another size, or with another framing, are another picture.
    let assets = Assets::open(&dir.0, None).unwrap();
    let scene: Scene = wallora_scene::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let mut cache = Cache::live();
    let layers = Layers::build_with(&scene, &assets, &UserValues::new(), 0.0, &mut cache);
    let mut renderer = Renderer::new(&gpu, Some(&assets));
    renderer.render(&layers, 16, 16, 0.0);
    let key = renderer.still_key(&layers, (16, 16), (16, 16));
    assert!(key.is_some());
    assert_ne!(key, renderer.still_key(&layers, (32, 32), (16, 16)), "another render size");
    assert_ne!(key, renderer.still_key(&layers, (16, 16), (8, 16)), "another shown size");
    renderer.set_framing(Frame { x: 0.0, ..Frame::CENTRED });
    assert_ne!(key, renderer.still_key(&layers, (16, 16), (16, 16)), "another framing");
}

#[test]
fn a_shader_reading_the_time_has_no_key() {
    let Some(gpu) = gpu_or_skip() else { return };
    let dir = scratch("time");
    wallpaper(&dir.0, "uniform float g_Time;", "gl_FragColor = texSample2D(g_Texture0, uv) * fract(g_Time);");
    let frames = play(&dir.0, &[(0.25, None), (0.5, None), (0.75, None)], &gpu);
    assert!(frames[1].0.is_none() && frames[2].0.is_none(), "it changes by itself");
    assert_ne!(frames[1].1, frames[2].1, "and indeed it does");
}

#[test]
fn a_shader_reading_the_pointer_has_a_key_that_follows_it() {
    let Some(gpu) = gpu_or_skip() else { return };
    let dir = scratch("pointer");
    wallpaper(&dir.0, "uniform vec2 g_PointerPosition;", "gl_FragColor = texSample2D(g_Texture0, uv) * g_PointerPosition.x;");
    let a = Some([0.25, 0.5]);
    let b = Some([0.75, 0.5]);
    let frames = play(&dir.0, &[(0.0, a), (0.1, a), (0.2, a), (0.3, b), (0.4, b), (0.5, b)], &gpu);
    let keys: Vec<_> = frames.iter().map(|f| f.0).collect();
    assert!(keys[1].is_some());
    assert_eq!(keys[1], keys[2], "the pointer stays: the same picture");
    assert_ne!(keys[2], keys[3], "the pointer moves: another picture");
    // The pointer's last position catches up one frame later, then the key settles.
    assert_ne!(keys[3], keys[4]);
    assert_eq!(keys[4], keys[5]);
    assert_ne!(frames[2].1, frames[5].1, "the picture follows the pointer");
}
