//! `.tex` textures (`TEXV0005` / `TEXI0001` / `TEXB0001..4`, optional `TEXS0002..3` animation).

use crate::reader::Reader;
use crate::{Error, Result};
use std::borrow::Cow;

/// Header flag bits whose meaning is known.
pub mod flags {
    /// Sprite-sheet animation: a `TEXS` block follows the images.
    pub const ANIMATED: u32 = 0x4;
    /// The first mip level holds a complete MP4 file.
    pub const VIDEO: u32 = 0x20;
    /// 3D texture (colour LUT): extra depth fields in the header and in each mip.
    pub const VOLUME: u32 = 0x40;
}

/// Pixel layout of the raw (non-FreeImage) data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
    /// Block compression, believed to be BC3/DXT5 (to be confirmed when decoding).
    Bc3,
    /// Believed to be BC2/DXT3.
    Bc2,
    /// Believed to be BC1/DXT1.
    Bc1,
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
            other => Self::Unknown(other),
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

impl<'a> Mip<'a> {
    pub fn is_compressed(&self) -> bool {
        self.lz4
    }

    /// Mip bytes, LZ4-decompressed when needed.
    pub fn data(&self) -> Result<Cow<'a, [u8]>> {
        if self.lz4 {
            Ok(Cow::Owned(lz4_flex::block::decompress(self.raw, self.decompressed_size as usize)?))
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
        let mut encoding = Encoding::Raw;
        if container_version >= 3 {
            let fi = r.i32()?;
            if fi != -1 {
                encoding = Encoding::FreeImage(fi);
            }
        }
        if container_version >= 4 {
            r.u32()?; // unknown, 0 in every sample (not the video flag)
        }

        let mut images = Vec::with_capacity(image_count.min(4096) as usize);
        for _ in 0..image_count {
            let mip_count = r.u32()?;
            let mut mips = Vec::with_capacity(mip_count.min(32) as usize);
            for _ in 0..mip_count {
                let width = r.u32()?;
                let height = r.u32()?;
                let depth = if volume { Some(r.u32()?) } else { None };
                let (lz4, decompressed_size) =
                    if container_version >= 2 { (r.u32()? == 1, r.u32()?) } else { (false, 0) };
                let size = r.u32()? as usize;
                let raw = r.bytes(size)?;
                mips.push(Mip { width, height, depth, lz4, decompressed_size, raw });
            }
            images.push(mips);
        }

        let animation = if flags & flags::ANIMATED != 0 && !r.is_empty() {
            let version = expect_version(&mut r, "TEXS", &[2, 3])?;
            let count = r.u32()?;
            let cell = if version >= 3 { Some((r.u32()?, r.u32()?)) } else { None };
            let mut frames = Vec::with_capacity(count.min(65_536) as usize);
            for _ in 0..count {
                frames.push(Frame {
                    image: r.u32()?,
                    duration: r.f32()?,
                    x: r.f32()?,
                    y: r.f32()?,
                    width: r.f32()?,
                    skew_x: r.f32()?,
                    skew_y: r.f32()?,
                    height: r.f32()?,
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
