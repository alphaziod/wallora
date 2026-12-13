//! Shared offscreen entry point for images and diagnostic-only renders.

use crate::{
    DiagnosticReport, Engine, Machine, Privacy, Reader, RenderTarget, Sample, Source,
    attached_screens,
};
use image::{RgbaImage, imageops::FilterType};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use wallora_render::{Assets, Gpu, Layers, Renderer};
use wallora_scene::{Project, Scene, from_slice};

const SNAPSHOT_USAGE: &str = "wallora-snapshot WALLPAPER_DIR OUT.png [--assets DIR] [--width N] [--time SECONDS] [--no-scripts] [--simple] [--verbose] [--report FILE]";
const REPORT_USAGE: &str = "wallora-report WALLPAPER_DIR... [--out FILE] [--text]   (several folders: one report, the machine once)\n       wallora-report --from SAVED.json [--out FILE] [--text]";

#[derive(Default, Clone)]
struct Args {
    dir: PathBuf,
    /// `wallora-report` only: every wallpaper folder given (one combined report).
    dirs: Vec<PathBuf>,
    image: Option<PathBuf>,
    assets: Option<PathBuf>,
    report: Option<PathBuf>,
    from: Option<PathBuf>,
    width: Option<u32>,
    time: f32,
    text: bool,
    simple: bool,
    no_scripts: bool,
    verbose: bool,
}

impl Args {
    fn parse(
        args: impl IntoIterator<Item = std::ffi::OsString>,
        report_only: bool,
    ) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut options = Self::default();
        let mut paths = Vec::new();
        let mut positional = false;
        while let Some(arg) = args.next() {
            if positional || !arg.to_string_lossy().starts_with("--") {
                paths.push(PathBuf::from(arg));
                continue;
            }
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{} requires a value", arg.to_string_lossy()))
            };
            match arg.to_str() {
                Some("--") => positional = true,
                Some("--out") if report_only => options.report = Some(value()?.into()),
                Some("--text") if report_only => options.text = true,
                Some("--from") if report_only => options.from = Some(value()?.into()),
                Some("--report") if !report_only => options.report = Some(value()?.into()),
                Some("--assets") if !report_only => options.assets = Some(value()?.into()),
                Some("--width") if !report_only => {
                    options.width = Some(
                        value()?
                            .to_str()
                            .and_then(|v| v.parse::<u32>().ok())
                            .filter(|w| *w > 0)
                            .ok_or("--width requires a positive integer")?,
                    );
                }
                Some("--time") if !report_only => {
                    options.time = value()?
                        .to_str()
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|t| t.is_finite())
                        .ok_or("--time requires a finite number")?;
                }
                Some("--simple") if !report_only => options.simple = true,
                Some("--no-scripts") if !report_only => options.no_scripts = true,
                Some("--verbose") if !report_only => options.verbose = true,
                _ => return Err(format!("unknown option {}", arg.to_string_lossy())),
            }
        }
        let mut paths = paths.into_iter();
        if options.from.is_some() {
            return match paths.next() {
                Some(_) => Err("--from replaces the wallpaper directory".into()),
                None => Ok(options),
            };
        }
        options.dir = paths.next().ok_or("wallpaper directory is required")?;
        if report_only {
            options.dirs = std::iter::once(options.dir.clone()).chain(paths.by_ref()).collect();
        }
        if !report_only {
            options.image = Some(paths.next().ok_or("PNG output path is required")?);
        }
        if paths.next().is_some() {
            return Err("too many positional arguments".into());
        }
        if options.image.is_some() && options.image == options.report {
            return Err("the PNG and diagnostic report require separate paths".into());
        }
        Ok(options)
    }
}

pub fn main(reader: Reader) {
    let report_only = matches!(reader, Reader::Report);
    let usage = if report_only {
        REPORT_USAGE
    } else {
        SNAPSHOT_USAGE
    };
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && matches!(args[0].to_str(), Some("--help" | "-h")) {
        println!("usage: {usage}");
        return;
    }
    let options = Args::parse(args, report_only).unwrap_or_else(|error| {
        eprintln!("{error}\nusage: {usage}");
        std::process::exit(2);
    });
    if options.dirs.len() > 1 {
        // One report for several wallpapers: one that fails is listed with its error.
        let reports: Vec<_> = options
            .dirs
            .iter()
            .map(|dir| {
                let one = Args { dir: dir.clone(), ..options.clone() };
                match run(one, reader) {
                    Ok(Some(report)) => report,
                    Ok(None) => DiagnosticReport::failed(dir, "no report"),
                    Err(error) => DiagnosticReport::failed(dir, &error.to_string()),
                }
            })
            .collect();
        if let Err(error) = emit_all(&reports, &options) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    match run(options.clone(), reader) {
        Ok(Some(report)) => {
            if let Err(error) = emit(&report, &options) {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// The report asked for (`None` for a plain snapshot without `--report`).
fn run(options: Args, reader: Reader) -> Result<Option<DiagnosticReport>, Box<dyn std::error::Error>> {
    if let Some(from) = &options.from {
        return Ok(Some(DiagnosticReport::load(from)?));
    }
    let report_only = matches!(reader, Reader::Report);
    let make_report = options.report.is_some() || report_only;
    let dir = &options.dir;
    let shared = if report_only {
        wallora_library::we_assets()
    } else {
        options.assets.clone()
    };
    let assets = Assets::for_wallpaper(dir, shared)?;
    let project: Project = from_slice(&std::fs::read(dir.join("project.json"))?)?;
    let source = make_report.then(|| Source::new(dir, &project, reader));
    if make_report {
        assets.enable_diagnostics();
    }
    let mut diagnostic = make_report.then(|| (Privacy::system(), Engine::default()));
    let scene_data = assets.get("scene.json").ok_or("scene.json is missing")?;
    let mut scene: Scene = from_slice(&scene_data)?;
    wallora_render::scene3d::attach_model_materials(&mut scene, &assets);
    let mut user = project.default_values();
    // What the user saved in the app: the wallpaper as they see it, not the bare defaults (the
    // player applies the same values; without this, a snapshot misses every switched property).
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for (key, value) in wallora_library::load_user_values(&id) {
        if let Some(old) = user.get_mut(&key) {
            *old = value;
        } else if key == wallora_scene::xray::XRAY_SIZE_KEY {
            user.insert(key, value);
        }
    }
    if report_only && let Some(source) = &source {
        user.extend(source.saved());
    }
    // WALLORA_VALUES=file.json: the user's own settings (as saved by the app) over the defaults.
    if let Some(saved) = std::env::var_os("WALLORA_VALUES").and_then(|p| std::fs::read(p).ok())
        && let Ok(serde_json::Value::Object(values)) = serde_json::from_slice(&saved)
    {
        for (key, value) in values {
            if let Some(old) = user.get_mut(&key) {
                *old = value;
            }
        }
    }

    let begin = Instant::now();
    let time = options.time;
    // Keyframe animations first (scripts may read the animated values).
    scene.animate(&user, f64::from(time));
    let size = scene
        .general
        .get("orthogonalprojection")
        .map(|l| l.value.clone());
    let dim = |key| {
        size.as_ref()
            .and_then(|s| s.get(key))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32
    };
    let script_options = wallora_script::Options {
        time,
        width: dim("width").max(1),
        height: dim("height").max(1),
        ..Default::default()
    };
    let scripts =
        (!options.no_scripts).then(|| wallora_script::apply(&mut scene, &user, &script_options));
    let layers = Layers::build(&scene, &assets, &user, time);
    if let Some((privacy, engine)) = &mut diagnostic {
        if let Some(scripts) = &scripts {
            engine.scripts(privacy, &scripts.errors);
        }
        engine.layers(&scene, &layers);
    }
    let mut cpu_ms = begin.elapsed().as_secs_f64() * 1000.0;

    let gpu = Gpu::new().map_err(io::Error::other)?;
    let width = options
        .width
        .unwrap_or(layers.width)
        .clamp(1, gpu.max_texture);
    let height = ((u64::from(layers.height) * u64::from(width)) / u64::from(layers.width.max(1)))
        .clamp(1, u64::from(gpu.max_texture)) as u32;
    let mut renderer = Renderer::new(&gpu, (!options.simple).then_some(&assets));
    if time > 0.0
        && !options.simple
        && layers
            .quads
            .iter()
            .flat_map(|q| &q.effects)
            .flat_map(|effect| &effect.fbos)
            .any(|fbo| fbo.unique)
    {
        // Seed cached effects that only draw when dirty. For the full history, use wallora-play.
        let mut initial: Scene = from_slice(&scene_data)?;
        wallora_render::scene3d::attach_model_materials(&mut initial, &assets);
        initial.animate(&user, 0.0);
        if !options.no_scripts {
            let init = wallora_script::apply(
                &mut initial,
                &user,
                &wallora_script::Options {
                    time: 0.0,
                    ..script_options
                },
            );
            if let Some((privacy, engine)) = &mut diagnostic {
                engine.scripts(privacy, &init.errors);
            }
        }
        let initial_layers = Layers::build(&initial, &assets, &user, 0.0);
        let report = renderer.render(&initial_layers, width, height, 0.0).1;
        if let Some((privacy, engine)) = &mut diagnostic {
            engine.layers(&initial, &initial_layers);
            engine.rendered(privacy, report);
        }
        // Accumulating effects start with an empty buffer. Draw one second of preparation.
        for _ in 0..30 {
            renderer.render(&layers, width, height, time);
        }
    }
    if make_report {
        renderer.enable_timing();
    }
    let begin = Instant::now();
    let report = renderer.render(&layers, width, height, time).1.clone();
    cpu_ms += begin.elapsed().as_secs_f64() * 1000.0;
    let image = options
        .image
        .as_deref()
        .map(|output| {
            let pixels = gpu.read_target(&renderer);
            let image =
                RgbaImage::from_raw(width, height, pixels).ok_or("unexpected GPU image size")?;
            image.save(output)?;
            Ok::<_, Box<dyn std::error::Error>>(image)
        })
        .transpose()?;

    if !report_only {
        log_snapshot(
            &project,
            dir,
            &layers,
            &report,
            &image,
            scripts.as_ref(),
            options.verbose,
            &gpu.adapter_name,
        );
    }

    if let (Some((privacy, mut engine)), Some(source)) = (diagnostic, source) {
        if report_only {
            gpu.device().poll(wgpu::PollType::wait_indefinitely())?;
        }
        engine.rendered(&privacy, &report);
        engine.frame(Instant::now(), cpu_ms, renderer.take_gpu_ms(), false);
        let machine = Machine::new(&gpu, attached_screens());
        let sample = Sample {
            scene,
            layers,
            screens: Vec::new(),
            outputs: vec![RenderTarget::image((width, height), options.simple)],
        };
        let mut report = DiagnosticReport::collect(
            &source, &privacy, &assets, &machine, &sample, &user, &engine,
        );
        if report_only {
            report.merge_saved();
        }
        return Ok(Some(report));
    }
    Ok(None)
}

/// Several reports: the combined text, or a JSON array.
fn emit_all(reports: &[DiagnosticReport], options: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = if options.text {
        DiagnosticReport::combined(reports)
    } else {
        let all: Result<Vec<_>, _> = reports.iter().map(DiagnosticReport::json).collect();
        format!("[{}]", all?.join(","))
    };
    match &options.report {
        Some(output) => crate::write_atomic(output, bytes.as_bytes())?,
        None => io::stdout().lock().write_all(bytes.as_bytes())?,
    }
    Ok(())
}

/// To `--out` (atomic, owner-only) or to the standard output.
fn emit(report: &DiagnosticReport, options: &Args) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(output) = &options.report {
        report.write(output, options.text)?;
    } else if options.text {
        io::stdout().lock().write_all(report.text().as_bytes())?;
    } else {
        io::stdout().lock().write_all(report.json()?.as_bytes())?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn log_snapshot(
    project: &Project,
    dir: &Path,
    layers: &Layers,
    report: &wallora_render::gpu::Report,
    image: &Option<RgbaImage>,
    scripts: Option<&wallora_script::Outcome>,
    verbose: bool,
    adapter: &str,
) {
    let Some(img) = image else { return };
    let (width, height) = img.dimensions();
    println!(
        "{} — {}×{} on {}, {} layers drawn, {} skipped",
        project.title,
        width,
        height,
        adapter,
        layers.quads.len(),
        layers.skipped.len()
    );
    println!(
        "  {} layers with their own shader, {} with the simple shader; {} effect passes, {} skipped; {} particles",
        report.material_draws,
        report.fallback_draws,
        report.effect_passes,
        report.effect_passes_skipped,
        report.particle_sprites
    );
    for error in &report.errors {
        println!(
            "  shader not usable yet: {}",
            error.lines().next().unwrap_or("")
        );
    }
    if let Some(scripts) = scripts {
        println!(
            "  {} scripts over {} frames, {} failed",
            scripts.scripts,
            scripts.frames,
            scripts.errors.len()
        );
        if verbose {
            for error in &scripts.errors {
                println!(
                    "  script error: {}",
                    error.chars().take(160).collect::<String>()
                );
            }
        }
    }
    if verbose {
        for q in &layers.quads {
            println!("  drawn: {} {:?} {:?}", q.name, q.blend, q.corners);
        }
        for (name, why) in &layers.skipped {
            println!("  skipped: {name} ({why})");
        }
    }

    if let Some(preview) = project
        .preview
        .as_deref()
        .map(|p| dir.join(p))
        .filter(|p| p.is_file())
    {
        // A GIF preview is an animation (often starting with a fade): compare with its closest frame.
        let frames: Vec<RgbaImage> = if preview
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
        {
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
        let crop =
            image::imageops::crop_imm(img, (width - cw) / 2, (height - ch) / 2, cw, ch).to_image();
        let a = image::imageops::resize(&crop, 128, (128 * ph / pw).max(1), FilterType::Triangle);
        let diff = |p: &RgbaImage| {
            let b = image::imageops::resize(p, a.width(), a.height(), FilterType::Triangle);
            a.pixels()
                .zip(b.pixels())
                .map(|(x, y)| {
                    (0..3)
                        .map(|i| (x[i] as f64 - y[i] as f64).abs())
                        .sum::<f64>()
                        / 3.0
                })
                .sum::<f64>()
                / (a.width() * a.height()) as f64
        };
        let (best, d) = frames
            .iter()
            .map(diff)
            .enumerate()
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .unwrap();
        println!(
            "difference with {}: {d:.1} (frame {best}/{})",
            preview.file_name().unwrap().to_string_lossy(),
            frames.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::Args;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(std::ffi::OsString::from), true)
    }

    #[test]
    fn from_replaces_the_wallpaper_directory() {
        let a = parse(&["--from", "saved.json", "--text"]).unwrap();
        assert_eq!(a.from.as_deref(), Some(std::path::Path::new("saved.json")));
        assert!(a.text);
        assert!(parse(&["--from", "saved.json", "dir"]).is_err());
        assert!(parse(&["--text"]).is_err());
        assert!(Args::parse(["--from", "x", "dir", "out.png"].map(std::ffi::OsString::from), false).is_err());
    }
}
