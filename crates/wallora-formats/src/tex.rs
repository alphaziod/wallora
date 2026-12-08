//! `.tex` textures (`TEXV0005` / `TEXI0001` / `TEXB0001..4`, optional `TEXS0002..3` animation).

use crate::reader::Reader;
use crate::{Error, Result};
use std::borrow::Cow;

/// Header flag bits whose meaning is known.
pub mod flags {
    /// Sampled without interpolation (nearest pixel).
    pub const NO_INTERPOLATION: u32 = 0x1;
    /// Edges clamped rather than repeated when sampled.
    pub const CLAMP_UVS: u32 = 0x2;
    /// Sprite-sheet animation: a `TEXS` block follows the images.
    pub const ANIMATED: u32 = 0x4;
    /// The first mip level holds a complete MP4 file.
    pub const VIDEO: u32 = 0x20;
    /// 3D texture (colour LUT): extra depth fields in the header and in each mip.
    pub const VOLUME: u32 = 0x40;
}

/// Decoded bytes a whole texture may claim. The largest texture of the reference corpus (a
/// 7 680 pixel mip with its mips) decodes to 180 MiB, so this budget stays generous enough
/// never to refuse a legitimate texture, while a hostile one cannot make the reader allocate
/// more than half a gigabyte.
const DECODED_BUDGET: u64 = 512 << 20;

/// LZ4's block format reaches at most 254× its input, so the ceiling the decoder applies is
/// 256× plus a small constant.
const LZ4_MAX_RATIO: u64 = 256;
const LZ4_SLACK: u64 = 1 << 16;

/// Pixel layout of the raw (non-FreeImage) data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
    /// BC3/DXT5 (code 4, confirmed by decoding).
    Bc3,
    /// BC2/DXT3 (code 6, not seen yet).
    Bc2,
    /// BC1/DXT1 (code 7, confirmed by decoding).
    Bc1,
    /// BC7 (code 12, confirmed by decoding).
    Bc7,
    Rg8,
    R8,
    /// Code seen in real wallpapers, meaning not identified yet.
    Unknown(u32),
}

impl PixelFormat {
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Rgba8,
            4 => Self::Bc3,
            6 => Self::Bc2,
            7 => Self::Bc1,
            8 => Self::Rg8,
            9 => Self::R8,
            12 => Self::Bc7,
            other => Self::Unknown(other),
        }
    }

    /// The engine's code (also the value of the shaders' `TEXnFORMAT` combos).
    pub fn code(self) -> u32 {
        match self {
            Self::Rgba8 => 0,
            Self::Bc3 => 4,
            Self::Bc2 => 6,
            Self::Bc1 => 7,
            Self::Rg8 => 8,
            Self::R8 => 9,
            Self::Bc7 => 12,
            Self::Unknown(c) => c,
        }
    }
}

/// How the mip data are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// Raw pixels in `PixelFormat`.
    Raw,
    /// A complete image file decoded by FreeImage in the original engine (13 = PNG, 2 = JPEG?).
    FreeImage(i32),
}

#[derive(Debug, Clone)]
pub struct Mip<'a> {
    pub width: u32,
    pub height: u32,
    pub depth: Option<u32>,
    lz4: bool,
    decompressed_size: u32,
    raw: &'a [u8],
}

/// Block decoder used for a pixel format, `None` for uncompressed formats.
type BlockDecoder = fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;

fn block_decoder(format: PixelFormat) -> Option<BlockDecoder> {
    match format {
        PixelFormat::Bc1 => Some(texture2ddecoder::decode_bc1),
        PixelFormat::Bc2 => Some(texture2ddecoder::decode_bc2),
        PixelFormat::Bc3 => Some(texture2ddecoder::decode_bc3),
        PixelFormat::Bc7 => Some(texture2ddecoder::decode_bc7),
        _ => None,
    }
}

impl<'a> Mip<'a> {
    /// Pixels as RGBA8 (raw formats only; FreeImage images and videos are decoded elsewhere).
    pub fn rgba(&self, format: PixelFormat) -> Result<Vec<u8>> {
        // A mip without a width or a height decodes to nothing and divides by zero in the
        // animation frames: it is refused before any buffer is allocated.
        ensure(self.width > 0 && self.height > 0, "mip without a width or a height")?;
        let data = self.data()?;
        let (w, h) = (self.width as usize, self.height as usize);
        // Width, height and depth come from the file: saturating arithmetic keeps an absurd
        // declaration on the "too short" error path instead of wrapping into a wrong slice or
        // an output allocation the input cannot justify.
        let px = (w as u64).saturating_mul(h as u64).saturating_mul(self.depth.unwrap_or(1) as u64);
        let need = |n: u64| {
            if (data.len() as u64) < n {
                Err(Error::Invalid(format!("mip data too short: {} < {n}", data.len())))
            } else {
                Ok(())
            }
        };
        match format {
            PixelFormat::Rgba8 => {
                need(px.saturating_mul(4))?;
                Ok(data[..px as usize * 4].to_vec())
            }
            PixelFormat::Rg8 => {
                need(px.saturating_mul(2))?;
                Ok(data[..px as usize * 2].as_chunks::<2>().0.iter().flat_map(|&[r, g]| [r, g, 0, 255]).collect())
            }
            PixelFormat::R8 => {
                need(px)?;
                Ok(data[..px as usize].iter().flat_map(|&r| [r, r, r, 255]).collect())
            }
            f => {
                let decode = block_decoder(f).ok_or_else(|| Error::Unsupported { what: "pixel format", value: format!("{f:?}") })?;
                // One block of 4×4 pixels is 8 bytes (BC1) or 16: check the compressed data can
                // hold that many blocks before allocating the full-size output.
                let blocks = (w.div_ceil(4) as u64).saturating_mul(h.div_ceil(4) as u64);
                let block_bytes: u64 = if matches!(f, PixelFormat::Bc1) { 8 } else { 16 };
                need(blocks.saturating_mul(block_bytes))?;
                let mut out = vec![0u32; w * h];
                decode(&data, w, h, &mut out).map_err(|e| Error::Invalid(e.to_string()))?;
                // The decoder writes BGRA words.
                Ok(out.iter().flat_map(|p| { let [b, g, r, a] = p.to_le_bytes(); [r, g, b, a] }).collect())
            }
        }
    }

    pub fn is_compressed(&self) -> bool {
        self.lz4
    }

    /// The bytes the compressed input can plausibly hold.
    fn plausible_size(&self) -> u64 {
        (self.raw.len() as u64).saturating_mul(LZ4_MAX_RATIO).saturating_add(LZ4_SLACK)
    }

    /// The bytes the decoding of this mip takes: the data it decompresses (capped by what its
    /// compressed input can plausibly hold, the ceiling the decoder itself applies), the RGBA
    /// output and, for the block formats, the word buffer filled before that output is built.
    fn decoded_bytes(&self, format: PixelFormat) -> u64 {
        let px = (self.width as u64)
            .saturating_mul(self.height as u64)
            .saturating_mul(self.depth.unwrap_or(1) as u64);
        let output = px.saturating_mul(4);
        let blocks = if block_decoder(format).is_some() { output } else { 0 };
        let data = if self.lz4 { (self.decompressed_size as u64).min(self.plausible_size()) } else { 0 };
        data.saturating_add(output).saturating_add(blocks)
    }

    /// Mip bytes, LZ4-decompressed when needed.
    pub fn data(&self) -> Result<Cow<'a, [u8]>> {
        if self.lz4 {
            // The declared size drives the decoder's reservation: refuse one the compressed
            // input cannot plausibly produce (the ceiling the constants above name).
            let declared = self.decompressed_size as usize;
            if declared as u64 > self.plausible_size() {
                return Err(Error::Invalid(format!(
                    "declared mip size {declared} is implausible for {} compressed bytes",
                    self.raw.len()
                )));
            }
            Ok(Cow::Owned(lz4_flex::block::decompress(self.raw, declared)?))
        } else {
            Ok(Cow::Borrowed(self.raw))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub image: u32,
    /// Seconds.
    pub duration: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    /// Two extra axis components, 0 in every sample seen (probably a skewed frame basis).
    pub skew_x: f32,
    pub skew_y: f32,
    pub height: f32,
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub version: u32,
    /// Cell size, present from `TEXS0003`.
    pub cell: Option<(u32, u32)>,
    pub frames: Vec<Frame>,
}

#[derive(Debug, Clone)]
pub struct Texture<'a> {
    pub format: PixelFormat,
    pub flags: u32,
    /// Allocated texture size (usually a power of two).
    pub texture_size: (u32, u32),
    /// Useful image size inside the texture.
    pub image_size: (u32, u32),
    /// Extra header field of 3D textures (1024 for a 32³ LUT).
    pub volume_field: Option<u32>,
    /// Unknown header field, looks like an ARGB colour.
    pub unknown_color: u32,
    pub container_version: u32,
    pub encoding: Encoding,
    /// One entry per image, each a list of mip levels (largest first).
    pub images: Vec<Vec<Mip<'a>>>,
    pub animation: Option<Animation>,
    /// TEXB0004 textures with a variant: the user property that switches it on, as stored
    /// (`{"condition":{"condition":"1","name":"…"}}`). The images hold the default look.
    pub condition: Option<String>,
}

impl<'a> Texture<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        expect_version(&mut r, "TEXV", &[5])?;
        expect_version(&mut r, "TEXI", &[1])?;
        let format = PixelFormat::from_code(r.u32()?);
        let flags = r.u32()?;
        let texture_size = (r.u32()?, r.u32()?);
        let volume = flags & flags::VOLUME != 0;
        let volume_field = if volume { Some(r.u32()?) } else { None };
        let image_size = (r.u32()?, r.u32()?);
        let unknown_color = r.u32()?;

        let container_version = expect_version(&mut r, "TEXB", &[1, 2, 3, 4])?;
        let image_count = r.u32()?;
        // Consumers read `images[0][0]` (the inspector, the renderer): a texture always has a
        // first image, and that image a first mip.
        ensure(image_count > 0, "texture without images")?;
        let mut encoding = Encoding::Raw;
        if container_version >= 3 {
            let fi = r.i32()?;
            if fi != -1 {
                encoding = Encoding::FreeImage(fi);
            }
        }
        // TEXB0004: 1 when the texture has a variant (a patch drawn over each mip when a user
        // property has a given value); 0 otherwise.
        let variant = container_version >= 4 && r.u32()? == 1;
        let mut condition = None;

        let mut images = Vec::with_capacity(image_count.min(4096) as usize);
        let mut decoded = 0u64;
        for _ in 0..image_count {
            if variant {
                r.u32()?;
                r.u32()?;
                r.u32()?;
                condition = Some(r.cstr()?.to_string());
            }
            let mip_count = r.u32()?;
            ensure(mip_count > 0, "texture image without mips")?;
            let mut mips = Vec::with_capacity(mip_count.min(32) as usize);
            for _ in 0..mip_count {
                let width = r.u32()?;
                let height = r.u32()?;
                // A mip without a width or a height divides by zero in the animation frames:
                // every uv of the layer becomes a NaN, so it is refused here.
                ensure(width > 0 && height > 0, "mip without a width or a height")?;
                let depth = if volume { Some(r.u32()?) } else { None };
                let (lz4, decompressed_size) =
                    if container_version >= 2 { (r.u32()? == 1, r.u32()?) } else { (false, 0) };
                let size = r.u32()? as usize;
                let raw = r.bytes(size)?;
                let mip = Mip { width, height, depth, lz4, decompressed_size, raw };
                // The decoded bytes of a whole texture are bounded: without this budget a
                // hostile file makes the reader allocate gigabytes of buffers.
                decoded = decoded.saturating_add(mip.decoded_bytes(format));
                if decoded > DECODED_BUDGET {
                    return Err(Error::Invalid(format!(
                        "texture decodes to {decoded} bytes, more than the budget of {DECODED_BUDGET}"
                    )));
                }
                mips.push(mip);
                if variant {
                    // The patches of this mip (default look: not drawn): 3 words, x, y, width,
                    // height, FreeImage format, size, encoded image.
                    for _ in 0..r.u32()? {
                        r.bytes(4 * 8)?;
                        let size = r.u32()? as usize;
                        r.bytes(size)?;
                    }
                }
            }
            images.push(mips);
        }

        let animation = if flags & flags::ANIMATED != 0 && !r.is_empty() {
            let version = expect_version(&mut r, "TEXS", &[1, 2, 3])?;
            let count = r.u32()?;
            let cell = if version >= 3 { Some((r.u32()?, r.u32()?)) } else { None };
            let mut frames = Vec::with_capacity(count.min(65_536) as usize);
            // TEXS0001 (older GIF scenes) stores the rectangle in whole pixels, later versions in floats.
            let num = |r: &mut Reader| -> Result<f32> { if version == 1 { Ok(r.u32()? as f32) } else { r.f32() } };
            for _ in 0..count {
                let image = r.u32()?;
                let duration = r.f32()?;
                frames.push(Frame {
                    image,
                    duration,
                    x: num(&mut r)?,
                    y: num(&mut r)?,
                    width: num(&mut r)?,
                    skew_x: num(&mut r)?,
                    skew_y: num(&mut r)?,
                    height: num(&mut r)?,
                });
            }
            Some(Animation { version, cell, frames })
        } else {
            None
        };

        if !r.is_empty() {
            return Err(Error::Invalid(format!("{} unread bytes at the end of the texture", r.remaining())));
        }
        Ok(Self {
            format,
            flags,
            texture_size,
            image_size,
            volume_field,
            unknown_color,
            container_version,
            encoding,
            images,
            animation,
            condition,
        })
    }

    pub fn is_video(&self) -> bool {
        self.flags & flags::VIDEO != 0
    }
}

fn expect_version(r: &mut Reader, prefix: &str, allowed: &[u32]) -> Result<u32> {
    let v = r.tag(prefix)?;
    if allowed.contains(&v) {
        Ok(v)
    } else {
        Err(Error::Unsupported { what: "version", value: format!("{prefix}{v:04}") })
    }
}

fn ensure(cond: bool, msg: &str) -> Result<()> {
    if cond { Ok(()) } else { Err(Error::Invalid(msg.to_string())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }

    /// A texture with one image and one mip of the given size (raw pixels, no payload).
    fn texture(format: u32, width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"TEXV0005\0TEXI0001\0".to_vec();
        words(&mut bytes, &[format, 0, width, height, width, height, 0]);
        bytes.extend(b"TEXB0002\0");
        words(&mut bytes, &[1, 1, width, height]); // one image, one mip of that size
        words(&mut bytes, &[0, 0]); // not compressed, no decompressed size
        words(&mut bytes, &[0]); // no payload
        bytes
    }

    /// A mip without a width or a height divides by zero in the animation frames: every uv of
    /// the layer becomes a NaN, so the texture is refused before it is decoded.
    #[test]
    fn a_mip_without_a_width_or_a_height_is_rejected() {
        let error = Texture::parse(&texture(0, 0, 4)).unwrap_err();
        assert!(error.to_string().contains("width"), "{error}");
        let error = Texture::parse(&texture(0, 4, 0)).unwrap_err();
        assert!(error.to_string().contains("height"), "{error}");
    }

    /// A texture that decodes to more than the budget is refused without allocating anything:
    /// the declared 16 384 × 16 384 BC1 mip alone claims two gigabytes of buffers.
    #[test]
    fn a_texture_over_the_decoded_budget_is_rejected() {
        let error = Texture::parse(&texture(7, 16_384, 16_384)).unwrap_err();
        assert!(error.to_string().contains("budget"), "{error}");
    }
}
