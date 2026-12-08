//! Text layers: the text is laid out and rasterised on the CPU into a white picture with coverage as
//! alpha (the layer colour tints it), plus an optional drop shadow.
//!
//! Size rule measured on real wallpapers: one point is 300/72 pixels (a 32-point Consolas "12:34" is
//! 365 × 156 pixels, exactly the box the editor saved).

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};

pub const PIXELS_PER_POINT: f32 = 300.0 / 72.0;

/// The largest font, in pixels: past it a glyph's outline is walked over an unbounded area.
const MAX_TEXT_PX: f32 = 8192.0;
/// The largest picture a text layer is drawn into, per side and in all. A pointsize or a size
/// read from a wallpaper is not trusted: at 500 000 pixels a side the coverage alone asks for a
/// terabyte, which the player then pages in.
const MAX_TEXT_SIDE: usize = 8192;
const MAX_TEXT_PIXELS: usize = 4096 * 4096;
/// The largest blur radius of a shadow: past the picture's own size it changes nothing.
const MAX_BLUR_RADIUS: usize = 4096;

/// The font size in pixels for `points`, never under 1 nor past `MAX_TEXT_PX`. Not `clamp`:
/// that keeps a NaN pointsize as NaN, where a font of no size at all is asked for.
#[allow(clippy::manual_clamp)]
fn font_px(points: f32) -> f32 {
    (points * PIXELS_PER_POINT).max(1.0).min(MAX_TEXT_PX)
}

/// The picture's size in pixels for a box of `bw` x `bh` and its padding, kept within what a
/// text layer can need; the text that no longer fits is cut, as text outside a box is.
fn raster_size(bw: f32, bh: f32, padding: f32) -> (usize, usize) {
    let side = |v: f32| (v + 2.0 * padding).ceil().max(1.0) as usize;
    let (mut w, mut h) = (side(bw).min(MAX_TEXT_SIDE), side(bh).min(MAX_TEXT_SIDE));
    if w * h > MAX_TEXT_PIXELS {
        let k = (MAX_TEXT_PIXELS as f32 / (w as f32 * h as f32)).sqrt();
        w = ((w as f32 * k) as usize).max(1);
        h = ((h as f32 * k) as usize).max(1);
    }
    (w, h)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Align {
    Start,
    Center,
    End,
}

impl Align {
    pub fn horizontal(s: &str) -> Self {
        match s {
            "left" => Self::Start,
            "right" => Self::End,
            _ => Self::Center,
        }
    }
    pub fn vertical(s: &str) -> Self {
        match s {
            "top" => Self::Start,
            "bottom" => Self::End,
            _ => Self::Center,
        }
    }
    /// Where the box's centre sits from the origin, for a box `len` long anchored by this
    /// alignment (start: the box begins at the origin).
    pub fn anchor(self, len: f32) -> f32 {
        match self {
            Self::Start => len / 2.0,
            Self::Center => 0.0,
            Self::End => -len / 2.0,
        }
    }
    fn offset(self, room: f32) -> f32 {
        match self {
            Self::Start => 0.0,
            Self::Center => room / 2.0,
            Self::End => room,
        }
    }
}

pub struct Shadow {
    pub color: [f32; 3],
    pub offset: [f32; 2],
    pub opacity: f32,
    /// Blur radius in pixels.
    pub size: f32,
}

pub struct Layout<'a> {
    pub text: &'a str,
    pub points: f32,
    /// Box the text sits in (the object's `size`), in pixels.
    pub size: [f32; 2],
    /// Room left around the box for the shadow and effects.
    pub padding: f32,
    pub halign: Align,
    pub valign: Align,
    pub shadow: Option<Shadow>,
    /// `limitwidth` off: the box is the text itself (the saved `size` is only what the editor
    /// last measured), and the alignment says where the text sits against the origin.
    pub fit: bool,
    /// `limitwidth` on: lines wider than `maxwidth` pixels wrap (between words, or between
    /// characters for scripts written without spaces and for a word longer than a line).
    pub max_width: Option<f32>,
    /// `limitrows` on: at most `maxrows` lines, the last one ending in "…" with `limituseellipsis`.
    pub max_rows: Option<usize>,
    pub ellipsis: bool,
}

/// Width of one line, kerning included.
fn line_width<F: Font>(sf: &ab_glyph::PxScaleFont<&F>, line: &str) -> f32 {
    let mut w = 0.0;
    let mut prev = None;
    for c in line.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Characters that can be wrapped on their own (CJK, kana, full-width forms).
fn breaks_alone(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

/// The text as drawn: its own lines, wrapped to `max_width`, cut to `max_rows`.
fn wrap<F: Font>(sf: &ab_glyph::PxScaleFont<&F>, l: &Layout) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in l.text.split('\n') {
        let Some(max) = l.max_width.filter(|m| *m > 0.0) else {
            out.push(line.to_string());
            continue;
        };
        // Pieces that stay together: a word with the spaces after it, or one CJK character.
        let mut pieces: Vec<String> = Vec::new();
        for c in line.chars() {
            let glue = pieces.last().is_some_and(|p| !p.ends_with(' ') && !p.chars().last().is_some_and(breaks_alone) && !breaks_alone(c));
            if glue || (c == ' ' && !pieces.is_empty()) {
                pieces.last_mut().unwrap().push(c);
            } else {
                pieces.push(c.to_string());
            }
        }
        let mut cur = String::new();
        for piece in pieces {
            let next = format!("{cur}{piece}");
            if cur.is_empty() || line_width(sf, next.trim_end()) <= max {
                cur = next;
                // A single piece wider than a line is cut between characters.
                while line_width(sf, cur.trim_end()) > max && cur.chars().count() > 1 {
                    let mut head = String::new();
                    for c in cur.chars() {
                        if !head.is_empty() && line_width(sf, &format!("{head}{c}")) > max {
                            break;
                        }
                        head.push(c);
                    }
                    cur = cur[head.len()..].to_string();
                    out.push(head);
                }
            } else {
                out.push(cur.trim_end().to_string());
                cur = piece;
            }
        }
        out.push(cur.trim_end().to_string());
    }
    if let Some(rows) = l.max_rows.filter(|r| *r > 0)
        && out.len() > rows
    {
        out.truncate(rows);
        if l.ellipsis {
            let last = out.last_mut().unwrap();
            let max = l.max_width.unwrap_or(f32::INFINITY);
            while !last.is_empty() && line_width(sf, &format!("{last}…")) > max {
                last.pop();
            }
            last.push('…');
        }
    }
    out
}

/// A font file: from the wallpaper, or `systemfont_<name>` through fontconfig.
pub fn load_font(bytes: Option<Vec<u8>>, name: &str) -> Option<FontVec> {
    if let Some(b) = bytes {
        return FontVec::try_from_vec(b).ok();
    }
    let family = name.strip_prefix("systemfont_").unwrap_or(name);
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", family]).output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    FontVec::try_from_vec(std::fs::read(path.trim()).ok()?).ok()
}

/// RGBA picture of `(size + 2 × padding)` pixels: white text, coverage in alpha.
pub fn render(font: &FontVec, l: &Layout) -> (u32, u32, Vec<u8>) {
    let px = font_px(l.points);
    let sf = font.as_scaled(PxScale::from(px));
    let line_h = sf.height() + sf.line_gap();
    let lines = wrap(&sf, l);
    let widths: Vec<f32> = lines.iter().map(|line| line_width(&sf, line)).collect();
    let block_h = line_h * lines.len() as f32;
    // The saved box fits the text the editor showed; a longer text (a clock, a date) grows it.
    let text_w = widths.iter().copied().fold(0.0, f32::max).ceil();
    let (bw, bh) = if l.fit { (text_w.max(1.0), block_h.ceil().max(1.0)) } else { (l.size[0].max(text_w), l.size[1].max(block_h.ceil())) };
    let (w, h) = raster_size(bw, bh, l.padding);
    let mut cover = vec![0.0f32; w * h];
    let top = l.padding + l.valign.offset(bh - block_h);
    for (i, line) in lines.iter().enumerate() {
        let mut x = l.padding + l.halign.offset(bw - widths[i]);
        let baseline = top + line_h * i as f32 + sf.ascent();
        let mut prev = None;
        for c in line.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(px, ab_glyph::point(x, baseline));
            x += sf.h_advance(id);
            prev = Some(id);
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, v| {
                    let (px_x, px_y) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
                    if px_x >= 0 && px_y >= 0 && (px_x as usize) < w && (px_y as usize) < h {
                        let c = &mut cover[px_y as usize * w + px_x as usize];
                        *c = (*c + v).min(1.0);
                    }
                });
            }
        }
    }
    let mut rgba = vec![0u8; w * h * 4];
    if let Some(s) = &l.shadow {
        let shadow = blur(&cover, w, h, blur_radius(s.size));
        let (dx, dy) = (s.offset[0].round() as i64, s.offset[1].round() as i64);
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = (x as i64 - dx, y as i64 - dy);
                let a = if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h { shadow[sy as usize * w + sx as usize] * s.opacity } else { 0.0 };
                let t = cover[y * w + x];
                // Text over shadow.
                let out_a = t + a * (1.0 - t);
                let rgb = if out_a > 0.0 { s.color.map(|c| (c * a * (1.0 - t) + t) / out_a) } else { [0.0; 3] };
                let p = &mut rgba[(y * w + x) * 4..][..4];
                p.copy_from_slice(&[(rgb[0] * 255.0) as u8, (rgb[1] * 255.0) as u8, (rgb[2] * 255.0) as u8, (out_a * 255.0) as u8]);
            }
        }
    } else {
        for (p, c) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(&cover) {
            p.copy_from_slice(&[255, 255, 255, (c * 255.0) as u8]);
        }
    }
    (w as u32, h as u32, rgba)
}

/// The blur radius of a shadow, kept within what a picture can hold: a radius read from a
/// wallpaper (1e30 as usize is usize::MAX) would overflow the window bounds.
fn blur_radius(size: f32) -> usize {
    (size.round().max(0.0) as usize).min(MAX_BLUR_RADIUS)
}

/// Box blur, three passes (close to a Gaussian). Each pass walks a running sum along its rows,
/// then along its columns: what a pass costs no longer depends on the radius, which a wallpaper
/// could set to anything.
fn blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut a = src.to_vec();
    let mut b = vec![0.0; a.len()];
    for _ in 0..3 {
        for y in 0..h {
            let row = &a[y * w..(y + 1) * w];
            let mut sum: f32 = row[..=r.min(w - 1)].iter().sum();
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
                b[y * w + x] = sum / (x1 - x0 + 1) as f32;
                // The next window: one pixel further on both sides, where there is one.
                if x >= r {
                    sum -= row[x - r];
                }
                if x1 + 1 < w {
                    sum += row[x1 + 1];
                }
            }
        }
        for x in 0..w {
            let mut sum: f32 = (0..=r.min(h - 1)).map(|yy| b[yy * w + x]).sum();
            for y in 0..h {
                let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
                a[y * w + x] = sum / (y1 - y0 + 1) as f32;
                if y >= r {
                    sum -= b[(y - r) * w + x];
                }
                if y1 + 1 < h {
                    sum += b[(y1 + 1) * w + x];
                }
            }
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostile_text_size_stays_a_picture() {
        // 1e30 as usize is usize::MAX: a 500 000 px box asks for a terabyte of coverage, then
        // fills it pixel by pixel.
        assert_eq!(raster_size(1e30, 1e30, 0.0), (4096, 4096));
        assert_eq!(raster_size(f32::INFINITY, 1.0, 0.0), (8192, 1));
        assert_eq!(raster_size(f32::NAN, f32::NAN, 0.0), (1, 1));
        assert_eq!(raster_size(10.4, 10.6, 0.0), (11, 11));
        assert_eq!(raster_size(100.0, 50.0, 2.0), (104, 54));
        // And the font itself: at 300 points a glyph is walked over an unbounded area.
        assert_eq!(font_px(1e30), MAX_TEXT_PX);
        assert_eq!(font_px(f32::NAN), 1.0);
        assert_eq!(font_px(0.0), 1.0);
        assert!((font_px(72.0) - 300.0).abs() < 0.01);
        // A shadow's radius stays inside what a picture can hold.
        assert_eq!(blur_radius(1e30), MAX_BLUR_RADIUS);
        assert_eq!(blur_radius(f32::NAN), 0);
        assert_eq!(blur_radius(-4.0), 0);
        assert_eq!(blur_radius(3.4), 3);
    }

    #[test]
    fn a_running_sum_blur_is_the_box_blur() {
        let (w, h) = (17, 9);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 7) % 13) as f32).collect();
        for r in [1usize, 2, 5, 40] {
            let got = blur(&src, w, h, r);
            // The plain mean of each window, three passes.
            let mut want = src.clone();
            let mut b = vec![0.0; w * h];
            for _ in 0..3 {
                for y in 0..h {
                    for x in 0..w {
                        let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
                        b[y * w + x] = want[y * w + x0..=y * w + x1].iter().sum::<f32>() / (x1 - x0 + 1) as f32;
                    }
                }
                for y in 0..h {
                    for x in 0..w {
                        let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
                        want[y * w + x] = (y0..=y1).map(|yy| b[yy * w + x]).sum::<f32>() / (y1 - y0 + 1) as f32;
                    }
                }
            }
            for (i, (g, e)) in got.iter().zip(&want).enumerate() {
                assert!((g - e).abs() < 1e-3, "r={r} i={i}: {g} against {e}");
            }
        }
        // A radius of zero, or nothing to blur, gives the picture back.
        assert_eq!(blur(&src, w, h, 0), src);
        assert_eq!(blur(&[], 0, 0, 3), Vec::<f32>::new());
    }
}
