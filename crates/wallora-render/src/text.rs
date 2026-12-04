//! Text layers: the text is laid out and rasterised on the CPU into a white picture with coverage as
//! alpha (the layer colour tints it), plus an optional drop shadow.
//!
//! Size rule measured on real wallpapers: one point is 300/72 pixels (a 32-point Consolas "12:34" is
//! 365 × 156 pixels, exactly the box the editor saved).

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};

pub const PIXELS_PER_POINT: f32 = 300.0 / 72.0;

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
    let px = (l.points * PIXELS_PER_POINT).max(1.0);
    let sf = font.as_scaled(PxScale::from(px));
    let line_h = sf.height() + sf.line_gap();
    let lines: Vec<&str> = l.text.split('\n').collect();
    let widths: Vec<f32> = lines
        .iter()
        .map(|line| {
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
        })
        .collect();
    let block_h = line_h * lines.len() as f32;
    // The saved box fits the text the editor showed; a longer text (a clock, a date) grows it.
    let text_w = widths.iter().copied().fold(0.0, f32::max).ceil();
    let (bw, bh) = if l.fit { (text_w.max(1.0), block_h.ceil().max(1.0)) } else { (l.size[0].max(text_w), l.size[1].max(block_h.ceil())) };
    let (w, h) = ((bw + 2.0 * l.padding).ceil().max(1.0) as usize, (bh + 2.0 * l.padding).ceil().max(1.0) as usize);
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
        let shadow = blur(&cover, w, h, s.size.round().max(0.0) as usize);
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

/// Box blur, three passes (close to a Gaussian).
fn blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return src.to_vec();
    }
    let mut a = src.to_vec();
    let mut b = vec![0.0; a.len()];
    for _ in 0..3 {
        for y in 0..h {
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
                b[y * w + x] = a[y * w + x0..=y * w + x1].iter().sum::<f32>() / (x1 - x0 + 1) as f32;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
                a[y * w + x] = (y0..=y1).map(|yy| b[yy * w + x]).sum::<f32>() / (y1 - y0 + 1) as f32;
            }
        }
    }
    a
}
