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

/// A video wallpaper plays its own sound track: its one-layer scene carries the video as its
/// sound, and the app offers its sound switch. A video without a track stays without sound.
#[test]
fn a_video_wallpaper_plays_its_sound_track() {
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg missing, skipped");
        return;
    }
    let base = std::env::temp_dir().join(format!("wallora-video-sound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for (name, sound) in [("with", true), ("without", false)] {
        let dir = base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), r#"{"type": "video", "file": "clip.mp4", "title": "t"}"#).unwrap();
        let mut ffmpeg = std::process::Command::new("ffmpeg");
        ffmpeg.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=64x36:rate=10:duration=1"]);
        if sound {
            ffmpeg.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-c:a", "aac"]);
        }
        let made = ffmpeg.args(["-pix_fmt", "yuv420p"]).arg(dir.join("clip.mp4")).status().unwrap();
        assert!(made.success(), "ffmpeg made the clip");
        let assets = Assets::for_wallpaper(&dir, None).expect("assets");
        let scene: wallora_scene::Scene = wallora_scene::from_slice(&assets.get("scene.json").unwrap()).unwrap();
        let sounds = wallora_scene::sound::sounds(&scene, &wallora_scene::UserValues::new());
        if sound {
            assert_eq!(sounds.len(), 1, "the video is the layer's sound");
            assert_eq!((sounds[0].path.as_str(), sounds[0].looping), ("clip.mp4", true));
            assert!(wallora_scene::sound::file(&dir, &sounds[0].path, &base.join("cache")).is_ok_and(|p| p == dir.join("clip.mp4")));
        } else {
            assert!(sounds.is_empty(), "no track, no sound");
        }
        assert_eq!(wallora_scene::sound::has_sounds(&dir), sound, "the app's sound switch");
    }
    let _ = std::fs::remove_dir_all(&base);
}
