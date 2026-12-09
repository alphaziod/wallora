//! Text layers: the text is laid out and rasterised on the CPU into a white picture with coverage as
//! alpha (the layer colour tints it), plus an optional drop shadow.
//!
//! Size rule measured on real wallpapers: one point is 300/72 pixels (a 32-point Consolas "12:34" is
//! 365 × 156 pixels, exactly the box the editor saved).

use ab_glyph::{Font, FontVec, GlyphId, PxScale, PxScaleFont, ScaleFont};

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

/// What the layout measures with: a glyph's identity, its advance, and the kerning between
/// two glyphs. The layout is proved against a synthetic font, so that no font file is needed.
trait Glyphs {
    type Id: Copy;
    fn glyph_of(&self, c: char) -> Self::Id;
    fn advance(&self, id: Self::Id) -> f32;
    fn kerning(&self, a: Self::Id, b: Self::Id) -> f32;
}

impl<F: Font> Glyphs for PxScaleFont<&F> {
    type Id = GlyphId;
    fn glyph_of(&self, c: char) -> GlyphId {
        ScaleFont::glyph_id(self, c)
    }
    fn advance(&self, id: GlyphId) -> f32 {
        ScaleFont::h_advance(self, id)
    }
    fn kerning(&self, a: GlyphId, b: GlyphId) -> f32 {
        ScaleFont::kern(self, a, b)
    }
}

/// Width of one line, kerning included.
fn line_width<G: Glyphs>(g: &G, line: &str) -> f32 {
    let mut w = 0.0;
    let mut prev = None;
    for c in line.chars() {
        let id = g.glyph_of(c);
        if let Some(p) = prev {
            w += g.kerning(p, id);
        }
        w += g.advance(id);
        prev = Some(id);
    }
    w
}

/// Characters that can be wrapped on their own (CJK, kana, full-width forms).
fn breaks_alone(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

/// The measurement of a line of text, done once: the advance of every character, the
/// kerning with the one before it, and the byte of every character in the line. The width of
/// any part of the line is then read in the sums, in constant time.
struct Measured<'a> {
    /// The text that is measured.
    text: &'a str,
    /// True for the characters that are spaces.
    space: Vec<bool>,
    /// The advance of every character.
    adv: Vec<f32>,
    /// The kerning between a character and the one before it; the first one has none.
    kern: Vec<f32>,
    /// The byte of every character in the text, and the length of the text at the end.
    bytes: Vec<usize>,
    /// The sums of the advances, of the kernings, and of their absolute values: the width of a
    /// range of characters is read from them.
    sum_adv: Vec<f64>,
    sum_kern: Vec<f64>,
    sum_abs_adv: Vec<f64>,
    sum_abs_kern: Vec<f64>,
}

impl<'a> Measured<'a> {
    /// The measurement of a text: the advance of every character, the kerning with the one
    /// before it, and the byte of every character in the text.
    fn new<G: Glyphs>(font: &G, text: &'a str) -> Self {
        let mut m = Measured {
            text,
            space: Vec::new(),
            adv: Vec::new(),
            kern: Vec::new(),
            bytes: vec![0],
            sum_adv: vec![0.0],
            sum_kern: vec![0.0],
            sum_abs_adv: vec![0.0],
            sum_abs_kern: vec![0.0],
        };
        let mut prev: Option<G::Id> = None;
        for (i, c) in text.char_indices() {
            let id = font.glyph_of(c);
            let adv = font.advance(id);
            let kern = match prev {
                Some(p) => font.kerning(p, id),
                None => 0.0,
            };
            m.space.push(c.is_whitespace());
            m.adv.push(adv);
            m.kern.push(kern);
            m.bytes.push(i + c.len_utf8());
            let sum = *m.sum_adv.last().unwrap();
            m.sum_adv.push(sum + f64::from(adv));
            let sum = *m.sum_kern.last().unwrap();
            m.sum_kern.push(sum + f64::from(kern));
            let sum = *m.sum_abs_adv.last().unwrap();
            m.sum_abs_adv.push(sum + f64::from(adv.abs()));
            let sum = *m.sum_abs_kern.last().unwrap();
            m.sum_abs_kern.push(sum + f64::from(kern.abs()));
            prev = Some(id);
        }
        m
    }

    /// The width of the characters from `i` to `j`: the sum of their advances and of the
    /// kernings between them, read in the sums.
    fn width(&self, i: usize, j: usize) -> f64 {
        (self.sum_adv[j] - self.sum_adv[i]) + (self.sum_kern[j] - self.sum_kern[i + 1])
    }

    /// The sum of the absolute values of the advances and the kernings of the characters from
    /// `i` to `j`: how far a width measured with a running sum can drift from its value.
    fn drift(&self, i: usize, j: usize) -> f64 {
        (self.sum_abs_adv[j] - self.sum_abs_adv[i]) + (self.sum_abs_kern[j] - self.sum_abs_kern[i + 1])
    }

    /// The width of the characters from `i` to `j`, measured with a running sum: the way
    /// the width was measured before, and the way it is measured again when the sums alone
    /// cannot decide.
    fn running_width(&self, i: usize, j: usize) -> f32 {
        let mut w = 0.0f32;
        for t in i..j {
            if t > i {
                w += self.kern[t];
            }
            w += self.adv[t];
        }
        w
    }

    /// The longest prefix of the characters that fits in `max`, at least one character: the
    /// widths are measured with a running sum, as they were.
    fn head(&self, start: usize, end: usize, max: f32) -> usize {
        let mut w = 0.0f32;
        let mut head = 1;
        for t in start..end {
            if t > start {
                w += self.kern[t];
            }
            w += self.adv[t];
            // The first character is taken whatever its width: a line is cut at one
            // character at least.
            if t > start {
                if w > max {
                    break;
                }
                head = t - start + 1;
            }
        }
        head
    }
}

/// True when the width of the characters from `start` to the last character that is not a
/// space fits in `max`. The width is read in the sums; when it is too close to the box to be
/// told apart from the width a running sum gives, it is measured again, as it was.
fn fits(m: &Measured<'_>, start: usize, last: Option<usize>, max: f32) -> bool {
    let Some(last) = last.filter(|l| *l >= start) else {
        // Nothing but spaces: the width of the line is nothing.
        return true;
    };
    let end = last + 1;
    let w = m.width(start, end);
    let box_width = f64::from(max);
    // A running sum rounds at every step, and the sums of the whole line round as well: the
    // width they give drifts from the exact one.
    let drift = 4.0 * (end - start) as f64 * f64::from(f32::EPSILON) * m.drift(start, end)
        + 1e-9 * m.drift(0, m.adv.len());
    if (w - box_width).abs() > drift + 1e-9 {
        return w <= box_width;
    }
    m.running_width(start, end) <= max
}

/// The line being laid out: the characters of the text it covers, and the width they
/// measure. The width is measured as the line grows, so a piece is not measured again with the
/// whole line, and the width of any part of it is read in the sums of the measured text.
struct Line<'a> {
    measured: &'a Measured<'a>,
    /// The first character of the line, in the measured text.
    start: usize,
    /// The character after the last one of the line.
    end: usize,
    /// The width of the line.
    width: f32,
    /// The width of the line without its trailing spaces.
    trimmed_width: f32,
    /// True when a glyph comes before the next one, for the kerning.
    prev: bool,
    /// True when the line was cut and its width is to be measured again.
    cut: bool,
}

impl<'a> Line<'a> {
    /// An empty line, starting at `start` in the text.
    fn new(measured: &'a Measured<'a>, start: usize) -> Self {
        Self { measured, start, end: start, width: 0.0, trimmed_width: 0.0, prev: false, cut: false }
    }

    /// True when the line holds nothing.
    fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// The number of characters of the line.
    fn len(&self) -> usize {
        self.end - self.start
    }

    /// The line as it is, without its trailing spaces.
    fn trimmed(&self) -> &'a str {
        let m = self.measured;
        m.text[m.bytes[self.start]..m.bytes[self.end]].trim_end()
    }

    /// The line from its start to the character `at`, spaces included.
    fn up_to(&self, at: usize) -> &'a str {
        let m = self.measured;
        &m.text[m.bytes[self.start]..m.bytes[at]]
    }

    /// Measures the characters from `s` to `e` on top of the line.
    fn append(&mut self, s: usize, e: usize) {
        let m = self.measured;
        let mut w = self.width;
        let mut prev = self.prev;
        let mut trimmed = self.trimmed_width;
        for t in s..e {
            if prev {
                w += m.kern[t];
            }
            w += m.adv[t];
            prev = true;
            if !m.space[t] {
                trimmed = w;
            }
        }
        self.width = w;
        self.trimmed_width = trimmed;
        self.prev = prev;
        self.end = e;
    }

    /// The width of the line with the characters from `s` to `e` appended, without its
    /// trailing spaces: the piece is measured on top of the line, which is not measured again
    /// from its start.
    fn width_with(&self, s: usize, e: usize) -> f32 {
        let m = self.measured;
        let mut w = self.width;
        let mut prev = self.prev;
        let mut trimmed = self.trimmed_width;
        for t in s..e {
            if prev {
                w += m.kern[t];
            }
            w += m.adv[t];
            prev = true;
            if !m.space[t] {
                trimmed = w;
            }
        }
        trimmed
    }

    /// Keeps the text from `start` to the end of the line, measured again from its own start:
    /// a line is as wide as the sum of its glyphs, and the rest of the line starts without the
    /// glyph before it.
    fn restart(&mut self, start: usize) {
        self.start = start;
        self.width = 0.0;
        self.trimmed_width = 0.0;
        self.prev = false;
        self.cut = true;
    }

    /// Measures the line from its own start, with a running sum: the way it was measured
    /// before, so that the width of the line is the same.
    fn measure_rest(&mut self) {
        let m = self.measured;
        let mut w = 0.0f32;
        let mut prev = false;
        let mut trimmed = 0.0f32;
        for t in self.start..self.end {
            if prev {
                w += m.kern[t];
            }
            w += m.adv[t];
            prev = true;
            if !m.space[t] {
                trimmed = w;
            }
        }
        self.width = w;
        self.trimmed_width = trimmed;
        self.prev = prev;
        self.cut = false;
    }
}

/// The pieces that stay together: a word with the spaces after it, or one CJK
/// character. The pieces are counted in characters: the line is measured in characters.
fn pieces(line: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    let mut last: Option<char> = None;
    let mut count = 0;
    for c in line.chars() {
        let glue = last.is_some_and(|l| l != ' ' && !breaks_alone(l)) && !breaks_alone(c);
        if glue || (c == ' ' && last.is_some()) {
            last = Some(c);
        } else {
            if last.is_some() {
                out.push((start, count));
            }
            start = count;
            last = Some(c);
        }
        count += 1;
    }
    if last.is_some() {
        out.push((start, count));
    }
    out
}

/// The text as drawn: its own lines, wrapped to `max_width`, cut to `max_rows`.
fn wrap<G: Glyphs>(font: &G, l: &Layout) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in l.text.split('\n') {
        let Some(max) = l.max_width.filter(|m| *m > 0.0) else {
            out.push(line.to_string());
            continue;
        };
        // The line is measured once: the advance of every character, the kerning with
        // the one before it, and the sums that give the width of any part of it.
        let m = Measured::new(font, line);
        // Pieces that stay together: a word with the spaces after it, or one CJK character.
        let mut cur = Line::new(&m, 0);
        for (start, end) in pieces(line) {
            // The last character of the piece that is not a space: a line is compared with
            // the box without its trailing spaces.
            let last = (start..end).rev().find(|t| !m.space[*t]);
            if cur.is_empty() || cur.width_with(start, end) <= max {
                cur.append(start, end);
                // A single piece wider than a line is cut between characters.
                while !fits(&m, cur.start, last, max) && cur.len() > 1 {
                    // The longest prefix of the line that fits in the box.
                    let head = m.head(cur.start, cur.end, max);
                    let at = cur.start + head;
                    out.push(cur.up_to(at).to_string());
                    cur.restart(at);
                }
                if cur.cut {
                    // The rest of the piece is the line now: it is measured from its start.
                    cur.measure_rest();
                }
            } else {
                out.push(cur.trimmed().to_string());
                cur = Line::new(&m, start);
                cur.append(start, end);
            }
        }
        out.push(cur.trimmed().to_string());
    }
    if let Some(rows) = l.max_rows.filter(|r| *r > 0)
        && out.len() > rows
    {
        out.truncate(rows);
        if l.ellipsis {
            ellipsize(font, out.last_mut().unwrap(), l.max_width.unwrap_or(f32::INFINITY));
        }
    }
    out
}

/// Cuts the line down to what an ellipsis fits in: the line is measured once, and then
/// shortened one glyph at a time, the ellipsis being measured with the last glyph of the line.
fn ellipsize<G: Glyphs>(font: &G, line: &mut String, max: f32) {
    let mut widths = vec![0.0f32];
    let mut ids: Vec<G::Id> = Vec::new();
    let mut prev = None;
    for c in line.chars() {
        let id = font.glyph_of(c);
        let mut w = *widths.last().unwrap();
        if let Some(p) = prev {
            w += font.kerning(p, id);
        }
        w += font.advance(id);
        widths.push(w);
        ids.push(id);
        prev = Some(id);
    }
    let ell = font.glyph_of('…');
    while let Some(&id) = ids.last() {
        let w = widths[ids.len()] + font.kerning(id, ell) + font.advance(ell);
        if w <= max {
            break;
        }
        line.pop();
        ids.pop();
        widths.pop();
    }
    line.push('…');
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

    /// A synthetic font: every glyph is as wide as its code point says, and some pairs are
    /// kerned, so the layout is measured without a font file.
    struct Synthetic;

    impl Glyphs for Synthetic {
        type Id = u32;
        fn glyph_of(&self, c: char) -> u32 {
            c as u32
        }
        fn advance(&self, id: u32) -> f32 {
            90.0 + (id % 17) as f32 * 4.5
        }
        fn kerning(&self, a: u32, b: u32) -> f32 {
            // A space is kerned with what surrounds it, so that the kerning between two
            // pieces is measured and not only the one inside a piece.
            if a == 32 || b == 32 { -25.0 } else if (a + b).is_multiple_of(7) { -12.5 } else { 0.0 }
        }
    }

    /// A synthetic font that counts the glyphs it measures.
    struct Counting {
        calls: std::cell::Cell<usize>,
    }

    impl Glyphs for Counting {
        type Id = u32;
        fn glyph_of(&self, c: char) -> u32 {
            c as u32
        }
        fn advance(&self, id: u32) -> f32 {
            self.calls.set(self.calls.get() + 1);
            90.0 + (id % 17) as f32 * 4.5
        }
        fn kerning(&self, a: u32, b: u32) -> f32 {
            self.calls.set(self.calls.get() + 1);
            if a == 32 || b == 32 { -25.0 } else if (a + b).is_multiple_of(7) { -12.5 } else { 0.0 }
        }
    }

    fn layout(text: &str, max_width: Option<f32>, max_rows: Option<usize>, ellipsis: bool) -> Layout<'_> {
        Layout {
            text,
            points: 12.0,
            size: [0.0, 0.0],
            padding: 0.0,
            halign: Align::Start,
            valign: Align::Start,
            shadow: None,
            fit: false,
            max_width,
            max_rows,
            ellipsis,
        }
    }

    /// The layout as it was before the widths were measured as the line grows: the reference
    /// the new layout is proved against.
    fn wrap_before<G: Glyphs>(font: &G, l: &Layout) -> Vec<String> {
        fn width<G: Glyphs>(g: &G, line: &str) -> f32 {
            let mut w = 0.0;
            let mut prev = None;
            for c in line.chars() {
                let id = g.glyph_of(c);
                if let Some(p) = prev {
                    w += g.kerning(p, id);
                }
                w += g.advance(id);
                prev = Some(id);
            }
            w
        }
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
                if cur.is_empty() || width(font, next.trim_end()) <= max {
                    cur = next;
                    // A single piece wider than a line is cut between characters.
                    while width(font, cur.trim_end()) > max && cur.chars().count() > 1 {
                        let mut head = String::new();
                        for c in cur.chars() {
                            if !head.is_empty() && width(font, &format!("{head}{c}")) > max {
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
                while !last.is_empty() && width(font, &format!("{last}…")) > max {
                    last.pop();
                }
                last.push('…');
            }
        }
        out
    }

    /// The texts to lay out: latin words with spaces, a word longer than a line, CJK, spaces
    /// at the end of a line, and boxes that are very wide or very narrow.
    fn cases() -> Vec<(String, Option<f32>, Option<usize>, bool)> {
        let long = "the quick brown fox jumps over the lazy dog ".repeat(20);
        let cjk = "日本語のテキストは空白がないので折り返します".to_string();
        vec![
            (String::new(), Some(400.0), None, false),
            ("hello world".into(), Some(1.0), None, false),
            ("hello world".into(), Some(400.0), None, false),
            ("hello world".into(), Some(800.0), None, false),
            ("hello world".into(), Some(1000.0), None, false),
            ("hello world".into(), Some(1200.0), None, false),
            ("hello world".into(), Some(2000.0), None, false),
            ("hello world".into(), Some(1.0e9), None, false),
            ("supercalifragilisticexpialidocious".into(), Some(300.0), None, false),
            ("supercalifragilisticexpialidocious".into(), Some(400.0), None, false),
            ("supercalifragilisticexpialidocious".into(), Some(2000.0), None, false),
            (cjk.clone(), Some(200.0), None, false),
            (cjk.clone(), Some(400.0), None, false),
            (cjk.clone(), Some(1200.0), None, false),
            ("trailing spaces   ".into(), Some(300.0), None, false),
            ("trailing spaces   ".into(), Some(400.0), None, false),
            ("trailing spaces   ".into(), Some(1000.0), None, false),
            ("   leading spaces".into(), Some(400.0), None, false),
            ("one\ntwo\nthree".into(), Some(400.0), None, false),
            ("\n\n".into(), Some(400.0), None, false),
            (long.clone(), Some(400.0), None, false),
            (long.clone(), Some(1200.0), None, false),
            (long.clone(), Some(400.0), Some(3), false),
            (long.clone(), Some(400.0), Some(3), true),
            (long.clone(), Some(1200.0), Some(3), true),
            (long.clone(), Some(400.0), Some(1), true),
            (long.clone(), Some(1.0e9), None, false),
            ("word ".into(), Some(200.0), Some(9), true),
        ]
    }

    #[test]
    fn the_lines_are_the_same_as_before_the_widths_were_measured_as_the_line_grows() {
        let font = Synthetic;
        for (text, max_width, max_rows, ellipsis) in cases() {
            let l = layout(&text, max_width, max_rows, ellipsis);
            assert_eq!(wrap(&font, &l), wrap_before(&font, &l), "{text:?}");
        }
    }

    /// The same, with a real font: the advances and the kerning the wallpapers are laid out
    /// with are the ones of a font file.
    #[test]
    fn the_lines_are_the_same_as_before_with_a_real_font() {
        let Some(font) = load_font(None, "sans") else {
            eprintln!("no system font, skipped");
            return;
        };
        let sf = font.as_scaled(PxScale::from(64.0));
        for (text, max_width, max_rows, ellipsis) in cases() {
            let l = layout(&text, max_width, max_rows, ellipsis);
            assert_eq!(wrap(&sf, &l), wrap_before(&sf, &l), "{text:?}");
        }
    }

    /// A wallpaper can ask for a line of a hundred thousand characters: the widths must not be
    /// measured again for every piece, or the reader freezes on it.
    #[test]
    fn a_long_line_is_measured_a_few_times_over() {
        let font = Counting { calls: std::cell::Cell::new(0) };
        let text = "the quick brown fox ".repeat(1000);
        let l = layout(&text, Some(1.0e9), None, false);
        font.calls.set(0);
        let lines = wrap(&font, &l);
        assert_eq!(lines.len(), 1);
        let chars = text.chars().count();
        assert!(font.calls.get() < 20 * chars, "{} measures for {} characters", font.calls.get(), chars);
    }

    /// The ellipsis cuts the last line, which is measured again for every character it drops.
    #[test]
    fn the_ellipsis_measures_the_line_it_cuts_once() {
        let font = Counting { calls: std::cell::Cell::new(0) };
        let text = format!("a {} b", "x".repeat(4000));
        let l = layout(&text, Some(400.0), Some(2), true);
        font.calls.set(0);
        let lines = wrap(&font, &l);
        assert!(lines.last().unwrap().ends_with('…'));
        let chars = text.chars().count();
        assert!(font.calls.get() < 20 * chars, "{} measures for {} characters", font.calls.get(), chars);
    }

    /// A wallpaper can ask for a word of a hundred thousand characters: the word is cut
    /// between characters, and it is not measured again for every line it is cut into.
    #[test]
    fn a_giant_word_is_measured_a_few_times_over() {
        let font = Counting { calls: std::cell::Cell::new(0) };
        let text = "x".repeat(100_000);
        let l = layout(&text, Some(300.0), None, false);
        font.calls.set(0);
        let lines = wrap(&font, &l);
        // Three characters to a line: the word is cut into lines of three.
        assert_eq!(lines.len(), 33_334);
        let chars = text.chars().count();
        assert!(font.calls.get() < 20 * chars, "{} measures for {} characters", font.calls.get(), chars);
    }

    /// The giant word is cut the way it was cut before: the same lines, the same spaces.
    #[test]
    fn a_giant_word_is_cut_as_it_was() {
        let font = Synthetic;
        let text = "x".repeat(5000);
        let l = layout(&text, Some(300.0), None, false);
        assert_eq!(wrap(&font, &l), wrap_before(&font, &l));
    }

    /// The same, with a real font: the advances and the kerning the wallpapers are laid out
    /// with are the ones of a font file.
    #[test]
    fn a_giant_word_is_cut_as_it_was_with_a_real_font() {
        let Some(font) = load_font(None, "sans") else {
            eprintln!("no system font, skipped");
            return;
        };
        let sf = font.as_scaled(PxScale::from(64.0));
        let text = "x".repeat(5000);
        let l = layout(&text, Some(300.0), None, false);
        assert_eq!(wrap(&sf, &l), wrap_before(&sf, &l));
    }

    /// The layout is the one of before, on texts and boxes that are not written out.
    #[test]
    fn the_lines_are_the_same_on_many_texts() {
        let mut seed = 0x5eed_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };
        let alphabet = ['a', 'b', 'c', 'x', ' ', ' ', 'Z', '日', '本', '語', '\t', '.'];
        let font = Synthetic;
        for _ in 0..500 {
            let len = (next() % 40) as usize + 1;
            let text: String = (0..len).map(|_| alphabet[(next() as usize) % alphabet.len()]).collect();
            let max = [1.0f32, 7.5, 50.0, 123.25, 200.0, 300.0, 512.75, 1000.0][(next() as usize) % 8];
            let l = layout(&text, Some(max), None, false);
            assert_eq!(wrap(&font, &l), wrap_before(&font, &l), "{text:?} at {max}");
        }
    }

    /// The same, with a real font.
    #[test]
    fn the_lines_are_the_same_on_many_texts_with_a_real_font() {
        let Some(font) = load_font(None, "sans") else {
            eprintln!("no system font, skipped");
            return;
        };
        let sf = font.as_scaled(PxScale::from(64.0));
        let mut seed = 0xf00d_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };
        let alphabet = ['a', 'b', 'c', 'x', ' ', ' ', 'Z', '日', '本', '語', '\t', '.'];
        for _ in 0..500 {
            let len = (next() % 40) as usize + 1;
            let text: String = (0..len).map(|_| alphabet[(next() as usize) % alphabet.len()]).collect();
            let max = [1.0f32, 7.5, 50.0, 123.25, 200.0, 300.0, 512.75, 1000.0][(next() as usize) % 8];
            let l = layout(&text, Some(max), None, false);
            assert_eq!(wrap(&sf, &l), wrap_before(&sf, &l), "{text:?} at {max}");
        }
    }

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
