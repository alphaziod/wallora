//! `.mdl` models (`MDLV0013`, `MDLV0017`, `MDLV0021`, `MDLV0023`): static 3D meshes and skinned 2D "puppets".
//! `MDLV0021` puppets are `MDLV0023` without the 4 zero bytes ending the mesh, skeleton tagged `MDLS0003`.
//!
//! Puppets add sections after the meshes: `MDLS0004` skeleton, optional `MDAT0001` attachment
//! points, `MDLA0006` animations, then optional `MDLE0002` extra matrices or `MDMP0001` morph shapes.

use crate::reader::Reader;
use crate::{Error, Result};

/// Position and uv only.
const MODEL_FLAT: u32 = 0x0000_0009;
const MODEL_STATIC: u32 = 0x0000_000F;
const MODEL_PUPPET: u32 = 0x0180_0009;

/// Vertex layouts, identified by the vertex flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VertexFormat {
    /// 48 bytes: position, normal, tangent, uv.
    Static,
    /// 80 bytes: position, normal, tangent, 4 bone indices, 4 weights, uv.
    Skinned,
    /// 84 bytes: like `Skinned` with a morph slot stored after the position.
    SkinnedMorph,
    /// 20 bytes (MDLV0013 and MDLV0016): position, uv.
    Flat,
    /// 52 bytes (MDLV0013 and MDLV0016): position, 4 bone indices, 4 weights, uv.
    FlatSkinned,
}

impl VertexFormat {
    fn from_flags(flags: u32) -> Option<Self> {
        match flags {
            MODEL_FLAT => Some(Self::Flat),
            0x0180_0009 => Some(Self::FlatSkinned),
            0x0000_000F => Some(Self::Static),
            0x0180_000F => Some(Self::Skinned),
            0x0181_000E => Some(Self::SkinnedMorph),
            _ => None,
        }
    }

    pub fn stride(self) -> usize {
        match self {
            Self::Static => 48,
            Self::Skinned => 80,
            Self::SkinnedMorph => 84,
            Self::Flat => 20,
            Self::FlatSkinned => 52,
        }
    }

    fn skinned(self) -> bool {
        !matches!(self, Self::Static | Self::Flat)
    }

    /// Normal and tangent stored (except the flat layouts).
    fn lit(self) -> bool {
        !matches!(self, Self::Flat | Self::FlatSkinned)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    /// 0 = no morph, 1..=N = entry in the morph shapes.
    pub morph_slot: u32,
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub bones: [u32; 4],
    pub weights: [f32; 4],
    pub uv: [f32; 2],
}

/// A run of triangles drawn with one bone (puppets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoneRange {
    pub bone: u32,
    pub first_index: u32,
    pub index_count: u32,
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub material: String,
    /// Min XYZ then max XYZ (zeros in puppets).
    pub bounds: [f32; 6],
    pub format: VertexFormat,
    pub vertices: Vec<Vertex>,
    /// Triangle list.
    pub indices: Vec<u16>,
    /// Extra per-vertex positions (puppets, role not settled).
    pub aux_positions: Vec<Vec<[f32; 3]>>,
    pub bone_ranges: Vec<BoneRange>,
    /// Clipping masks of a puppet (MDLV0023): parts drawn only where a mask texture allows.
    pub clip_masks: Vec<ClipMask>,
}

/// Clipping mask of a puppet: the triangles of `clipped` bones are kept only inside `texture`
/// (a mask made in the editor from the `sources` bones).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipMask {
    pub id: u32,
    pub texture: String,
    pub sources: Vec<u32>,
    pub clipped: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Column-major 4×4 matrix, translation in elements 12..15.
    pub matrix: [f32; 16],
    /// Free text, sometimes JSON.
    pub metadata: String,
}

#[derive(Debug, Clone)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
    /// Extra animation targets (one extra track per target in each animation).
    pub targets: Vec<(u32, [f32; 16])>,
    /// Optional per-bone draw order.
    pub order: Option<Vec<u32>>,
}

#[derive(Debug, Clone)]
pub struct Attachment {
    pub name: String,
    pub bone: u16,
    pub matrix: [f32; 16],
}

/// One key per frame: translation XYZ, rotation XYZ (radians), scale XYZ.
pub type Key = [f32; 9];

#[derive(Debug, Clone)]
pub struct MorphGroup {
    pub scale: f32,
    /// One weight per frame for each morph shape.
    pub channels: Vec<Vec<f32>>,
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub id: u32,
    pub name: String,
    /// `loop`, `mirror`, `single`…
    pub mode: String,
    pub fps: f32,
    pub frame_count: usize,
    /// Bone tracks first, then target tracks; each holds `frame_count` keys.
    pub tracks: Vec<Vec<Key>>,
    pub morph_groups: Vec<MorphGroup>,
    /// Opacity of each bone's part, one value per frame (empty: every part always shown).
    pub opacity: Vec<Vec<f32>>,
}

impl Animation {
    pub fn duration(&self) -> f32 {
        (self.frame_count.saturating_sub(1)) as f32 / self.fps
    }
}

#[derive(Debug, Clone)]
pub struct MorphShape {
    pub id: u32,
    pub name: String,
    /// Quantised offsets, one per morph slot (dequantisation formula not settled).
    pub offsets: Vec<[i16; 3]>,
    pub scalars: Vec<i16>,
}

#[derive(Debug, Clone)]
pub struct Morphs {
    pub scale: f32,
    pub shapes: Vec<MorphShape>,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub version: u32,
    pub meshes: Vec<Mesh>,
    pub skeleton: Option<Skeleton>,
    pub attachments: Vec<Attachment>,
    pub animations: Vec<Animation>,
    pub extra_matrices: Vec<[f32; 16]>,
    pub morphs: Option<Morphs>,
}

impl Model {
    pub fn is_puppet(&self) -> bool {
        self.skeleton.is_some()
    }

    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let version = r.tag("MDLV")?;
        if ![13, 16, 17, 19, 21, 23].contains(&version) {
            return Err(Error::Unsupported { what: "model version", value: format!("MDLV{version:04}") });
        }
        let flags = r.u32()?;
        let puppet = match flags {
            // MDLV0013 and MDLV0016 static models carry their vertex flags (position + uv) here.
            MODEL_STATIC | MODEL_FLAT => false,
            MODEL_PUPPET => true,
            _ => return Err(Error::Unsupported { what: "model flags", value: format!("{flags:#010x}") }),
        };
        ensure(version != 13 || puppet || flags == MODEL_FLAT, "unknown MDLV0013 layout")?;
        let groups = r.u32()?;
        let count = r.u32()?;
        ensure(groups == 1 && count > 0, "unexpected mesh header")?;
        ensure(!puppet || count == 1, "unknown puppet profile")?;

        let mut meshes = reserved(&r, count as usize);
        for _ in 0..count {
            meshes.push(mesh(&mut r, version, puppet)?);
        }

        let mut model = Model {
            version,
            meshes,
            skeleton: None,
            attachments: Vec::new(),
            animations: Vec::new(),
            extra_matrices: Vec::new(),
            morphs: None,
        };
        if puppet {
            // MDLV0021 models carry the same skeleton layout under the tag MDLS0003. MDLV0016 and
            // MDLV0019 (MDLS0002): the same bones, then constraints not read (no IK targets).
            let skel = if version == 13 {
                r.section("MDLS0001", |r| Ok(Skeleton { bones: bone_list(r)?, targets: Vec::new(), order: None }))?
            } else if r.next_is("MDLS0002") {
                r.section("MDLS0002", |r| {
                    let bones = bone_list(r)?;
                    r.bytes(r.remaining())?;
                    Ok(Skeleton { bones, targets: Vec::new(), order: None })
                })?
            } else {
                let tag = if r.next_is("MDLS0003") { "MDLS0003" } else { "MDLS0004" };
                r.section(tag, skeleton)?
            };
            let bone_count = skel.bones.len();
            ensure(bone_count > 0, "empty skeleton")?;
            for m in &model.meshes {
                ensure(
                    m.vertices.iter().all(|v| v.bones.iter().all(|&b| (b as usize) < bone_count)),
                    "vertex bone index out of range",
                )?;
                ensure(m.bone_ranges.iter().all(|b| (b.bone as usize) < bone_count), "bone range out of range")?;
            }
            if r.next_is("MDAT0001") {
                model.attachments = r.section("MDAT0001", |r| attachments(r, bone_count))?;
            }
            let targets = skel.targets.len();
            // Puppets without any animation end right after the skeleton (no MDLA0006 at all).
            // Older animations: the same tracks, then only zero bytes (9 in MDLA0003, 34 in MDLA0005).
            for tag in ["MDLA0006", "MDLA0005", "MDLA0003", "MDLA0001"] {
                if r.next_is(tag) {
                    ensure((tag == "MDLA0001") == (version == 13), "unexpected animation version")?;
                    model.animations = r.section(tag, |r| animations(r, bone_count, targets, tag))?;
                    break;
                }
            }
            if r.next_is("MDLE0002") {
                model.extra_matrices = r.section("MDLE0002", |r| extra_matrices(r, bone_count))?;
            }
            let slots = model.meshes.iter().flat_map(|m| &m.vertices).map(|v| v.morph_slot).max().unwrap_or(0);
            if r.next_is("MDMP0001") {
                let morphs = r.section("MDMP0001", |r| morph_shapes(r, slots))?;
                for a in &model.animations {
                    for g in &a.morph_groups {
                        ensure(
                            g.scale == morphs.scale && g.channels.len() == morphs.shapes.len(),
                            "animation morph tracks do not match MDMP",
                        )?;
                    }
                }
                model.morphs = Some(morphs);
            } else {
                ensure(
                    slots == 0 && model.animations.iter().all(|a| a.morph_groups.is_empty()),
                    "missing MDMP section",
                )?;
            }
            model.skeleton = Some(skel);
        }
        r.zeros(1)?;
        // Some legacy exporters pad the entire file to a fixed buffer size.
        if version == 13 {
            r.zeros(r.remaining())?;
        }
        if !r.is_empty() {
            return Err(Error::Invalid(format!("{} bytes after the end of the model", r.remaining())));
        }
        Ok(model)
    }
}

fn ensure(cond: bool, msg: &str) -> Result<()> {
    if cond { Ok(()) } else { Err(Error::Invalid(msg.to_string())) }
}

/// A vector sized for `n` items, never reserving more than the remaining input holds: `n` and
/// the sizes it is derived from are declared by the file and can be anything, so the count is
/// bounded by the real allocation unit (`size_of::<T>()`), not by a declared stride that a
/// larger struct can amplify.
fn reserved<T>(r: &Reader, n: usize) -> Vec<T> {
    Vec::with_capacity(n.min(r.remaining() / size_of::<T>()))
}

fn mesh(r: &mut Reader, version: u32, puppet: bool) -> Result<Mesh> {
    let material = r.cstr()?.to_string();
    ensure(!material.is_empty(), "empty material")?;
    let mesh_flags = r.u32()?;
    let bounds = if version <= 16 { [0.0; 6] } else { r.f32s::<6>()? };
    // The bounds drive the shadow box and the normal matrix: a NaN there poisons the 3D pass.
    ensure(bounds.iter().all(|x| x.is_finite()), "non-finite bounds")?;
    // MDLV0013 stores the vertex flags only once in the model header.
    let vflags = match (version, puppet) {
        (13, true) => MODEL_PUPPET,
        (13, false) => MODEL_FLAT,
        _ => r.u32()?,
    };
    let format = VertexFormat::from_flags(vflags)
        .ok_or_else(|| Error::Unsupported { what: "vertex flags", value: format!("{vflags:#010x}") })?;
    ensure(
        format.skinned() == puppet
            && (mesh_flags & 0x1000 != 0) == (format == VertexFormat::SkinnedMorph),
        "material and vertex flags disagree",
    )?;
    let size = r.u32()? as usize;
    ensure(size > 0 && size.is_multiple_of(format.stride()), "vertex block size does not match the stride")?;
    let count = size / format.stride();
    let mut vertices = reserved(r, count);
    for _ in 0..count {
        let mut v = Vertex { position: r.f32s()?, ..Default::default() };
        // The position lands in the projection and the shadow matrices: it must be a number.
        ensure(v.position.iter().all(|x| x.is_finite()), "non-finite position")?;
        if format == VertexFormat::SkinnedMorph {
            let slot = r.f32()?;
            ensure(slot.is_finite() && slot >= 0.0 && slot.fract() == 0.0, "invalid morph slot")?;
            v.morph_slot = slot as u32;
        }
        if format.lit() {
            v.normal = r.f32s()?;
            v.tangent = r.f32s()?;
            // The normal and the tangent feed the same matrices as the position.
            ensure(v.normal.iter().all(|x| x.is_finite()), "non-finite normal")?;
            ensure(v.tangent.iter().all(|x| x.is_finite()), "non-finite tangent")?;
        }
        if format.skinned() {
            v.bones = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
            v.weights = r.f32s()?;
            ensure(
                v.weights.iter().all(|&w| (0.0..=1.0001).contains(&w)) && (v.weights.iter().sum::<f32>() - 1.0).abs() <= 1e-4,
                "invalid bone weights",
            )?;
        }
        v.uv = r.f32s()?;
        ensure(v.uv.iter().all(|x| x.is_finite()), "non-finite uv")?;
        vertices.push(v);
    }

    let size = r.u32()? as usize;
    ensure(size.is_multiple_of(6), "index block is not whole triangles")?;
    let mut indices = reserved(r, size / 2);
    for _ in 0..size / 2 {
        let i = r.u16()?;
        ensure((i as usize) < count, "vertex index out of range")?;
        indices.push(i);
    }

    let mut aux_positions = Vec::new();
    let mut bone_ranges = Vec::new();
    let mut clip_masks = Vec::new();
    if version >= 21 {
        if r.flag()? {
            ensure(puppet, "auxiliary positions on a static model")?;
            for _ in 0..r.u32()? {
                let size = r.u32()? as usize;
                ensure(size == 12 * count, "unexpected auxiliary position block size")?;
                let mut block = reserved(r, count);
                for _ in 0..count {
                    block.push(r.f32s()?);
                }
                aux_positions.push(block);
            }
        }
        let has_ranges = r.flag()?;
        ensure(has_ranges == puppet, "unexpected bone range flag")?;
        if has_ranges {
            let size = r.u32()? as usize;
            ensure(size.is_multiple_of(16), "bad bone range table size")?;
            let mut covered = 0u32;
            for _ in 0..size / 16 {
                let bone = r.u32()?;
                let reserved = r.u32()?;
                let first_index = r.u32()?;
                let index_count = r.u32()?;
                ensure(
                    reserved == 0
                        && first_index == covered
                        && index_count % 3 == 0
                        && (first_index + index_count) as usize <= indices.len(),
                    "invalid bone range",
                )?;
                covered += index_count;
                bone_ranges.push(BoneRange { bone, first_index, index_count });
            }
            ensure(covered as usize == indices.len(), "bone ranges do not cover all triangles")?;
        }
        if version == 23 {
            // Count of clipping masks (0 in most files), each: id, 0, mask texture, 0, then the
            // bone lists that make and that use the mask.
            for _ in 0..r.u32()? {
                let id = r.u32()?;
                r.zeros(4)?;
                let texture = r.cstr()?.to_string();
                r.zeros(4)?;
                let list = |r: &mut Reader| -> Result<Vec<u32>> {
                    let n = r.u32()? as usize;
                    ensure(n <= 4096, "too many clipping bones")?;
                    (0..n).map(|_| r.u32()).collect()
                };
                let sources = list(r)?;
                let clipped = list(r)?;
                clip_masks.push(ClipMask { id, texture, sources, clipped });
            }
        }
    }
    Ok(Mesh { material, bounds, format, vertices, indices, aux_positions, bone_ranges, clip_masks })
}

/// The bones: name, parent, local matrix and metadata (same layout in every skeleton version).
fn bone_list(r: &mut Reader) -> Result<Vec<Bone>> {
    let count = r.u32()? as usize;
    let mut bones = Vec::with_capacity(count.min(4096));
    for i in 0..count {
        let name = r.cstr()?.to_string();
        r.u32()?;
        let parent = r.i32()?;
        ensure(parent >= -1 && (parent as i64) < i as i64, "invalid bone parent")?;
        ensure(r.u32()? == 64, "unexpected bone matrix size")?;
        let matrix = r.f32s()?;
        // The bone matrix is the skinning matrix of the 3D pass: a NaN there poisons it as a
        // NaN in the bounds does.
        ensure(matrix.iter().all(|x| x.is_finite()), "non-finite bone matrix")?;
        let metadata = r.cstr()?.to_string();
        bones.push(Bone { name, parent: usize::try_from(parent).ok(), matrix, metadata });
    }
    Ok(bones)
}

fn skeleton(r: &mut Reader) -> Result<Skeleton> {
    let bones = bone_list(r)?;
    let count = bones.len();
    let mut targets = Vec::new();
    for _ in 0..r.u16()? {
        r.cstr()?;
        let bone = r.u32()?;
        r.u32()?;
        ensure((bone as usize) < count, "target bone out of range")?;
        let matrix = r.f32s()?;
        // The target matrix places the bone the animation drives: a NaN there poisons the skinning
        // as a NaN in the bone matrix does.
        ensure(matrix.iter().all(|x| x.is_finite()), "non-finite skeleton target matrix")?;
        targets.push((bone, matrix));
    }

    r.zeros(5)?;
    let aux = r.u16()? as usize;
    ensure(aux == 0 || aux == count, "unexpected auxiliary record count")?;
    for _ in 0..aux {
        r.f32()?;
    }
    for _ in 0..aux {
        for _ in 0..r.u16()? {
            ensure((r.u32()? as usize) < count, "auxiliary bone out of range")?;
            r.f32s::<3>()?;
        }
    }

    let groups = r.u16()?;
    for _ in 0..groups {
        r.bytes(12)?;
    }
    // Second table seen only together with the first one.
    if groups > 0 {
        for _ in 0..r.u16()? {
            r.u32()?;
            for _ in 0..r.u16()? {
                r.bytes(16)?;
            }
            for _ in 0..r.u16()? {
                ensure((r.u32()? as usize) < count, "group bone out of range")?;
            }
        }
    }

    if r.flag()? {
        for _ in 0..count {
            r.f32s::<19>()?;
        }
    }
    let order = if r.flag()? {
        let order: Vec<u32> = (0..count).map(|_| r.u32()).collect::<Result<_>>()?;
        let mut sorted = order.clone();
        sorted.sort_unstable();
        ensure(sorted.iter().enumerate().all(|(i, &b)| b as usize == i), "invalid bone order")?;
        Some(order)
    } else {
        None
    };
    if r.flag()? {
        for _ in 0..count {
            r.i32()?;
        }
    }
    Ok(Skeleton { bones, targets, order })
}

fn attachments(r: &mut Reader, bone_count: usize) -> Result<Vec<Attachment>> {
    let n = r.u16()?;
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let bone = r.u16()?;
        ensure((bone as usize) < bone_count, "attachment bone out of range")?;
        let name = r.cstr()?.to_string();
        let matrix = r.f32s()?;
        // The attachment matrix places the layers attached to that bone: a NaN there poisons their
        // transform as a NaN in the bone matrix does.
        ensure(matrix.iter().all(|x| x.is_finite()), "non-finite attachment matrix")?;
        out.push(Attachment { name, bone, matrix });
    }
    Ok(out)
}

fn animations(r: &mut Reader, bone_count: usize, target_count: usize, tag: &str) -> Result<Vec<Animation>> {
    let n = r.u32()?;
    let mut out = Vec::with_capacity(n.min(1024) as usize);
    for _ in 0..n {
        let id = r.u32()?;
        r.u32()?;
        let name = r.cstr()?.to_string();
        let mode = r.cstr()?.to_string();
        let fps = r.f32()?;
        let intervals = r.u32()? as usize;
        r.u32()?;
        let tracks_n = r.u32()? as usize;
        ensure(fps.is_finite() && fps > 0.0, "invalid frame rate")?;
        ensure(tracks_n == bone_count, "track count does not match the skeleton")?;
        let frame_count = intervals + 1;
        let mut tracks = Vec::with_capacity(tracks_n + target_count);
        for _ in 0..tracks_n + target_count {
            r.u32()?;
            ensure(r.u32()? as usize == frame_count * 36, "bad track size")?;
            let mut keys = reserved(r, frame_count);
            for _ in 0..frame_count {
                let key = r.f32s()?;
                // The key replaces the bone matrix while the animation plays: a NaN there poisons
                // the skinning as a NaN in the bone matrix does.
                ensure(key.iter().all(|x| x.is_finite()), "non-finite animation key")?;
                keys.push(key);
            }
            tracks.push(keys);
        }
        if tag != "MDLA0006" {
            match tag {
                "MDLA0001" => {
                    // Event time and metadata between clips. Only the bone tracks are played.
                    for _ in 0..r.u32()? {
                        ensure(r.f32()?.is_finite(), "non-finite event frame")?;
                        r.cstr()?;
                    }
                }
                "MDLA0003" => r.zeros(9)?,
                "MDLA0005" => r.zeros(34)?,
                _ => return Err(Error::Invalid("unknown animation version".into())),
            }
            out.push(Animation { id, name, mode, fps, frame_count, tracks, morph_groups: Vec::new(), opacity: Vec::new() });
            continue;
        }
        r.zeros(4)?;
        let opacity = if r.flag()? { float_tracks(r, tracks_n, frame_count)? } else { Vec::new() };
        let mut morph_groups = Vec::new();
        if r.flag()? {
            for _ in 0..r.u32()? {
                let scale = r.f32()?;
                // The morph scale multiplies the offsets of the shapes into the vertex positions.
                ensure(scale.is_finite(), "non-finite morph scale")?;
                let channels_n = r.u16()?;
                let mut channels = Vec::with_capacity(channels_n as usize);
                for i in 0..channels_n {
                    let channel = r.u16()?;
                    let size = r.u32()? as usize;
                    ensure(channel == i && size == frame_count * 4, "bad morph track")?;
                    let mut values = reserved(r, frame_count);
                    for _ in 0..frame_count {
                        let value = r.f32()?;
                        // The weight of a morph shape lands in the vertex positions.
                        ensure(value.is_finite(), "non-finite morph value")?;
                        values.push(value);
                    }
                    channels.push(values);
                }
                morph_groups.push(MorphGroup { scale, channels });
            }
        }
        r.zeros(24)?;
        // A second per-bone float track (values seen: 0 to 1200), not used yet.
        if r.flag()? {
            float_tracks(r, tracks_n, frame_count)?;
        }
        r.zeros(4)?;
        out.push(Animation { id, name, mode, fps, frame_count, tracks, morph_groups, opacity });
    }
    Ok(out)
}

/// `count` tracks of one float per frame, each: u32 0, u32 byte size, the values.
fn float_tracks(r: &mut Reader, count: usize, frame_count: usize) -> Result<Vec<Vec<f32>>> {
    (0..count)
        .map(|_| {
            r.u32()?;
            ensure(r.u32()? as usize == frame_count * 4, "bad float track size")?;
            let mut values = reserved(r, frame_count);
            for _ in 0..frame_count {
                let value = r.f32()?;
                // The opacity of a bone's part decides what is drawn: a value that is not a number
                // there is not a decision.
                ensure(value.is_finite(), "non-finite float track value")?;
                values.push(value);
            }
            Ok(values)
        })
        .collect()
}

fn extra_matrices(r: &mut Reader, bone_count: usize) -> Result<Vec<[f32; 16]>> {
    ensure(r.u32()? as usize == bone_count * 64, "bad MDLE size")?;
    (0..bone_count)
        .map(|_| {
            let matrix = r.f32s()?;
            // The extra matrices are the bone matrices of a second skinning: a NaN there poisons
            // it as a NaN in the bone matrix does.
            ensure(matrix.iter().all(|x| x.is_finite()), "non-finite extra matrix")?;
            Ok(matrix)
        })
        .collect()
}

fn morph_shapes(r: &mut Reader, max_slot: u32) -> Result<Morphs> {
    let shapes_n = r.u16()?;
    let scale = r.f32()?;
    // The morph scale multiplies the offsets of the shapes into the vertex positions.
    ensure(scale.is_finite(), "non-finite morph scale")?;
    let count = r.u32()? as usize;
    ensure(count == max_slot as usize, "morph entry count does not match the vertex slots")?;
    let mut shapes = Vec::with_capacity(shapes_n as usize);
    for _ in 0..shapes_n {
        let id = r.u32()?;
        r.u32()?;
        let name = r.cstr()?.to_string();
        ensure(r.u32()? as usize == count * 6, "bad MDMP offsets size")?;
        let offsets = (0..count).map(|_| Ok([r.i16()?, r.i16()?, r.i16()?])).collect::<Result<_>>()?;
        ensure(r.u32()? as usize == count * 2, "bad MDMP scalars size")?;
        let scalars = (0..count).map(|_| r.i16()).collect::<Result<_>>()?;
        shapes.push(MorphShape { id, name, offsets, scalars });
    }
    Ok(Morphs { scale, shapes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(data: &mut Vec<u8>, values: &[u32]) {
        data.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }

    /// A valid MDLV0017 model: one static mesh with one vertex.
    /// Field offsets: mesh count at 17, bounds at 45, vertex block at 77.
    fn model() -> Vec<u8> {
        let mut data = b"MDLV0017\0".to_vec();
        words(&mut data, &[0x0000_000F, 1, 1]); // flags, one group, one mesh
        data.extend(b"materials/test.json\0");
        words(&mut data, &[0, 0, 0, 0, 0, 0, 0, 0x0000_000F, 48]); // mesh flags, bounds, vertex flags, block size
        data.extend([0; 48]); // one vertex
        words(&mut data, &[0]); // no index
        data.push(0); // the model's last zero byte
        data
    }

    /// A valid MDLV0021 puppet: one skinned mesh with one triangle, and one bone. The bone
    /// matrix starts at the returned offset.
    fn puppet() -> (Vec<u8>, usize) {
        let mut data = b"MDLV0021\0".to_vec();
        words(&mut data, &[0x0180_0009, 1, 1]); // flags, one group, one mesh
        data.extend(b"materials/test.json\0");
        words(&mut data, &[0]); // the mesh flags
        words(&mut data, &[0; 6]); // the bounds
        words(&mut data, &[0x0180_000F, 80]); // the vertex format, the vertex block size
        let mut vertex = Vec::new();
        words(&mut vertex, &[0; 6]); // the position, the normal
        words(&mut vertex, &[0; 4]); // the tangent
        words(&mut vertex, &[0; 4]); // the bone indices
        vertex.extend(1.0_f32.to_le_bytes()); // the weights: one bone at full weight
        vertex.extend([0; 12]);
        words(&mut vertex, &[0; 2]); // the uv
        data.extend(&vertex);
        words(&mut data, &[6]); // the index block size
        data.extend([0; 6]); // one triangle
        data.extend([0, 1]); // no auxiliary positions, one bone range
        words(&mut data, &[16, 0, 0, 0, 3]); // the bone range table
        // The skeleton: one bone, then the tables that follow it.
        let mut skeleton = Vec::new();
        words(&mut skeleton, &[1]); // one bone
        skeleton.extend(b"bone\0");
        words(&mut skeleton, &[0]); // a reserved word
        skeleton.extend((-1i32).to_le_bytes()); // no parent
        words(&mut skeleton, &[64]); // the matrix size
        let matrix_at = skeleton.len();
        words(&mut skeleton, &[0; 16]); // the matrix
        skeleton.extend(b"\0"); // the metadata
        skeleton.extend([0; 2]); // no target
        skeleton.extend([0; 5]); // reserved
        skeleton.extend([0; 2]); // no auxiliary record
        skeleton.extend([0; 2]); // no group
        skeleton.extend([0; 3]); // the three flags
        let at = data.len() + b"MDLS0004\0".len() + 4 + matrix_at;
        let end = data.len() + b"MDLS0004\0".len() + 4 + skeleton.len();
        data.extend(b"MDLS0004\0");
        words(&mut data, &[end as u32]);
        data.extend(&skeleton);
        data.push(0); // the model's last zero byte
        (data, at)
    }

    #[test]
    fn mdlv0023_mesh_reads_mask_texture_and_both_bone_lists() {
        let mut data = b"materials/example.json\0".to_vec();
        // Mesh flags, bounds, vertex format and a single 80-byte skinned vertex.
        words(&mut data, &[0, 0, 0, 0, 0, 0, 0, 0x0180_000F, 80]);
        words(&mut data, &[0; 14]);
        words(&mut data, &[1.0_f32.to_bits(), 0, 0, 0, 0, 0]);
        // One triangle (all indices zero), no auxiliary positions, one bone range.
        words(&mut data, &[6]);
        data.extend([0; 6]);
        data.extend([0, 1]);
        words(&mut data, &[16, 7, 0, 0, 3]);
        // One clipping mask with independently ordered source and destination bone lists.
        words(&mut data, &[1, 9, 0]);
        data.extend(b"masks/example\0");
        words(&mut data, &[0, 2, 7, 3, 3, 9, 4, 2]);

        let mut reader = Reader::new(&data);
        let result = mesh(&mut reader, 23, true).unwrap();
        assert_eq!(result.clip_masks, [ClipMask {
            id: 9, texture: "masks/example".into(), sources: vec![7, 3], clipped: vec![9, 4, 2],
        }]);
        assert!(reader.is_empty());
    }

    /// Regression guard for the track key path: a declared frame count with no key bytes behind
    /// it must end as a clean error, with the vector reserved through `reserved()` only. Not a
    /// red-green proof: the old `collect()` path did not pre-reserve from the size hint on
    /// current rustc (the test passes on the unfixed baseline too). The red-green proofs for
    /// reservation bounds live in tests/hostile_counters.rs, under a memory cap.
    #[test]
    fn animation_key_tracks_do_not_reserve_more_than_the_input_holds() {
        let frame_count: u32 = 119_304_647; // 4 294 967 292 bytes of keys = 4 GiB reserved
        let mut data = Vec::new();
        words(&mut data, &[1, 7, 0]); // one animation, its id, a reserved word
        data.extend(b"a\0m\0"); // name, mode
        data.extend(60.0_f32.to_le_bytes());
        words(&mut data, &[frame_count - 1, 0, 1]); // intervals, a reserved word, one bone track
        words(&mut data, &[0, frame_count * 36]); // track header: a reserved word, the byte size
        // (the keys themselves are missing)
        let mut reader = Reader::new(&data);
        assert!(animations(&mut reader, 1, 0, "MDLA0006").is_err());
    }

    /// The bounds drive the shadow box and the normal matrix of the 3D pass: a NaN there
    /// poisons the whole pass, so the model is refused like a model with a NaN uv.
    #[test]
    fn a_model_with_non_finite_bounds_is_rejected() {
        let mut data = model();
        data[45..49].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// A position that is not a number lands in the projection matrix and the shadow
    /// matrices: the 3D pass is then poisoned and the layer is never drawn.
    #[test]
    fn a_model_with_a_non_finite_position_is_rejected() {
        let mut data = model();
        data[77..81].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The normal and the tangent feed the same matrices as the position.
    #[test]
    fn a_model_with_a_non_finite_normal_or_tangent_is_rejected() {
        let mut data = model();
        data[89..93].copy_from_slice(&f32::NAN.to_le_bytes()); // the normal
        assert!(Model::parse(&data).is_err());
        let mut data = model();
        data[101..105].copy_from_slice(&f32::NAN.to_le_bytes()); // the tangent
        assert!(Model::parse(&data).is_err());
    }

    /// The bone matrix is the skinning matrix of the 3D pass: a NaN there poisons the pass
    /// as a NaN in the bounds does.
    #[test]
    fn a_model_with_a_non_finite_bone_matrix_is_rejected() {
        let (mut data, at) = puppet();
        data[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let (mut data, at) = puppet();
        data[at + 4..at + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    #[test]
    fn a_model_with_finite_values_is_still_accepted() {
        assert!(Model::parse(&model()).is_ok());
        assert!(Model::parse(&puppet().0).is_ok());
    }

    /// A valid MDLV0021 puppet with everything the engine reads: one bone, one skeleton
    /// target, one attachment point, one animation (the bone's track and the target's track)
    /// and the extra matrices. The offsets of the float blocks are returned, so a test can put
    /// a number that is not a number in one of them.
    struct Puppet {
        data: Vec<u8>,
        target: usize,
        attachment: usize,
        key: usize,
        extra: usize,
        opacity: usize,
        morph: usize,
    }

    /// Appends a section (its tag, the end offset and its body) and returns where the body
    /// starts in the model.
    fn push_section(data: &mut Vec<u8>, tag: &[u8], body: &[u8]) -> usize {
        let at = data.len() + tag.len() + 4;
        let end = at + body.len();
        data.extend(tag);
        words(data, &[end as u32]);
        data.extend(body);
        at
    }

    /// An image cut into a mesh without bones, as in « Racing Miku 2022 » (2776382512).
    #[test]
    fn a_legacy_mesh_without_bones_is_read() {
        let mut data = b"MDLV0013\0".to_vec();
        words(&mut data, &[MODEL_FLAT, 1, 1]);
        data.extend(b"materials/test.json\0");
        words(&mut data, &[0, 20]);
        words(&mut data, &[2f32.to_bits(), 0, 0, 0, 1f32.to_bits()]);
        words(&mut data, &[6]);
        data.extend([0; 6]);
        assert!(Model::parse(&data).is_err(), "the final zero is missing");
        data.push(0);
        let m = Model::parse(&data).unwrap();
        assert!(!m.is_puppet());
        assert_eq!(m.meshes[0].format, VertexFormat::Flat);
        assert_eq!((m.meshes[0].vertices[0].position, m.meshes[0].vertices[0].uv), ([2.0, 0.0, 0.0], [0.0, 1.0]));
        data[9..13].copy_from_slice(&MODEL_STATIC.to_le_bytes());
        assert!(Model::parse(&data).is_err(), "no other layout is known");
    }

    #[test]
    fn legacy_tracks_skip_event_metadata_and_accept_only_zero_padding() {
        let mut data = b"MDLV0013\0".to_vec();
        words(&mut data, &[MODEL_PUPPET, 1, 1]);
        data.extend(b"materials/test.json\0");
        words(&mut data, &[0, 52]);
        words(&mut data, &[0; 7]);
        words(&mut data, &[1f32.to_bits(), 0, 0, 0, 0, 0, 0]);
        let mut skeleton = Vec::new();
        words(&mut skeleton, &[1]);
        skeleton.extend(b"root\0");
        words(&mut skeleton, &[1, u32::MAX, 64]);
        for i in 0..16 {
            words(&mut skeleton, &[if i % 5 == 0 { 1f32.to_bits() } else { 0 }]);
        }
        skeleton.push(0);
        push_section(&mut data, b"MDLS0001\0", &skeleton);
        let mut tracks = Vec::new();
        words(&mut tracks, &[2]);
        for id in [1, 2] {
            words(&mut tracks, &[id, 0]);
            tracks.extend(b"test\0loop\0");
            words(&mut tracks, &[30f32.to_bits(), 1, 0, 1, 0, 72]);
            for x in [0f32, 3.0] {
                words(&mut tracks, &[x.to_bits(), 0, 0, 0, 0, 0, 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits()]);
            }
            words(&mut tracks, &[1, 0]);
            tracks.extend(b"{}\0");
        }
        push_section(&mut data, b"MDLA0001\0", &tracks);
        assert!(Model::parse(&data).is_err());
        data.push(0);
        let m = Model::parse(&data).unwrap();
        assert_eq!(m.meshes[0].format, VertexFormat::FlatSkinned);
        assert_eq!(m.animations[1].tracks[0][1][0], 3.0);
        data.resize(1024, 0);
        assert!(Model::parse(&data).is_ok());
        data[999] = 1;
        assert!(Model::parse(&data).is_err());
        data.truncate(400);
        assert!(Model::parse(&data).is_err());
    }

    fn puppet_with_sections() -> Puppet {
        let mut data = b"MDLV0021\0".to_vec();
        words(&mut data, &[0x0180_0009, 1, 1]); // flags, one group, one mesh
        data.extend(b"materials/test.json\0");
        words(&mut data, &[0]); // the mesh flags
        words(&mut data, &[0; 6]); // the bounds
        words(&mut data, &[0x0180_000F, 80]); // the vertex format, the vertex block size
        let mut vertex = Vec::new();
        words(&mut vertex, &[0; 6]); // the position, the normal
        words(&mut vertex, &[0; 4]); // the tangent
        words(&mut vertex, &[0; 4]); // the bone indices
        vertex.extend(1.0_f32.to_le_bytes()); // the weights: one bone at full weight
        vertex.extend([0; 12]);
        words(&mut vertex, &[0; 2]); // the uv
        data.extend(&vertex);
        words(&mut data, &[6]); // the index block size
        data.extend([0; 6]); // one triangle
        data.extend([0, 1]); // no auxiliary positions, one bone range
        words(&mut data, &[16, 0, 0, 0, 3]); // the bone range table
        // The skeleton: one bone, one target, then the tables that follow them.
        let mut skeleton = Vec::new();
        words(&mut skeleton, &[1]); // one bone
        skeleton.extend(b"bone\0");
        words(&mut skeleton, &[0]); // a reserved word
        skeleton.extend((-1i32).to_le_bytes()); // no parent
        words(&mut skeleton, &[64]); // the matrix size
        words(&mut skeleton, &[0; 16]); // the bone matrix
        skeleton.extend(b"\0"); // the metadata
        skeleton.extend(1u16.to_le_bytes()); // one target
        skeleton.extend(b"target\0");
        words(&mut skeleton, &[0]); // the bone it drives
        words(&mut skeleton, &[0]); // a reserved word
        let target = skeleton.len();
        words(&mut skeleton, &[0; 16]); // the target matrix
        skeleton.extend([0; 5]); // reserved
        skeleton.extend(0u16.to_le_bytes()); // no auxiliary record
        skeleton.extend(0u16.to_le_bytes()); // no group
        skeleton.extend([0; 3]); // the three flags
        let skeleton_at = push_section(&mut data, b"MDLS0004\0", &skeleton);
        // The attachment points.
        let mut attachments = Vec::new();
        attachments.extend(1u16.to_le_bytes()); // one attachment
        attachments.extend(0u16.to_le_bytes()); // the bone it follows
        attachments.extend(b"attach\0");
        let attachment = attachments.len();
        words(&mut attachments, &[0; 16]); // the attachment matrix
        let attachments_at = push_section(&mut data, b"MDAT0001\0", &attachments);
        // One animation: the bone's track, then the target's track.
        let mut animation = Vec::new();
        words(&mut animation, &[1]); // one animation
        words(&mut animation, &[7]); // its id
        words(&mut animation, &[0]); // a reserved word
        animation.extend(b"anim\0");
        animation.extend(b"loop\0");
        animation.extend(30.0_f32.to_le_bytes()); // the frame rate
        words(&mut animation, &[1]); // the intervals: two frames
        words(&mut animation, &[0]); // a reserved word
        words(&mut animation, &[1]); // one bone track
        words(&mut animation, &[0]); // a reserved word
        words(&mut animation, &[72]); // the track size: two frames of nine floats
        let key = animation.len();
        words(&mut animation, &[0; 18]); // the two keys
        words(&mut animation, &[0]); // a reserved word
        words(&mut animation, &[72]); // the target track
        words(&mut animation, &[0; 18]);
        animation.extend([0; 4]); // reserved
        animation.push(1); // one opacity track
        words(&mut animation, &[0]); // a reserved word
        words(&mut animation, &[8]); // the track size: two frames of one float
        let opacity = animation.len();
        words(&mut animation, &[0; 2]); // the two opacity values
        animation.push(0); // no morph group
        animation.extend([0; 24]); // reserved
        animation.push(0); // no second float track
        animation.extend([0; 4]); // reserved
        let animation_at = push_section(&mut data, b"MDLA0006\0", &animation);
        // The extra matrices.
        let mut extra = Vec::new();
        words(&mut extra, &[64]); // the size: one bone
        let extra_rel = extra.len();
        words(&mut extra, &[0; 16]); // the extra matrix
        let extra_at = push_section(&mut data, b"MDLE0002\0", &extra);
        // The morph shapes: no shape, but a scale.
        let mut morph = Vec::new();
        morph.extend(0u16.to_le_bytes()); // no shape
        let morph_rel = morph.len();
        morph.extend(0.0_f32.to_le_bytes()); // the scale
        words(&mut morph, &[0]); // no morph slot
        let morph_at = push_section(&mut data, b"MDMP0001\0", &morph);
        data.push(0); // the model's last zero byte
        Puppet {
            data,
            target: skeleton_at + target,
            attachment: attachments_at + attachment,
            key: animation_at + key,
            extra: extra_at + extra_rel,
            opacity: animation_at + opacity,
            morph: morph_at + morph_rel,
        }
    }

    /// The animation key replaces the bone matrix while the animation plays
    /// (`puppet.rs`): a NaN there poisons the skinning as a NaN in the bone matrix does.
    #[test]
    fn a_model_with_a_non_finite_animation_key_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.key..p.key + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.key..p.key + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The attachment matrix places the layers attached to a bone: a NaN there poisons their
    /// transform as a NaN in the bone matrix does.
    #[test]
    fn a_model_with_a_non_finite_attachment_matrix_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.attachment..p.attachment + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.attachment..p.attachment + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The extra matrices are the bone matrices of a second skinning: a NaN there poisons it
    /// as a NaN in the bone matrix does.
    #[test]
    fn a_model_with_a_non_finite_extra_matrix_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.extra..p.extra + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.extra..p.extra + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The skeleton target is the matrix of a bone the animation drives: a NaN there poisons
    /// the skinning as a NaN in the bone matrix does.
    #[test]
    fn a_model_with_a_non_finite_target_matrix_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.target..p.target + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.target..p.target + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The opacity of a bone's part decides what is drawn: a value that is not a number there is
    /// not a decision.
    #[test]
    fn a_model_with_a_non_finite_opacity_value_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.opacity..p.opacity + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.opacity..p.opacity + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }

    /// The morph scale multiplies the offsets of the shapes into the vertex positions.
    #[test]
    fn a_model_with_a_non_finite_morph_scale_is_rejected() {
        let p = puppet_with_sections();
        let error = Model::parse(&p.data).err();
        assert!(error.is_none(), "the witness model must parse: {error:?}");
        let mut data = p.data.clone();
        data[p.morph..p.morph + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Model::parse(&data).is_err());
        let mut data = p.data.clone();
        data[p.morph..p.morph + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Model::parse(&data).is_err());
    }
}

