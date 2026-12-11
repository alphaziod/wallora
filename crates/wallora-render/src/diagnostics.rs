//! Observations from the renderer, shared by live and offscreen reports.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub struct Cover {
    pub uv: [f32; 4],
    surface: [f32; 2],
}

impl Cover {
    /// The picture is shown as it always was: the largest rectangle with the screen's
    /// proportions, centred.
    pub fn new(picture: (u32, u32), surface: (u32, u32)) -> Self {
        Self::framed(picture, surface, wallora_scene::framing::Frame::CENTRED)
    }

    /// Like `new`, with the part of the picture the screen shows chosen by the user.
    pub fn framed(picture: (u32, u32), (sw, sh): (u32, u32), frame: wallora_scene::framing::Frame) -> Self {
        Self::placed(picture, (sw, sh), frame, wallora_scene::framing::Mode::Fill)
    }

    pub fn placed(picture: (u32, u32), (sw, sh): (u32, u32), frame: wallora_scene::framing::Frame, mode: wallora_scene::framing::Mode) -> Self {
        Self {
            uv: mode.rect(picture, (sw, sh), frame),
            surface: [sw.max(1) as f32, sh.max(1) as f32],
        }
    }

    /// The offscreen picture is sampled in full, without the presentation blit.
    pub fn uncropped((w, h): (u32, u32)) -> Self {
        Self {
            uv: [0.0, 0.0, 1.0, 1.0],
            surface: [w.max(1) as f32, h.max(1) as f32],
        }
    }

    /// Scale from scene units to pixel units, after presentation.
    pub fn scale(self, (w, h): (u32, u32)) -> [f32; 2] {
        [
            self.surface[0] / (self.uv[2] * w.max(1) as f32),
            self.surface[1] / (self.uv[3] * h.max(1) as f32),
        ]
    }

    /// Offset in pixels from the top left of the scaled scene.
    pub fn offset(self) -> [f32; 2] {
        [
            -self.uv[0] / self.uv[2] * self.surface[0],
            -self.uv[1] / self.uv[3] * self.surface[1],
        ]
    }

    pub fn point(self, [x, y]: [f32; 2], (w, h): (u32, u32)) -> [f32; 2] {
        let [sx, sy] = self.scale((w, h));
        let [dx, dy] = self.offset();
        [x * sx + dx, (h as f32 - y) * sy + dy]
    }

    pub fn unproject(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            self.uv[0] + x / self.surface[0] * self.uv[2],
            self.uv[1] + y / self.surface[1] * self.uv[3],
        ]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    min: [f32; 2],
    max: [f32; 2],
}

impl Bounds {
    pub fn from_points(points: impl IntoIterator<Item = [f32; 2]>) -> Option<Self> {
        let mut points = points
            .into_iter()
            .filter(|p| p.iter().all(|n| n.is_finite()));
        let start = points.next()?;
        Some(points.fold(
            Self {
                min: start,
                max: start,
            },
            |bounds, p| bounds.union(Self { min: p, max: p }),
        ))
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(other.max[i])),
        }
    }

    pub fn rect(self) -> [f32; 4] {
        [
            self.min[0],
            self.min[1],
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
        ]
    }

    pub fn clipped(self, (w, h): (u32, u32)) -> Option<Self> {
        let min = self.min.map(|n| n.max(0.0));
        let max = [self.max[0].min(w as f32), self.max[1].min(h as f32)];
        (max[0] > min[0] && max[1] > min[1]).then_some(Self { min, max })
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ResourceIssue {
    pub kind: &'static str,
    pub path: String,
    pub reason: &'static str,
}

/// What a texture is, read from its header (for the diagnostic report).
#[derive(Clone, Debug, PartialEq)]
pub struct TextureInfo {
    /// Engine pixel format code (0 RGBA8888, 4 DXT5, 6 DXT3, 7 DXT1, 8 RG88, 9 R8).
    pub format: u32,
    pub flags: u32,
    /// Stored size, and the picture inside it (textures are often padded to a power of two).
    pub size: [u32; 2],
    pub image: [u32; 2],
    /// Sprite-sheet frames and their total duration in seconds (animated textures only).
    pub frames: Option<(usize, f32)>,
}

impl TextureInfo {
    fn read(data: &[u8]) -> Option<Self> {
        let word = |i: usize| data.get(18 + 4 * i..22 + 4 * i).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let flags = word(1)?;
        let frames = (flags & wallora_formats::tex::flags::ANIMATED != 0)
            .then(|| wallora_formats::tex::Texture::parse(data).ok())
            .flatten()
            .and_then(|t| t.animation)
            .map(|a| (a.frames.len(), a.frames.iter().map(|f| f.duration.max(0.0)).sum()));
        Some(Self { format: word(0)?, flags, size: [word(2)?, word(3)?], image: [word(4)?, word(5)?], frames })
    }

    /// Flag names: what the engine does differently with the texture.
    pub fn flag_names(&self) -> Vec<String> {
        let known = [(0x1, "no_interpolation"), (0x2, "clamp_uvs"), (0x4, "animated"), (0x20, "video"), (0x40, "volume")];
        let mut names: Vec<String> = known.iter().filter(|(bit, _)| self.flags & bit != 0).map(|(_, n)| (*n).to_owned()).collect();
        let rest = known.iter().fold(self.flags, |f, (bit, _)| f & !bit);
        if rest != 0 {
            names.push(format!("0x{rest:x}"));
        }
        names
    }
}

#[derive(Clone, Default)]
pub struct Resources {
    /// Textures used, by path (header facts only).
    pub textures: BTreeMap<String, TextureInfo>,
    pub texture_versions: BTreeSet<String>,
    pub model_versions: BTreeSet<String>,
    pub issues: BTreeSet<ResourceIssue>,
}

impl Resources {
    pub(crate) fn issue(&mut self, kind: &'static str, path: &str, reason: &'static str) {
        self.issues.insert(ResourceIssue {
            kind,
            path: path.into(),
            reason,
        });
    }

    pub(crate) fn observe(&mut self, path: &str, data: Option<&[u8]>) {
        let kind = if path.ends_with(".tex") {
            "texture"
        } else if path.ends_with(".mdl") || path.starts_with("models/") {
            "model"
        } else if path.starts_with("effects/") {
            "effect"
        } else if path.starts_with("materials/") && path.ends_with(".json") {
            "material"
        } else if path.starts_with("particles/") {
            "particle"
        } else {
            return;
        };
        let Some(data) = data else {
            self.issue(kind, path, "file missing");
            return;
        };
        if path.ends_with(".tex") {
            if let Some(info) = TextureInfo::read(data) {
                self.textures.insert(path.to_owned(), info);
            }
            for (offset, prefix) in [(0, "TEXV"), (9, "TEXI"), (46, "TEXB"), (50, "TEXB")] {
                if let Some(tag) = version_tag(data, offset, prefix) {
                    self.texture_versions.insert(tag.to_string());
                }
            }
        } else if path.ends_with(".mdl")
            && let Some(tag) = version_tag(data, 0, "MDLV")
        {
            self.model_versions.insert(tag.to_string());
        }
    }
}

fn version_tag<'a>(data: &'a [u8], offset: usize, prefix: &str) -> Option<&'a str> {
    let tag = std::str::from_utf8(data.get(offset..offset + 8)?).ok()?;
    tag.strip_prefix(prefix)?
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then_some(tag)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_projects_scene_points_into_the_presented_crop() {
        let cover = Cover::new((400, 200), (150, 150));
        assert_eq!(cover.uv, [0.25, 0.0, 0.5, 1.0]);
        assert_eq!(cover.point([200.0, 100.0], (400, 200)), [75.0, 75.0]);
        assert_eq!(cover.point([100.0, 200.0], (400, 200)), [0.0, 0.0]);
        assert_eq!(cover.point([300.0, 0.0], (400, 200)), [150.0, 150.0]);
    }

    #[test]
    fn format_tags_are_only_read_at_their_header_offsets() {
        let mut log = Resources::default();
        log.observe("materials/a.tex", Some(b"TEXV0005\0TEXI0001\0"));
        log.observe("models/b.mdl", Some(b"MDLV0023\0"));
        log.observe("models/c.mdl", Some(b"xMDLV0111\0"));
        log.observe("materials/missing.tex", None);
        assert!(log.texture_versions.contains("TEXV0005"));
        assert!(log.texture_versions.contains("TEXI0001"));
        assert_eq!(
            log.model_versions.into_iter().collect::<Vec<_>>(),
            ["MDLV0023"]
        );
        assert!(
            log.issues
                .iter()
                .any(|e| e.kind == "texture" && e.path == "materials/missing.tex")
        );
    }
}
