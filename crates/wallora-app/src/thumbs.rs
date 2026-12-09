//! The library's previews, shrunk once and kept on disk.
//!
//! Measured on a library of 93 wallpapers: their previews weigh 61 MB, 52 of them are wider
//! than 800 pixels, and the 29 animated ones hold 1 590 frames — every one decoded at each start
//! to show the middle one. A card is 228×128. Each preview is now decoded once, shrunk to at
//! most `MAX_SIDE` pixels (enough for the details panel too), and saved in
//! `$XDG_CACHE_HOME/wallora/thumbs`; the next starts read that small file.

use image::{AnimationDecoder, RgbaImage};
use std::path::{Path, PathBuf};

/// Longest side of a kept preview: the details panel shows it about 460 pixels wide, twice that
/// on a scaled screen is not needed for a picture this small.
pub const MAX_SIDE: u32 = 640;

/// Where the shrunk copy of `preview` is kept (without its extension: `.jpg`, or `.png` for a
/// picture with see-through parts): named after its path, size and change time, so a changed
/// preview is shrunk again.
pub fn cached_path(folder: &Path, preview: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(preview).ok()?;
    let changed = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in preview.as_os_str().as_encoded_bytes() {
        hash = (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    Some(folder.join(format!("{hash:016x}-{}-{changed}", meta.len())))
}

pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("wallora/thumbs"))
}

/// The preview's picture: the middle frame of an animated one (many start with a fade from
/// black), the picture itself otherwise.
pub fn decode(preview: &Path) -> Option<RgbaImage> {
    if preview.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) {
        let file = std::io::BufReader::new(std::fs::File::open(preview).ok()?);
        let frames = image::codecs::gif::GifDecoder::new(file).ok()?.into_frames().collect_frames().ok()?;
        let middle = frames.len() / 2;
        return frames.into_iter().nth(middle).map(image::Frame::into_buffer);
    }
    Some(image::open(preview).ok()?.into_rgba8())
}

/// At most `MAX_SIDE` pixels on its longest side, proportions kept.
pub fn shrink(picture: RgbaImage) -> RgbaImage {
    let (w, h) = picture.dimensions();
    if w.max(h) <= MAX_SIDE {
        return picture;
    }
    let (sw, sh) = if w >= h { (MAX_SIDE, (MAX_SIDE * h / w).max(1)) } else { ((MAX_SIDE * w / h).max(1), MAX_SIDE) };
    image::imageops::resize(&picture, sw, sh, image::imageops::FilterType::Triangle)
}

/// Shrunk until it just covers `w`×`h` (a card shows it cropped to its own shape), proportions
/// kept; a smaller picture is kept as it is.
pub fn covering(picture: RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (pw, ph) = picture.dimensions();
    let k = (w as f32 / pw as f32).max(h as f32 / ph as f32);
    if k >= 1.0 {
        return picture;
    }
    let (sw, sh) = (((pw as f32 * k).round() as u32).max(w), ((ph as f32 * k).round() as u32).max(h));
    image::imageops::resize(&picture, sw, sh, image::imageops::FilterType::Triangle)
}

/// The shrunk preview: from the disk when it was made before, else made now and kept.
pub fn load(preview: &Path) -> Option<RgbaImage> {
    let folder = folder()?;
    let cached = cached_path(&folder, preview)?;
    for ext in ["jpg", "png"] {
        if let Some(picture) = image::open(cached.with_extension(ext)).ok().map(image::DynamicImage::into_rgba8) {
            return Some(picture);
        }
    }
    let picture = shrink(decode(preview)?);
    // Kept for the next start; a cache that cannot be written only costs the next decode. JPEG
    // (small, quick to read) unless the picture has see-through parts.
    if std::fs::create_dir_all(&folder).is_ok() {
        let part = cached.with_extension("part");
        let see_through = picture.pixels().any(|p| p[3] < 255);
        let written = if see_through {
            picture.save_with_format(&part, image::ImageFormat::Png).is_ok()
        } else {
            let rgb = image::DynamicImage::ImageRgba8(picture.clone()).into_rgb8();
            std::fs::File::create(&part).ok().is_some_and(|f| rgb.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), 90)).is_ok())
        };
        if written {
            let _ = std::fs::rename(&part, cached.with_extension(if see_through { "png" } else { "jpg" }));
        } else {
            let _ = std::fs::remove_file(&part);
        }
    }
    Some(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_preview_is_shrunk_with_its_proportions() {
        let small = shrink(RgbaImage::new(1920, 1080));
        assert_eq!(small.dimensions(), (640, 360));
        let tall = shrink(RgbaImage::new(1000, 2000));
        assert_eq!(tall.dimensions(), (320, 640));
        assert_eq!(shrink(RgbaImage::new(500, 300)).dimensions(), (500, 300), "a small one is kept as it is");
    }

    #[test]
    fn a_card_keeps_only_what_covers_it() {
        assert_eq!(covering(RgbaImage::new(640, 360), 456, 256).dimensions(), (456, 257), "rounded up: it still covers the card");
        assert_eq!(covering(RgbaImage::new(512, 512), 456, 256).dimensions(), (456, 456), "a square one still covers the card's width");
        assert_eq!(covering(RgbaImage::new(300, 200), 456, 256).dimensions(), (300, 200), "a small one is kept");
    }

    #[test]
    fn the_kept_copy_changes_with_the_preview() {
        let dir = std::env::temp_dir().join(format!("wallora-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let preview = dir.join("preview.png");
        std::fs::write(&preview, b"one").unwrap();
        let first = cached_path(&dir, &preview).unwrap();
        std::fs::write(&preview, b"three").unwrap();
        let second = cached_path(&dir, &preview).unwrap();
        assert_ne!(first, second, "a changed preview is shrunk again");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod bench {
    /// Measures the library's previews: `WALLORA_THUMBS_BENCH=<folder of wallpapers>`.
    #[test]
    #[ignore]
    fn previews_with_and_without_the_kept_copies() {
        let Some(root) = std::env::var_os("WALLORA_THUMBS_BENCH") else { return };
        let previews: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .filter_map(|e| {
                let dir = e.ok()?.path();
                let p: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("project.json")).ok()?).ok()?;
                Some(dir.join(p["preview"].as_str()?))
            })
            .filter(|p| p.exists())
            .collect();
        let t = std::time::Instant::now();
        let full: usize = previews.iter().filter_map(|p| super::decode(p)).map(|i| i.len()).sum();
        let decode = t.elapsed();
        let t = std::time::Instant::now();
        let first: usize = previews.iter().filter_map(|p| super::load(p)).map(|i| i.len()).sum();
        let making = t.elapsed();
        let t = std::time::Instant::now();
        let kept: usize = previews.iter().filter_map(|p| super::load(p)).map(|i| i.len()).sum();
        let reading = t.elapsed();
        println!("{} previews: decoded {decode:?} ({} MB of pixels), first start {making:?}, next starts {reading:?} ({} MB of pixels, {} MB first)", previews.len(), full / 1_000_000, kept / 1_000_000, first / 1_000_000);
    }
}
