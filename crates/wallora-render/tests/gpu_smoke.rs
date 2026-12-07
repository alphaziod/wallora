use wallora_render::{gpu_or_skip, Assets, Layers};
use wallora_scene::{Scene, UserValues};

/// Smallest GPU-backed end-to-end test: a real adapter renders an empty scene
/// offscreen. It exists twice over — as a device smoke test, and as the live
/// proof that a GPU test in a new file inherits the dedicated `GPU-tests`
/// step of `tools/check-all.sh` for free: the script enumerates the guarded
/// targets by grepping `gpu_or_skip` across `crates/`, so this file shows up
/// there without the script listing it by hand.
#[test]
fn a_device_renders_an_empty_scene_offscreen() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let scratch = std::env::temp_dir().join(format!("wallora-gpu-smoke-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&scratch).unwrap();
    let assets = Assets::open(&scratch, None).unwrap();
    let scene: Scene = serde_json::from_str(r#"{
        "general":{"orthogonalprojection":{"width":8,"height":8}},
        "objects":[]
    }"#).unwrap();
    let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
    let (pixels, report) = gpu.render(&layers, 8, 8, Some(&assets), 0.0);
    std::fs::remove_dir_all(&scratch).ok();
    assert_eq!(pixels.len(), 8 * 8 * 4);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let first = &pixels[0..4];
    assert!(pixels.chunks(4).all(|pixel| pixel == first), "an empty scene must render a uniform background");
}
