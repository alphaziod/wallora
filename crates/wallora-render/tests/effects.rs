use std::{fs, path::PathBuf, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{Assets, Gpu, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn unique_effect_target_survives_a_discarded_frame() {
    // Same rule as the unit tests in `material.rs`: a missing adapter is only
    // tolerated when the skip is asked for explicitly (`WALLORA_ALLOW_GPU_SKIP=1`,
    // as `tools/check-all.sh` does — it then prints the skip as its own line).
    let gpu = match Gpu::new() {
        Ok(gpu) => gpu,
        Err(_) if std::env::var_os("WALLORA_ALLOW_GPU_SKIP").as_deref() == Some(std::ffi::OsStr::new("1")) => {
            println!("GPU tests skipped (no adapter)");
            return;
        }
        Err(err) => panic!("no wgpu adapter ({err}): this GPU test would pass without proving anything; set WALLORA_ALLOW_GPU_SKIP=1 to skip it explicitly"),
    };
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let scratch = std::env::temp_dir().join(format!("wallora-effect-{}-{nonce}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let scratch = Scratch(scratch);
    let vertex = "
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
void main() { uv = a_TexCoord; gl_Position = vec4(a_Position, 1.0); }
";
    for (name, data) in [
        ("model.json", r#"{"fullscreen":true,"passthrough":true,"material":"layer.json"}"#),
        ("layer.json", r#"{"passes":[{}]}"#),
        ("fill.json", r#"{"passes":[{"shader":"fill","blending":"normal"}]}"#),
        ("display.json", r#"{"passes":[{"shader":"display","blending":"normal"}]}"#),
        ("effect.json", r#"{
          "passes":[{"material":"fill.json","target":"_rt_cache"},
                    {"material":"display.json","bind":[{"name":"_rt_cache","index":0}]}],
          "fbos":[{"name":"_rt_cache","scale":1,"format":"rgba8888","unique":true}]
        }"#),
        ("shaders/fill.vert", vertex),
        ("shaders/display.vert", vertex),
        ("shaders/fill.frag", "
uniform float g_Time;
void main() { if (g_Time > 0.1) discard; gl_FragColor = vec4(1.0, 0.0, 0.0, 1.0); }
"),
        ("shaders/display.frag", "
varying vec2 uv;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv); }
"),
    ] {
        let path = scratch.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    let scene: Scene = serde_json::from_str(r#"{
        "general":{"orthogonalprojection":{"width":16,"height":16}},
        "objects":[{"id":1,"image":"model.json","effects":[{"file":"effect.json"}]}]
    }"#).unwrap();
    let assets = Assets::open(&scratch.0, None).unwrap();
    let mut layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(&gpu, Some(&assets));
    let pixel = |renderer: &Renderer<'_>| {
        let frame = gpu.read_target(renderer);
        let center = 4 * (8 * 16 + 8);
        <[u8; 4]>::try_from(&frame[center..center + 4]).unwrap()
    };
    for time in [0.0, 1.0] {
        let (_, report) = renderer.render(&layers, 16, 16, time);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.effect_passes, 2);
        assert_eq!(pixel(&renderer), [255, 0, 0, 255]);
    }
    layers.quads[0].effects[0].fbos[0].unique = false;
    renderer.render(&layers, 16, 16, 1.0);
    assert_eq!(pixel(&renderer), [0, 0, 0, 255]);
}
