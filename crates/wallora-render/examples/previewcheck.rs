//! previewcheck WALLPAPER_DIR [--render RENDER.png]
//!
//! One TSV line: how close the wallpaper's own preview is to the pictures its package holds
//! (every texture, decoded; the frames of a video) and to what Wallora draws, each compared at
//! several crops (the preview is often a part of the picture). It tells a package whose preview
//! shows something the package does not hold apart from a real drawing defect:
//!
//! - `render-matches`: the drawing looks like the preview;
//! - `render-differs`: a picture of the package looks like the preview, the drawing does not
//!   (look at it: a defect of the engine is likely);
//! - `package-differs`: nothing in the package looks like the preview (a composite, a frame of
//!   an animation, another picture): the score says nothing about the drawing;
//! - `flat-preview`: the preview is one colour, nothing can be compared with it.
//!
//! A video's preview is often another moment of the clip: its drawing is compared with the
//! video's own frame at the moment drawn (`--time`, 1 s by default) instead.
//!
//! Scores: mean absolute difference of 32×32 colour thumbnails, 0 to 255, lower is closer.
//! Columns: id, type, textures compared, closest texture, its score, render score, verdict.
//! Run through `tools/preview-check.sh`.

use image::{imageops::FilterType, RgbImage};
use std::path::{Path, PathBuf};

/// A score at or under this is "looks like it" (own textures score 2 to 10, foreign ones 40+).
const MATCH: f32 = 30.0;
const THUMB: u32 = 32;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("usage: previewcheck WALLPAPER_DIR [--render RENDER.png]"));
    let mut render = None;
    let mut time = 1.0;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--render" => render = args.next().map(PathBuf::from),
            "--time" => time = args.next().and_then(|t| t.parse().ok()).unwrap_or(time),
            _ => {}
        }
    }
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let project: serde_json::Value = std::fs::read(dir.join("project.json")).ok().and_then(|b| serde_json::from_slice(strip_bom(&b)).ok()).unwrap_or_default();
    let kind = project["type"].as_str().unwrap_or("?").to_ascii_lowercase();
    let Some(preview) = project["preview"].as_str().and_then(|p| wallora_formats::paths::safe_join(&dir, p)).and_then(|p| image::open(p).ok()).map(|i| i.to_rgb8()) else {
        println!("{id}\t{kind}\t0\t-\t-\t-\tno-preview");
        return;
    };
    let all = pictures(&dir, &kind, &project, time);
    // A video's own frame stays the reference even when it is one colour (a fade from black).
    let own = (kind == "video").then(|| all.iter().find(|(n, _)| *n == format!("frame@{time}s")).cloned()).flatten();
    let pictures: Vec<_> = all.into_iter().filter(|(_, p)| !flat(p)).collect();
    let best = pictures.iter().map(|(name, pic)| (name.as_str(), score(&preview, pic))).min_by(|a, b| a.1.total_cmp(&b.1));
    let drawn = render.and_then(|p| image::open(p).ok()).map(|i| i.to_rgb8());
    // A video: the drawing against the clip's own frame at that moment.
    let rendered = drawn.as_ref().map(|d| match &own {
        Some((_, frame)) => score(frame, d),
        None => score(&preview, d),
    });
    let verdict = match (rendered, best.map(|b| b.1)) {
        _ if flat(&preview) && own.is_none() => "flat-preview",
        (None, _) => "-",
        (Some(r), _) if own.is_some() && r <= MATCH => "render-matches",
        (Some(_), _) if own.is_some() => "render-differs",
        (Some(r), _) if r <= MATCH => "render-matches",
        (Some(_), Some(t)) if t <= MATCH => "render-differs",
        _ => "package-differs",
    };
    let fmt = |v: Option<f32>| v.map_or("-".to_string(), |v| format!("{v:.1}"));
    println!("{id}\t{kind}\t{}\t{}\t{}\t{}\t{verdict}", pictures.len(), best.map_or("-", |b| b.0), fmt(best.map(|b| b.1)), fmt(rendered));
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)
}

/// The pictures of the package: every texture (its useful area), or frames of the video.
fn pictures(dir: &Path, kind: &str, project: &serde_json::Value, time: f64) -> Vec<(String, RgbImage)> {
    let mut out = Vec::new();
    if kind == "video" {
        if let Some(file) = project["file"].as_str().and_then(|f| wallora_formats::paths::safe_join(dir, f)) {
            let video = wallora_render::video::Video::open(file);
            for t in [0.0, 3.0, 6.0, 12.0, time] {
                if let Ok((w, h, rgba)) = video.frame_at(t)
                    && let Some(img) = image::RgbaImage::from_raw(w, h, rgba)
                {
                    out.push((format!("frame@{t}s"), image::DynamicImage::ImageRgba8(img).to_rgb8()));
                }
            }
        }
        return out;
    }
    let mut add = |name: String, bytes: &[u8]| {
        let Ok(t) = wallora_render::layers::decode_texture(bytes, 0.0) else { return };
        if t.width < 64 || t.height < 64 {
            return;
        }
        let Some(img) = image::RgbaImage::from_raw(t.width, t.height, t.rgba.clone()) else { return };
        // The useful area of the texture (padded to a power of two), the first frame of a sheet.
        let uv = t.frames.first().map_or(t.uv, |f| f.0);
        let (x0, y0) = ((uv[0] * t.width as f32) as u32, (uv[1] * t.height as f32) as u32);
        let (x1, y1) = ((uv[2] * t.width as f32).ceil() as u32, (uv[3] * t.height as f32).ceil() as u32);
        let (w, h) = (x1.saturating_sub(x0).max(1).min(t.width - x0.min(t.width - 1)), y1.saturating_sub(y0).max(1).min(t.height - y0.min(t.height - 1)));
        let area = image::imageops::crop_imm(&img, x0.min(t.width - 1), y0.min(t.height - 1), w, h).to_image();
        out.push((name, image::DynamicImage::ImageRgba8(area).to_rgb8()));
    };
    if let Some(pkg) = wallora_formats::paths::safe_join(dir, "scene.pkg").and_then(|p| wallora_formats::Package::open(p).ok()) {
        for e in pkg.entries() {
            if e.path.ends_with(".tex") && let Some(bytes) = pkg.get(&e.path) {
                add(e.path.clone(), bytes);
            }
        }
    }
    for entry in walk(&dir.join("materials")) {
        if entry.extension().is_some_and(|e| e == "tex") && let Ok(bytes) = std::fs::read(&entry) {
            add(entry.strip_prefix(dir).unwrap_or(&entry).display().to_string(), &bytes);
        }
    }
    out
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.flatten().flat_map(|e| {
        let p = e.path();
        // Never follow a link out of the wallpaper.
        if e.file_type().is_ok_and(|t| t.is_dir()) { walk(&p) } else if e.file_type().is_ok_and(|t| t.is_file()) { vec![p] } else { Vec::new() }
    }).collect()
}

/// The closest of `picture`'s crops to `preview`: stretched whole, and cut to the preview's
/// proportions at the start, middle and end of the free side, and a centred 1.5× zoom.
fn score(preview: &RgbImage, picture: &RgbImage) -> f32 {
    let target = thumb(preview);
    let (pw, ph) = (preview.width() as f32, preview.height() as f32);
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let aspect = pw / ph;
    let (cw, ch) = if w / h > aspect { (h * aspect, h) } else { (w, w / aspect) };
    let mut crops = vec![(0.0, 0.0, w, h)];
    for at in [0.0, 0.5, 1.0] {
        crops.push(((w - cw) * at, (h - ch) * at, cw, ch));
    }
    crops.push(((w - cw / 1.5) / 2.0, (h - ch / 1.5) / 2.0, cw / 1.5, ch / 1.5));
    crops
        .into_iter()
        .map(|(x, y, cw, ch)| {
            let cut = image::imageops::crop_imm(picture, x as u32, y as u32, (cw as u32).max(1), (ch as u32).max(1)).to_image();
            mae(&target, &thumb(&cut))
        })
        .fold(f32::MAX, f32::min)
}

/// One colour, or nearly (a mask, a blank preview): it looks like every other flat picture.
fn flat(img: &RgbImage) -> bool {
    let t = thumb(img);
    let n = (t.as_raw().len() / 3) as f32;
    (0..3).all(|c| {
        let values: Vec<f32> = t.as_raw().iter().skip(c).step_by(3).map(|&v| v as f32).collect();
        let mean = values.iter().sum::<f32>() / n;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt() < 4.0
    })
}

fn thumb(img: &RgbImage) -> RgbImage {
    image::imageops::resize(img, THUMB, THUMB, FilterType::Triangle)
}

fn mae(a: &RgbImage, b: &RgbImage) -> f32 {
    let sum: u64 = a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f32 / a.as_raw().len() as f32
}
