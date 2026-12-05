//! wallora-snapshot WALLPAPER_DIR OUT.png [--assets DIR] [--width N]
//! Renders a scene wallpaper (folder with project.json + scene.pkg) to a PNG and, when the folder has
//! a preview image, prints the mean difference with it (0 = identical, 255 = opposite).

use image::{imageops::FilterType, RgbaImage};
use std::path::PathBuf;
use wallora_render::{Assets, Gpu, Layers, Renderer};
use wallora_scene::{from_slice, Project, Scene};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let pos: Vec<&String> = args.iter().enumerate().filter(|(i, a)| !a.starts_with("--") && (*i == 0 || !args[i - 1].starts_with("--"))).map(|(_, a)| a).collect();
    let [dir, out] = pos[..] else {
        eprintln!("usage: wallora-snapshot WALLPAPER_DIR OUT.png [--assets DIR] [--width N]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let assets = Assets::for_wallpaper(&dir, opt("--assets").map(PathBuf::from)).expect("open wallpaper");
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).expect("project.json")).expect("project.json");
    let scene_data = assets.get("scene.json").expect("scene.json");
    let mut scene: Scene = from_slice(&scene_data).expect("scene.json");
    let time = opt("--time").and_then(|t| t.parse().ok()).unwrap_or(0.0);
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
    // Keyframe animations first (scripts may read the animated values).
    scene.animate(&user, time as f64);
    // Scripted values are computed first (unless --no-scripts), then the scene is plain values.
    let run_scripts = !args.iter().any(|a| a == "--no-scripts");
    let size = scene.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let opts = wallora_script::Options { time, width: dim("width").max(1), height: dim("height").max(1), ..Default::default() };
    let scripts = run_scripts.then(|| wallora_script::apply(&mut scene, &user, &opts));
    let layers = Layers::build(&scene, &assets, &user, time);

    let gpu = Gpu::new().expect("GPU");
    let width = opt("--width").and_then(|w| w.parse().ok()).unwrap_or(layers.width).min(gpu.max_texture);
    let height = ((layers.height as u64 * width as u64) / layers.width as u64) as u32;
    let simple = args.iter().any(|a| a == "--simple");
    let needs_initial_frame = time > 0.0 && !simple && layers.quads.iter()
        .flat_map(|q| &q.effects)
        .flat_map(|effect| &effect.fbos)
        .any(|fbo| fbo.unique);
    let (px, report) = if needs_initial_frame {
        // Seed cached effects that only draw when dirty. For the full history, use wallora-play.
        let mut initial: Scene = from_slice(&scene_data).expect("scene.json");
        initial.animate(&user, 0.0);
        if run_scripts {
            wallora_script::apply(&mut initial, &user, &wallora_script::Options { time: 0.0, ..opts });
        }
        let mut renderer = Renderer::new(&gpu, Some(&assets));
        renderer.render(&Layers::build(&initial, &assets, &user, 0.0), width, height, 0.0);
        // Accumulating effects (motionblur at rate 0.13…) start from an empty buffer: after one
        // frame the picture is mostly black, while playback has converged within a second. Draw
        // the frame a second's worth of times first (1444077782 rain was half as bright).
        for _ in 0..30 {
            renderer.render(&layers, width, height, time);
        }
        let report = renderer.render(&layers, width, height, time).1.clone();
        (gpu.read_target(&renderer), report)
    } else {
        gpu.render(&layers, width, height, (!simple).then_some(&assets), time)
    };
    let img = RgbaImage::from_raw(width, height, px).unwrap();
    img.save(out).expect("save PNG");
    println!("{} — {}×{} on {}, {} layers drawn, {} skipped", project.title, width, height, gpu.adapter_name, layers.quads.len(), layers.skipped.len());
    println!(
        "  {} layers with their own shader, {} with the simple shader; {} effect passes, {} skipped; {} particles",
        report.material_draws, report.fallback_draws, report.effect_passes, report.effect_passes_skipped, report.particle_sprites
    );
    for e in &report.errors {
        println!("  shader not usable yet: {}", e.lines().next().unwrap_or(""));
    }
    if let Some(s) = &scripts {
        println!("  {} scripts over {} frames, {} failed", s.scripts, s.frames, s.errors.len());
        if args.iter().any(|a| a == "--verbose") {
            for e in &s.errors {
                println!("  script error: {}", e.chars().take(160).collect::<String>());
            }
        }
    }
    if args.iter().any(|a| a == "--verbose") {
        for q in &layers.quads {
            println!("  drawn: {} {:?} {:?}", q.name, q.blend, q.corners);
        }
        for (n, why) in &layers.skipped {
            println!("  skipped: {n} ({why})");
        }
    }

    if let Some(preview) = project.preview.as_deref().map(|p| dir.join(p)).filter(|p| p.is_file()) {
        // A GIF preview is an animation (often starting with a fade): compare with its closest frame.
        let frames: Vec<RgbaImage> = if preview.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) {
            use image::AnimationDecoder;
            let file = std::io::BufReader::new(std::fs::File::open(&preview).expect("preview"));
            image::codecs::gif::GifDecoder::new(file)
                .expect("gif")
                .into_frames()
                .take(240)
                .filter_map(|f| f.ok().map(|f| f.into_buffer()))
                .collect()
        } else {
            vec![image::open(&preview).expect("preview").to_rgba8()]
        };
        let Some(first) = frames.first() else { return };
        let (pw, ph) = (first.width(), first.height());
        // Previews are usually a centred square crop: compare the same area.
        let (cw, ch) = if pw * height > ph * width {
            (width, (width as u64 * ph as u64 / pw as u64) as u32)
        } else {
            ((height as u64 * pw as u64 / ph as u64) as u32, height)
        };
        let crop = image::imageops::crop_imm(&img, (width - cw) / 2, (height - ch) / 2, cw, ch).to_image();
        let a = image::imageops::resize(&crop, 128, (128 * ph / pw).max(1), FilterType::Triangle);
        let diff = |p: &RgbaImage| {
            let b = image::imageops::resize(p, a.width(), a.height(), FilterType::Triangle);
            a.pixels().zip(b.pixels()).map(|(x, y)| (0..3).map(|i| (x[i] as f64 - y[i] as f64).abs()).sum::<f64>() / 3.0).sum::<f64>()
                / (a.width() * a.height()) as f64
        };
        let (best, d) = frames.iter().map(diff).enumerate().min_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
        println!("difference with {}: {d:.1} (frame {best}/{})", preview.file_name().unwrap().to_string_lossy(), frames.len());
    }
}
