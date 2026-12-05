//! wallora-play WALLPAPER_DIR OUT.mp4 [--assets DIR] [--width N] [--seconds S] [--fps F] [--audio SOUND_FILE]
//! Plays a scene wallpaper frame after frame, the way the live wallpaper will (scripts kept running,
//! particles continued, videos streamed, pictures uploaded once), and records it to a video with
//! ffmpeg. Prints the rendering speed.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Instant;
use wallora_render::{Assets, Cache, Gpu, Layers, Renderer};
use wallora_scene::{from_slice, Project, Scene};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let pos: Vec<&String> = args.iter().enumerate().filter(|(i, a)| !a.starts_with("--") && (*i == 0 || !args[i - 1].starts_with("--"))).map(|(_, a)| a).collect();
    let [dir, out] = pos[..] else {
        eprintln!("usage: wallora-play WALLPAPER_DIR OUT.mp4 [--assets DIR] [--width N] [--seconds S] [--fps F]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let assets = Assets::for_wallpaper(&dir, opt("--assets").map(PathBuf::from)).expect("open wallpaper");
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).expect("project.json")).expect("project.json");
    let mut base: Scene = from_slice(&assets.get("scene.json").expect("scene.json")).expect("scene.json");
    wallora_render::scene3d::attach_model_materials(&mut base, &assets);
    let mut user = project.default_values();
    // WALLORA_VALUES=file.json: the user's own settings (as saved by the app) over the defaults.
    if let Some(saved) = std::env::var_os("WALLORA_VALUES").and_then(|p| std::fs::read(p).ok())
        && let Ok(serde_json::Value::Object(m)) = serde_json::from_slice::<serde_json::Value>(&saved) {
            for (k, v) in m {
                if user.contains_key(&k) {
                    user.insert(k, v);
                }
            }
        }
    let seconds: f32 = opt("--seconds").and_then(|t| t.parse().ok()).unwrap_or(5.0);
    let fps: f32 = opt("--fps").and_then(|t| t.parse().ok()).unwrap_or(30.0);
    let dt = 1.0 / fps;

    let size = base.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let opts = wallora_script::Options { time: 0.0, width: dim("width").max(1), height: dim("height").max(1), fps: fps as u32, ..Default::default() };
    let mut host = match wallora_script::Host::new(&base, &user, &opts) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("scripts not started: {e}");
            None
        }
    };

    let gpu = Gpu::new().expect("GPU");
    let mut cache = Cache::live();
    let mut renderer = Renderer::new(&gpu, Some(&assets));
    renderer.profile = args.iter().any(|a| a == "--profile");
    let mut per_layer: std::collections::BTreeMap<String, (f64, f64)> = Default::default();
    let first = Layers::build_with(&base, &assets, &user, 0.0, &mut Cache::default());
    let width = opt("--width").and_then(|w| w.parse().ok()).unwrap_or(1280u32).min(gpu.max_texture);
    let height = (((first.height as u64 * width as u64) / first.width.max(1) as u64) as u32).max(2) & !1;
    let width = width & !1;

    let mut ffmpeg = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{width}x{height}"), "-r", &fps.to_string(), "-i", "-"])
        .args(opt("--audio").map(|f| vec!["-t".to_string(), seconds.to_string(), "-i".to_string(), f, "-c:a".into(), "aac".into(), "-shortest".into()]).unwrap_or_default())
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("ffmpeg");
    let mut pipe = ffmpeg.stdin.take().expect("ffmpeg stdin");

    let frames = (seconds * fps).round().max(1.0) as u32;
    // Audio-reactive wallpapers hear this sound (decoded up front, in step with the frames).
    let audio = opt("--audio").map(|f| wallora_audio::offline(std::path::Path::new(&f), fps, seconds).expect("audio file"));
    let (mut t_scene, mut t_gpu) = (0.0f64, 0.0f64);
    let (mut t_anim, mut t_script, mut t_build) = (0.0f64, 0.0f64, 0.0f64);
    let mut script_errors = Vec::new();
    for n in 0..frames {
        let time = n as f32 * dt;
        let start = Instant::now();
        let mut scene = base.clone();
        scene.animate(&user, time as f64);
        let a = Instant::now();
        let bands = audio.as_ref().and_then(|a| a.get(n as usize));
        if let Some(b) = bands {
            renderer.set_audio(b.uniforms());
        }
        if let Some(h) = host.as_mut() {
            if let Some(b) = bands {
                let spectra: Vec<_> = wallora_audio::Bands::RESOLUTIONS.iter().map(|&r| (r, b.left(r), b.right(r))).collect();
                h.set_audio(&spectra);
            }
            let o = h.step(&mut scene, dt);
            script_errors.extend(o.errors);
        }
        let b = Instant::now();
        if std::env::var_os("WALLORA_FRESH_CACHE").is_some() {
            cache = Cache::live();
        }
        if std::env::var_os("WALLORA_FRESH_RENDERER").is_some() {
            renderer = Renderer::new(&gpu, Some(&assets));
        }
        if let Some(at) = opt("--png-at").and_then(|v| v.parse::<u32>().ok()).filter(|&at| at == n) {
            let layers = Layers::build_with(&scene, &assets, &user, time, &mut cache);
            renderer.render(&layers, width, height, time);
            let px = gpu.read_target(&renderer);
            let path = format!("{out}.{at}.png");
            image::RgbaImage::from_raw(width, height, px).expect("frame").save(&path).expect("save PNG");
        }
        // A fixed pointer (`--pointer x,y`, 0..1 from the top left) for parallax and cursor effects.
        let pointer = opt("--pointer").and_then(|p| {
            let (x, y) = p.split_once(',')?;
            Some([x.parse().ok()?, y.parse().ok()?])
        });
        cache.pointer = pointer;
        renderer.set_pointer(pointer);
        let layers = Layers::build_with(&scene, &assets, &user, time, &mut cache);
        let mid = Instant::now();
        if n > 0 {
            t_anim += (a - start).as_secs_f64();
            t_script += (b - a).as_secs_f64();
            t_build += (mid - b).as_secs_f64();
        }
        let (_, report) = renderer.render(&layers, width, height, time);
        // The first frame compiles shaders: left out of the averages.
        for (name, cpu, ms) in report.layer_ms.iter().filter(|_| n > 0) {
            let e = per_layer.entry(name.clone()).or_default();
            e.0 += cpu;
            e.1 += ms;
        }
        let px = gpu.read_target(&renderer);
        let end = Instant::now();
        // The first frame (shader compilation, first decodes) is left out of the averages.
        if n > 0 {
            t_scene += (mid - start).as_secs_f64();
            t_gpu += (end - mid).as_secs_f64();
        }
        if pipe.write_all(&px).is_err() {
            break;
        }
    }
    drop(pipe);
    let _ = ffmpeg.wait();
    let per = |t: f64| t * 1000.0 / frames.saturating_sub(1).max(1) as f64;
    println!(
        "{} — {frames} frames {width}×{height} on {}: scene {:.1} ms + GPU {:.1} ms per frame ({:.0} fps possible)",
        project.title,
        gpu.adapter_name,
        per(t_scene),
        per(t_gpu),
        1000.0 / (per(t_scene) + per(t_gpu)).max(0.001)
    );
    println!("  scene: clone + animate {:.2} ms, scripts {:.2} ms, layers {:.2} ms", per(t_anim), per(t_script), per(t_build));
    let mut top: Vec<_> = per_layer.into_iter().collect();
    top.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    let counted = frames.saturating_sub(1).max(1) as f64;
    for (name, (cpu, ms)) in top.iter().take(8) {
        println!("  {:>6.2} ms (CPU {:>5.2})  {name}", ms / counted, cpu / counted);
    }
    script_errors.sort();
    script_errors.dedup();
    for e in script_errors.iter().take(5) {
        println!("  script error: {}", e.chars().take(160).collect::<String>());
    }
}
