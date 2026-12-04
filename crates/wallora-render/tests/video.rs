//! Video textures: decoded through ffmpeg, frame chosen by time (skipped when the samples or ffmpeg are absent).

use wallora_render::Assets;
use wallora_render::layers::decode_texture;

#[test]
fn video_texture_frames_change_with_time() {
    let root = std::path::Path::new(env!("HOME")).join("Documents/reverse/wallpaper-engine");
    let wallpaper = root.join("echantillons/3800262433");
    if !wallpaper.exists() || std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("samples or ffmpeg missing, skipped");
        return;
    }
    let assets = Assets::open(&wallpaper, Some(root.join("programme/assets"))).expect("assets");
    let bytes = assets.get("materials/Video1.tex").expect("Video1.tex");
    let a = decode_texture(&bytes, 0.0).expect("frame at 0 s");
    let b = decode_texture(&bytes, 1.5).expect("frame at 1.5 s");
    assert!(a.width > 0 && a.height > 0);
    assert_eq!(a.rgba.len(), (a.width * a.height * 4) as usize);
    assert_eq!((a.width, a.height), (b.width, b.height));
    let changed = a.rgba.iter().zip(&b.rgba).filter(|(x, y)| x.abs_diff(**y) > 8).count();
    eprintln!("{}x{}, {} of {} channels changed between 0 s and 1.5 s", a.width, a.height, changed, a.rgba.len());
    assert!(changed > a.rgba.len() / 100, "the video should move");
}
