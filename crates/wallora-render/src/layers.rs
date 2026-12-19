//! Turns a scene into a flat list of textured quads (image layers only, no effects yet).

use crate::assets::{Assets, Meter};
use crate::diagnostics::{Bounds, Cover};
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use wallora_formats::tex::{Encoding, Texture};
use wallora_scene::{live::as_vec3, Live, Object, ObjectKind, Scene, UserValues};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Translucent,
    Additive,
    /// Particles that refract: the background under them is multiplied by their colour
    /// (engine `REFRACT` combo; the distortion itself is not done yet).
    Refract,
    /// Refracting particle of an additive material: the engine adds `colour × background`, so the
    /// background is multiplied by `1 + alpha × colour` (only ever brighter).
    RefractAdditive,
}

/// Decoded image ready for upload, plus the useful area (in 0..1) inside it.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub uv: [f32; 4],
    /// Sprite-sheet frames: texture region and duration in seconds (empty for a still image).
    pub frames: Vec<([f32; 4], f32)>,
    /// Engine pixel format code (`TEXnFORMAT`): 8 = RG88, 9 = R8 need converting by the shader.
    pub format: u32,
    /// The texture asks for its edges to be clamped (`ClampUVs`, flag 2) rather than repeated:
    /// sampling past an edge must not bring the opposite edge in (thin lines along layer borders).
    pub clamp: bool,
}

/// One pass of an effect, fully resolved (material + effect file + scene overrides).
#[derive(Debug, Clone)]
pub struct EffectPass {
    pub shader: String,
    pub blend: Blend,
    pub combos: BTreeMap<String, i64>,
    pub constants: BTreeMap<String, Json>,
    /// Texture slot → `previous`, a render target name (`_rt_…`) or a texture name.
    pub textures: BTreeMap<u32, String>,
    /// Render target written; `None` = the layer's ping-pong buffer (becomes `previous`).
    pub target: Option<String>,
    /// `"command": "copy"` pass: copies this render target into `target` (no shader).
    pub copy_from: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EffectChain {
    pub file: String,
    /// Index in the layer's effect list, including effects currently hidden.
    pub index: usize,
    /// Extra render targets: name and size divisor.
    pub fbos: Vec<Fbo>,
    pub passes: Vec<EffectPass>,
}

/// A render target an effect declares: name, size divisor, and whether it holds floats
/// (`rg1616f`, `rgba16161616f`…: signed or over-1 values such as offsets and HDR light).
#[derive(Debug, Clone)]
pub struct Fbo {
    pub name: String,
    pub scale: f32,
    pub float: bool,
    pub unique: bool,
}

pub struct Quad {
    pub name: String,
    /// Scene object id (other layers read this layer's result as `_rt_imageLayerComposite_<id>_a`).
    pub id: i64,
    pub object_index: usize,
    /// A hidden layer kept only because another layer's effect reads its result
    /// (`_rt_imageLayerComposite_<id>_a`): rendered off screen first, never drawn in the scene.
    pub offscreen: bool,
    /// Composition layer: its content is the scene drawn so far under it (`_rt_FullFrameBuffer`),
    /// run through its effects and put back.
    pub passthrough: bool,
    /// For a composition layer: start from the scene under it (`copybackground`, default) or from
    /// nothing (only what is drawn into it, e.g. by scripts).
    pub copy_background: bool,
    /// Corners in scene pixels (y up): bottom-left, bottom-right, top-right, top-left.
    pub corners: [[f32; 2]; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub blend: Blend,
    /// Index into `Layers::images`.
    pub image: usize,
    /// Material: shader name, combos, other texture slots (slot → image), shader constants.
    pub shader: String,
    pub combos: BTreeMap<String, i64>,
    pub textures: Vec<(u32, usize)>,
    pub constants: BTreeMap<String, Json>,
    /// Object transform (scene pixels, y up) and quad size.
    pub transform: [f32; 6],
    pub size: [f32; 2],
    pub effects: Vec<EffectChain>,
    /// Particle layer: sprites to draw with `image` (instead of the quad).
    pub sprites: Option<Vec<crate::particles::Sprite>>,
    /// Puppet: the posed mesh, drawn into a picture of the layer's size that replaces `image`.
    pub puppet: Option<std::sync::Arc<crate::puppet::PuppetMesh>>,
    /// A layer made by a script: its triangles, drawn into the scene instead of the quad.
    pub meshes: Vec<MeshDraw>,
    /// Triangles of script layers parented to this one (`setParent`), drawn into this
    /// composition layer's own picture, in its local space.
    pub children: Vec<MeshDraw>,
}

/// Triangles from a script model (`thisScene.createModelData`), with their material.
#[derive(Clone)]
pub struct MeshDraw {
    pub name: String,
    pub shader: String,
    pub combos: BTreeMap<String, i64>,
    pub blend: Blend,
    /// Texture slots from the material: loaded pictures, and render targets by name.
    pub textures: Vec<(u32, usize)>,
    pub targets: Vec<(u32, String)>,
    pub constants: BTreeMap<String, Json>,
    pub format: Vec<wallora_scene::VertexAttribute>,
    pub vertices: Arc<Vec<f32>>,
    pub indices: Arc<Vec<u16>>,
    /// Model matrix (column-major, scene pixels y up): origin, angles, scale of the layer.
    pub model: [f32; 16],
    pub color: [f32; 4],
    /// Depth buffer and culling (models of 3D scenes).
    pub raster: crate::material::Raster,
    /// A `perspective: true` layer of an orthogonal scene: its place in the scene, where the
    /// player draws it among the flat layers. `usize::MAX` for every other mesh.
    pub order: usize,
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    pub clear: [f32; 3],
    pub images: Vec<Arc<Image>>,
    pub quads: Vec<Quad>,
    /// Objects not drawn yet, with the reason (for reports).
    pub skipped: Vec<(String, &'static str)>,
    pub visibility: Vec<bool>,
    pub ignored: Vec<(usize, &'static str)>,
    /// 3D scenes: the perspective pass drawn after the layers.
    pub scene3d: Option<crate::scene3d::Scene3d>,
}

/// 2D affine transform `[a, b, c, d, tx, ty]`: x' = a x + c y + tx, y' = b x + d y + ty.
pub type Affine = [f32; 6];

fn mul(p: &Affine, l: &Affine) -> Affine {
    [
        p[0] * l[0] + p[2] * l[1],
        p[1] * l[0] + p[3] * l[1],
        p[0] * l[2] + p[2] * l[3],
        p[1] * l[2] + p[3] * l[3],
        p[0] * l[4] + p[2] * l[5] + p[4],
        p[1] * l[4] + p[3] * l[5] + p[5],
    ]
}

fn apply(m: &Affine, x: f32, y: f32) -> [f32; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

fn vec3(l: &Option<Live>, user: &UserValues, default: [f32; 3]) -> [f32; 3] {
    l.as_ref().and_then(|l| l.vec3(user)).unwrap_or(default)
}

/// The box a puppet's posed mesh covers, layer-centred (`[min x, min y]`, `[max x, max y]`),
/// never smaller than the layer itself (`hw`, `hh`: its half-size).
fn mesh_reach(positions: &[[f32; 2]], hw: f32, hh: f32) -> ([f32; 2], [f32; 2]) {
    positions.iter().filter(|p| p[0].is_finite() && p[1].is_finite()).fold(([-hw, -hh], [hw, hh]), |([x0, y0], [x1, y1]), p| {
        ([x0.min(p[0]), y0.min(p[1])], [x1.max(p[0]), y1.max(p[1])])
    })
}

pub(crate) fn blend_of(pass: &Json) -> Blend {
    match pass.get("blending").and_then(Json::as_str) {
        Some("additive") => Blend::Additive,
        Some("normal") | Some("disabled") => Blend::Normal,
        _ => Blend::Translucent,
    }
}

pub(crate) fn json_map(v: Option<&Json>) -> BTreeMap<String, Json> {
    v.and_then(Json::as_object).map(|m| m.clone().into_iter().collect()).unwrap_or_default()
}

fn effects(o: &Object, assets: &Assets, user: &UserValues, skipped: &mut Vec<(String, &'static str)>) -> Vec<EffectChain> {
    let mut out = Vec::new();
    // Debugging aid: WALLORA_SKIP_EFFECTS=name1,name2 leaves out effects whose file contains a name.
    let skip = std::env::var("WALLORA_SKIP_EFFECTS").unwrap_or_default();
    for (index, e) in o.effects.iter().enumerate() {
        if !e.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true) {
            continue;
        }
        if skip.split(',').any(|n| !n.is_empty() && e.file.contains(n)) {
            continue;
        }
        let Some(def) = assets.json(&e.file) else {
            skipped.push((format!("{} / {}", o.name, e.file), "effect file missing"));
            continue;
        };
        let fbos = def
            .get("fbos")
            .and_then(Json::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|f| {
                        Some(Fbo {
                            name: f.get("name")?.as_str()?.to_string(),
                            scale: f.get("scale").and_then(Json::as_f64).unwrap_or(1.0) as f32,
                            float: f.get("format").and_then(Json::as_str).is_some_and(|x| x.ends_with('f')),
                            unique: f.get("unique").and_then(Json::as_bool).unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut passes = Vec::new();
        // The scene's per-pass settings list only the passes with a material (motionblur: 2 for
        // accumulation, copy, combine).
        let mut i = 0;
        for p in def.get("passes").and_then(Json::as_array).into_iter().flatten() {
            if p.get("command").and_then(Json::as_str) == Some("copy") {
                let name = |k: &str| p.get(k).and_then(Json::as_str).map(str::to_string);
                if let (Some(source), Some(target)) = (name("source"), name("target")) {
                    passes.push(EffectPass {
                        shader: String::new(),
                        blend: Blend::Normal,
                        combos: BTreeMap::new(),
                        constants: BTreeMap::new(),
                        textures: BTreeMap::new(),
                        target: Some(target),
                        copy_from: Some(source),
                    });
                } else {
                    assets.issue("effect", &e.file, "copy pass is missing its source or target");
                }
                continue;
            }
            i += 1;
            let i = i - 1;
            let Some(mat) = p.get("material").and_then(Json::as_str).and_then(|m| assets.json(m)) else {
                assets.issue("effect", &e.file, "pass material missing or unreadable");
                continue;
            };
            let Some(mp) = mat.get("passes").and_then(|l| l.get(0)) else {
                assets.issue("effect", &e.file, "pass material has no passes");
                continue;
            };
            let over = e.passes.get(i);
            let mut textures = BTreeMap::new();
            for (slot, t) in mp.get("textures").and_then(Json::as_array).into_iter().flatten().enumerate() {
                if let Some(n) = t.as_str() {
                    textures.insert(slot as u32, n.to_string());
                }
            }
            if let Some(over) = over {
                for (slot, t) in over.textures.iter().enumerate() {
                    if let Some(n) = t {
                        textures.insert(slot as u32, n.clone());
                    }
                }
            }
            for b in p.get("bind").and_then(Json::as_array).into_iter().flatten() {
                if let (Some(n), Some(i)) = (b.get("name").and_then(Json::as_str), b.get("index").and_then(Json::as_u64)) {
                    textures.insert(i as u32, n.to_string());
                }
            }
            textures.entry(0).or_insert_with(|| "previous".to_string());
            let mut combos: BTreeMap<String, i64> =
                json_map(mp.get("combos")).into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect();
            let mut constants = json_map(mp.get("constantshadervalues"));
            if let Some(over) = over {
                combos.extend(over.combos.clone());
                constants.extend(over.constantshadervalues.iter().map(|(k, l)| (k.clone(), l.resolve(user))));
            }
            if let Some(scripted) = e.scripted_materials.get(&i) {
                constants.extend(scripted.clone());
            }
            // Wallora's own X-ray radius setting, over the author's.
            if wallora_scene::xray::is_xray(&e.file)
                && let Some(size) = wallora_scene::xray::scaled_size(constants.get("size"), user)
            {
                constants.insert("size".into(), size);
            }
            passes.push(EffectPass {
                shader: mp.get("shader").and_then(Json::as_str).unwrap_or_default().to_string(),
                blend: blend_of(mp),
                combos,
                constants,
                textures,
                target: p.get("target").and_then(Json::as_str).map(str::to_string),
                copy_from: None,
            });
        }
        out.push(EffectChain { file: e.file.clone(), index, fbos, passes });
    }
    out
}

/// View of a scene camera object (`"camera": "default"`): zoom (keyframes allowed) around the
/// screen centre, then its origin. `None` without a visible camera object.
fn camera_view(scene: &Scene, user: &UserValues, (w, h): (u32, u32), time: f32) -> Option<Affine> {
    let o = scene.objects.iter().find(|o| o.other.contains_key("camera"))?;
    if !o.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true) {
        return None;
    }
    let zoom = o
        .other
        .get("zoom")
        .map(|z| serde_json::from_value::<Live>(z.clone()).map(|l| l.animated(user, time as f64)).unwrap_or_else(|_| z.clone()))
        .and_then(|z| wallora_scene::live::as_f32(&z))
        .unwrap_or(1.0)
        .max(1e-3);
    // The origin is a shift of the picture in screen pixels (0 0 = centred), applied after the zoom:
    // a camera that zooms in on a face (3521337568 Lucy) or out of a framed portrait (3841310696).
    let [x, y, _] = vec3(&o.origin, user, [0.0; 3]);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    Some([zoom, 0.0, 0.0, zoom, cx - cx * zoom - x, cy - cy * zoom - y])
}

fn local(o: &Object, user: &UserValues) -> Affine {
    let [x, y, _] = vec3(&o.origin, user, [0.0; 3]);
    let [sx, sy, _] = vec3(&o.scale, user, [1.0; 3]);
    let [_, _, rz] = vec3(&o.angles, user, [0.0; 3]);
    let (s, c) = rz.sin_cos();
    [c * sx, s * sx, -s * sy, c * sy, x, y]
}

/// Decodes a texture; a video texture (an MP4 file in its first mip) gives the frame at `time` seconds.
pub fn decode_texture(bytes: &[u8], time: f32) -> Result<Image, String> {
    let t = Texture::parse(bytes).map_err(|e| e.to_string())?;
    let mip = t.images.first().and_then(|m| m.first()).ok_or("no image")?;
    if t.is_video() {
        let data = mip.data().map_err(|e| e.to_string())?;
        let (width, height, rgba) = crate::video::Video::from_bytes(&data)?.frame_at(time as f64)?;
        return Ok(Image { width, height, rgba, uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false });
    }
    let decode = |mip: &wallora_formats::tex::Mip<'_>| -> Result<(u32, u32, Vec<u8>), String> {
        Ok(match t.encoding {
            Encoding::Raw => (mip.width, mip.height, mip.rgba(t.format).map_err(|e| e.to_string())?),
            Encoding::FreeImage(_) => {
                let data = mip.data().map_err(|e| e.to_string())?;
                let img = image::load_from_memory(&data).map_err(|e| e.to_string())?.to_rgba8();
                (img.width(), img.height(), img.into_raw())
            }
        })
    };
    let (sheet_w, sheet_h, first) = decode(mip)?;
    // An animation spread over several sheets (GIF imports: one image per sheet, each frame names
    // its sheet): the sheets are laid out in a grid in one picture, top to bottom then left to
    // right, within the GPU's size limit; frames of sheets that do not fit are left out.
    let wanted = t.animation.as_ref().map_or(1, |a| a.frames.iter().map(|f| f.image as usize + 1).max().unwrap_or(1)).min(t.images.len());
    let per_column = (MAX_SIDE / sheet_h.max(1)).max(1) as usize;
    let columns = wanted.div_ceil(per_column).min((MAX_SIDE / sheet_w.max(1)).max(1) as usize);
    let sheets = wanted.min(per_column * columns);
    let rows = sheets.min(per_column);
    let (width, height) = (sheet_w * columns as u32, sheet_h * rows as u32);
    let place = |i: usize| ((i / per_column) as u32 * sheet_w, (i % per_column) as u32 * sheet_h);
    let mut placed = 1;
    let rgba = if sheets == 1 {
        first
    } else {
        let mut rgba = vec![0u8; width as usize * height as usize * 4];
        let mut copy = |i: usize, px: &[u8]| {
            let (x0, y0) = place(i);
            for row in 0..sheet_h as usize {
                let src = &px[row * sheet_w as usize * 4..][..sheet_w as usize * 4];
                let at = ((y0 as usize + row) * width as usize + x0 as usize) * 4;
                rgba[at..at + src.len()].copy_from_slice(src);
            }
        };
        copy(0, &first);
        for (i, img) in t.images.iter().enumerate().take(sheets).skip(1) {
            let Some(m) = img.first() else { break };
            let (w, h, px) = decode(m)?;
            if w != sheet_w || h != sheet_h {
                break;
            }
            copy(i, &px);
            placed += 1;
        }
        rgba
    };
    let (iw, ih) = t.image_size;
    let mut uv = [0.0, 0.0, (iw as f32 / width as f32).min(1.0), (ih as f32 / height as f32).min(1.0)];
    // Sprite sheet: keep every frame, show the first one on still layers.
    let frames: Vec<([f32; 4], f32)> = t
        .animation
        .as_ref()
        .map(|a| {
            a.frames
                .iter()
                .filter(|f| (f.image as usize) < placed)
                .map(|f| {
                    let (w, h) = (width as f32, height as f32);
                    let (sx, sy) = place(f.image as usize);
                    let (x, y) = (f.x + sx as f32, f.y + sy as f32);
                    ([x / w, y / h, (x + f.width) / w, (y + f.height) / h], f.duration)
                })
                .collect()
        })
        .unwrap_or_default();
    // Frames that last no time at all (all durations 0: leftovers, 1513384165) are not an animation:
    // the layer shows the whole image. Particles still pick their frames from them.
    if let Some(f) = frames.first().filter(|_| frames.iter().any(|f| f.1 > 0.0)) {
        uv = f.0;
    }
    let format = if matches!(t.encoding, Encoding::Raw) { t.format.code() } else { 0 };
    Ok(Image { width, height, rgba, uv, frames, format, clamp: t.flags & wallora_formats::tex::flags::CLAMP_UVS != 0 })
}

const WHITE: &str = "\0white";

/// Texture name of a picture the user chose (`scenetexture` property): prefix + absolute path.
const USER_FILE: &str = "\0userfile:";

/// The texture of `slot` in a material pass: the user's picture when the pass names a
/// `scenetexture` property for it (`usertextures`) and that property holds an existing file.
pub(crate) fn pass_texture(pass: &Json, slot: usize, user: &UserValues) -> Option<String> {
    let property = pass.get("usertextures")?.get(slot)?.as_str()?;
    let path = user.get(property)?.as_str()?.trim();
    (!path.is_empty() && std::path::Path::new(path).is_file()).then(|| format!("{USER_FILE}{path}"))
}

/// Largest picture side the sheets of an animation are combined into (common GPU limit).
const MAX_SIDE: u32 = 16_384;

/// The sprite-sheet frame shown at `time` seconds (the animation loops); None for a still image,
/// and for frames that last no time at all.
pub(crate) fn frame_at(frames: &[([f32; 4], f32)], time: f32) -> Option<[f32; 4]> {
    let total: f32 = frames.iter().map(|f| f.1.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut t = time.rem_euclid(total);
    for f in frames {
        if t < f.1 {
            return Some(f.0);
        }
        t -= f.1.max(0.0);
    }
    frames.last().map(|f| f.0)
}

/// A value kept in `Object::other`, with its user binding resolved.
fn other(o: &Object, key: &str, user: &UserValues) -> Option<Json> {
    let v = o.other.get(key)?;
    Some(serde_json::from_value::<Live>(v.clone()).map(|l| l.resolve(user)).unwrap_or_else(|_| v.clone()))
}

fn other_f32(o: &Object, key: &str, user: &UserValues, d: f32) -> f32 {
    other(o, key, user).and_then(|v| v.as_f64().map(|x| x as f32).or_else(|| as_vec3(&v).map(|x| x[0]))).unwrap_or(d)
}

/// A text layer: rasterised once, then placed like an image (material genericimage4, effects).
fn text_layer(o: &Object, assets: &Assets, user: &UserValues, cache: &mut Cache, m: Affine) -> Result<Quad, &'static str> {
    let text = match o.text.as_ref().map(|l| l.resolve(user)) {
        Some(Json::String(s)) => s,
        Some(Json::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    let font_name = other(o, "font", user).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let size = o.size.as_ref().and_then(|l| as_vec3(&l.resolve(user))).or_else(|| other(o, "size", user).and_then(|v| as_vec3(&v))).ok_or("text without size")?;
    let padding = other_f32(o, "padding", user, 0.0).max(0.0);
    let shadow = other(o, "dropshadow", user).and_then(|v| v.as_bool()).unwrap_or(false).then(|| {
        let off = other(o, "dropshadowoffset", user).and_then(|v| as_vec3(&v)).unwrap_or([0.0; 3]);
        crate::text::Shadow {
            color: other(o, "dropshadowcolor", user).and_then(|v| as_vec3(&v)).unwrap_or([0.0; 3]),
            // Scene y goes up, picture y goes down.
            offset: [off[0], -off[1]],
            opacity: other_f32(o, "dropshadowopacity", user, 1.0),
            size: other_f32(o, "dropshadowsize", user, 1.0),
        }
    });
    let layout = crate::text::Layout {
        text: &text,
        points: other_f32(o, "pointsize", user, 32.0),
        size: [size[0], size[1]],
        padding,
        halign: crate::text::Align::horizontal(other(o, "horizontalalign", user).as_ref().and_then(Json::as_str).unwrap_or("center")),
        valign: crate::text::Align::vertical(other(o, "verticalalign", user).as_ref().and_then(Json::as_str).unwrap_or("center")),
        shadow,
        fit: !other(o, "limitwidth", user).and_then(|v| v.as_bool()).unwrap_or(false),
        max_width: other(o, "limitwidth", user)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            .then(|| other_f32(o, "maxwidth", user, 0.0))
            .filter(|w| *w > 0.0),
        max_rows: other(o, "limitrows", user)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            .then(|| other_f32(o, "maxrows", user, 0.0).round() as usize)
            .filter(|r| *r > 0),
        ellipsis: other(o, "limituseellipsis", user).and_then(|v| v.as_bool()).unwrap_or(false),
    };
    // Rasterised once per distinct text (a clock changes once a minute).
    let key = format!(
        "{font_name}|{text}|{}|{size:?}|{padding}|{:?}|{:?}|{}|{}|{:?}|{:?}|{}",
        layout.points,
        layout.halign,
        layout.valign,
        layout.shadow.as_ref().map(|s| format!("{:?}{:?}{}{}", s.color, s.offset, s.opacity, s.size)).unwrap_or_default(),
        layout.fit,
        layout.max_width,
        layout.max_rows,
        layout.ellipsis
    );
    let image = match cache.texts.get(&key) {
        Some(&i) => i,
        None => {
            let bytes = assets.get(&font_name).map(|b| b.into_owned());
            let Some(font) = crate::text::load_font(bytes, &font_name) else {
                assets.issue("font", &font_name, "font unavailable or unreadable");
                return Err("font unreadable");
            };
            let (w, h, rgba) = crate::text::render(&font, &layout);
            let Some(i) = cache.push(Image { width: w, height: h, rgba, uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false }, assets) else {
                assets.budget_full("text", &font_name);
                return Err("memory budget full");
            };
            cache.texts.insert(key, i);
            i
        }
    };
    let (w, h) = (cache.images[image].width, cache.images[image].height);
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    // Every text, boxed (`limitwidth`) or not, is anchored at the origin by its alignment
    // (scene y goes up: a text aligned to its top hangs below the origin), so a longer text
    // grows away from that edge. It is the text's box that meets the origin; the padding (room
    // for effects) lies outside it. Checked on 2938612768: the title and the artist then start
    // exactly where the card's dashed rule starts (with the padding inside the box they were
    // 32 × 0.435 = 14 scene pixels to its right; centred on the origin they left the card).
    let pad = 2.0 * padding;
    let (dx, dy) = (layout.halign.anchor(w as f32 - pad), -layout.valign.anchor(h as f32 - pad));
    // The shift goes into the transform itself: materials place the quad from it, not from the corners.
    let m = mul(&m, &[1.0, 0.0, 0.0, 1.0, dx, dy]);
    let corners = [apply(&m, -hw, -hh), apply(&m, hw, -hh), apply(&m, hw, hh), apply(&m, -hw, hh)];
    let [r, g, b] = vec3(&o.color, user, [1.0; 3]);
    let k = o.brightness.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
    let a = o.alpha.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
    Ok(Quad {
        name: o.name.clone(),
        id: o.id,
        object_index: 0,
        offscreen: false,
        passthrough: false,
        copy_background: true,
        corners,
        uv: [0.0, 0.0, 1.0, 1.0],
        color: [r * k, g * k, b * k, a],
        blend: Blend::Translucent,
        image,
        shader: "genericimage4".into(),
        combos: BTreeMap::new(),
        textures: Vec::new(),
        constants: BTreeMap::new(),
        transform: m,
        size: [w as f32, h as f32],
        effects: effects(o, assets, user, &mut Vec::new()),
        sprites: None,
        puppet: None,
        meshes: Vec::new(),
        children: Vec::new(),
    })
}

/// What drawing a particle system needs: its picture (frames included), blend and colour gain.
pub(crate) struct ParticlePicture {
    pub image: usize,
    pub blend: Blend,
    pub overbright: f32,
    pub frames: Vec<[f32; 4]>,
    pub times: Vec<f32>,
}

/// The picture, blend and overbright of a particle system's material.
pub(crate) fn particle_picture(cache: &mut Cache, assets: &Assets, system: &crate::particles::System, time: f32) -> Result<ParticlePicture, &'static str> {
    let pass = assets
        .json(&system.material)
        .and_then(|m| m.get("passes")?.get(0).cloned())
        .ok_or("particle material missing")?;
    let blend = match pass.get("blending").and_then(Json::as_str) {
        Some("additive") => Blend::Additive,
        _ => Blend::Translucent,
    };
    let refract = pass.get("combos").and_then(|c| c.get("REFRACT")).and_then(Json::as_i64).unwrap_or(0) != 0;
    let blend = match (refract, blend) {
        (true, Blend::Additive) => Blend::RefractAdditive,
        (true, _) => Blend::Refract,
        (false, b) => b,
    };
    // g_Overbright multiplies the particle colour.
    let overbright = pass
        .get("constantshadervalues")
        .and_then(|c| c.get("ui_editor_properties_overbright").or_else(|| c.get("g_Overbright")))
        .and_then(|v| v.as_f64().or_else(|| v.get("value").and_then(Json::as_f64)))
        .unwrap_or(1.0) as f32;
    let tex = pass.get("textures").and_then(|t| t.get(0)).and_then(Json::as_str).unwrap_or(WHITE).to_string();
    let mut image = load(cache, assets, &tex, time).ok_or("particle texture unreadable")?;
    // Our sprite shader does not convert one- and two-channel textures: do what the engine's
    // ConvertTexture0Format does (R8 → white with alpha = r; RG88 → grey r with alpha = g).
    let converted_name = format!("{tex}\0converted");
    if let Some(&Some(i)) = cache.names.get(&converted_name) {
        image = i;
    } else if matches!(cache.images[image].format, 8 | 9) {
        let src = cache.images[image].clone();
        let rgba: Vec<u8> = src
            .rgba
            .as_chunks::<4>().0.iter()
            .flat_map(|p| if src.format == 9 { [255, 255, 255, p[0]] } else { [p[0], p[0], p[0], p[1]] })
            .collect();
        let converted = Image { rgba, format: 0, frames: src.frames.clone(), ..*src };
        let Some(converted) = cache.push(converted, assets) else {
            assets.budget_full("particle", &tex);
            return Err("memory budget full");
        };
        image = converted;
        cache.names.insert(converted_name, Some(image));
    }
    let img = cache.images[image].clone();
    let frames: Vec<[f32; 4]> = img.frames.iter().map(|f| f.0).collect();
    let times: Vec<f32> = img.frames.iter().map(|f| f.1).collect();
    Ok(ParticlePicture { image, blend, overbright, frames, times })
}

/// A particle system as a layer of sprites, simulated up to `time`.
#[allow(clippy::too_many_arguments)]
fn particle_layer(
    o: &Object,
    index: usize,
    def: Json,
    overrides: Option<&Json>,
    assets: &Assets,
    cache: &mut Cache,
    m: Affine,
    time: f32,
) -> Result<Quad, &'static str> {
    let system = crate::particles::System::new(def, overrides);
    let picture = particle_picture(cache, assets, &system, time)?;
    let scale = (m[0] * m[3] - m[1] * m[2]).abs().sqrt();
    let seed = (o.id as u64) << 8 ^ index as u64 ^ 0x5eed;
    let run = cache.runs.entry((o.id, index)).or_insert_with(|| crate::particles::Run::new(&system, seed));
    run.advance(&system, (system.starttime + time).max(0.0), 30.0);
    let mut sprites = system.sprites_of(&run.alive, time, &m, scale, &picture.frames, &picture.times);
    for sp in &mut sprites {
        for c in &mut sp.color[..3] {
            *c *= picture.overbright;
        }
    }
    let uv = if picture.frames.is_empty() { cache.images[picture.image].uv } else { [0.0, 0.0, 1.0, 1.0] };
    Ok(Quad {
        name: o.name.clone(),
        id: o.id,
        object_index: 0,
        offscreen: false,
        passthrough: false,
        copy_background: true,
        corners: [[0.0; 2]; 4],
        uv,
        color: [1.0; 4],
        blend: picture.blend,
        image: picture.image,
        shader: String::new(),
        combos: BTreeMap::new(),
        textures: Vec::new(),
        constants: BTreeMap::new(),
        transform: m,
        size: [0.0, 0.0],
        effects: Vec::new(),
        sprites: Some(sprites),
        puppet: None,
        meshes: Vec::new(),
        children: Vec::new(),
    })
}

/// What `Layers::build` keeps between frames for live playback: decoded pictures, video streams,
/// particle simulations, rasterised texts, parsed models. A fresh cache gives a still render.
#[derive(Default)]
pub struct Cache {
    images: Vec<Arc<Image>>,
    names: HashMap<String, Option<usize>>,
    /// Live playback: videos are streamed instead of decoded at one time.
    pub live: bool,
    videos: HashMap<usize, crate::video::Stream>,
    /// The pixels of the screens, when videos ffmpeg is slow with may be converted for them.
    /// None: every video plays as it is.
    pub screens: Option<Vec<(u32, u32)>>,
    web: Option<(usize, crate::web::Stream)>,
    pub(crate) runs: HashMap<(i64, usize), crate::particles::Run>,
    texts: HashMap<String, usize>,
    models: HashMap<String, Option<Arc<wallora_formats::mdl::Model>>>,
    /// 3D models' meshes, flattened for the GPU, by model path.
    model_meshes: HashMap<String, Option<crate::scene3d::ModelMeshes>>,
    /// Mouse pointer over the wallpaper, 0..1 from the top left; None: not over it (centre).
    pub pointer: Option<[f32; 2]>,
    /// Point the parallax camera looks at, in scene pixels (y up), smoothed between frames.
    camera: Option<[f32; 2]>,
    last_time: Option<f32>,
    /// The wallpaper whose pictures this cache holds (its number, `Assets::id`).
    wallpaper: Option<u64>,
    /// The memory budget of that wallpaper: the bytes of the pictures kept here are counted
    /// in it, and given back when they are freed.
    ram: Option<Arc<Meter>>,
}

impl Cache {
    pub fn live() -> Self {
        let mut cache = Self::default();
        cache.live = true;
        cache
    }

    /// Whether a notice is shown while a video wallpaper is converted: its sound waits too.
    pub fn converting(&self) -> bool {
        self.videos.values().any(crate::video::Stream::converting)
    }

    /// Keeps a decoded picture, if the wallpaper's memory budget allows it (None when it
    /// does not: the picture is then refused, as an unreadable texture is).
    fn push(&mut self, img: Image, assets: &Assets) -> Option<usize> {
        self.wallpaper(assets);
        let bytes = img.rgba.len() as u64;
        let meter = self.ram.as_ref().expect("the wallpaper's budget");
        if !meter.take(bytes) {
            return None;
        }
        self.images.push(Arc::new(img));
        Some(self.images.len() - 1)
    }

    /// Ties the cache to the wallpaper it holds: another wallpaper frees the pictures of the
    /// first one (their bytes go back to its budget) and the budget starts again.
    fn wallpaper(&mut self, assets: &Assets) {
        if self.wallpaper == Some(assets.id()) {
            return;
        }
        self.forget();
        self.wallpaper = Some(assets.id());
        self.ram = Some(assets.ram().clone());
    }

    /// Frees every picture the cache holds, and gives their bytes back to the budget.
    fn forget(&mut self) {
        if let Some(meter) = &self.ram {
            meter.give_back(self.images.iter().map(|i| i.rgba.len() as u64).sum());
        }
        self.images.clear();
        self.names.clear();
        self.videos.clear();
        self.web = None;
        self.texts.clear();
        self.models.clear();
        self.model_meshes.clear();
        self.runs.clear();
    }

    /// Moves every streamed video to the frame of `time`.
    fn tick(&mut self, time: f32, assets: &Assets) {
        self.wallpaper(assets);
        if let Some((i, stream)) = &mut self.web
            && let Some(image) = stream.next()
        {
            // Fixed-size Web frames always occupy the initial budget reservation.
            self.images[*i] = Arc::new(image);
        }
        for (&i, v) in &mut self.videos {
            if let Some((width, height, rgba, format)) = v.frame_at(time as f64) {
                let old = self.images[i].rgba.len() as u64;
                let new = rgba.len() as u64;
                let Some(meter) = &self.ram else { continue };
                if new > old {
                    // The new frame is bigger: it must fit in what is left of the budget.
                    if !meter.take(new - old) {
                        continue;
                    }
                } else if new < old {
                    meter.give_back(old - new);
                }
                self.images[i] = Arc::new(Image { width, height, rgba, uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format, clamp: false });
            }
        }
    }

    /// Camera parallax (as the engine does it): the camera looks at the scene centre moved towards
    /// the pointer by `cameraparallaxmouseinfluence`, eased by `cameraparallaxdelay`; each object
    /// tree then moves by (its root's origin − that point) × `cameraparallaxamount` × the root's
    /// `parallaxDepth`. Returns the point, or None when parallax is off.
    fn parallax(&mut self, scene: &Scene, user: &UserValues, size: (u32, u32), time: f32) -> Option<([f32; 2], f32)> {
        let g = |k: &str| scene.general.get(k).map(|l| l.resolve(user));
        let on = g("cameraparallax").and_then(|v| v.as_bool()).unwrap_or(false);
        let dt = self.last_time.map_or(0.0, |t| (time - t).max(0.0));
        self.last_time = Some(time);
        if !on {
            self.camera = None;
            return None;
        }
        let f = |k: &str, d: f32| g(k).and_then(|v| v.as_f64()).map_or(d, |v| v as f32);
        let (amount, delay, influence) = (f("cameraparallaxamount", 0.5), f("cameraparallaxdelay", 0.1), f("cameraparallaxmouseinfluence", 0.5));
        let (w, h) = (size.0 as f32, size.1 as f32);
        let [px, py] = self.pointer.unwrap_or([0.5, 0.5]).map(|v| v.clamp(0.0, 1.0));
        let target = [w * (0.5 * (1.0 - influence) + px * influence), h * (0.5 * (1.0 - influence) + (1.0 - py) * influence)];
        let cam = match self.camera {
            Some(c) if delay > 0.0 => {
                let k = ((1.0 - delay / 3.0) * 10.0 * dt).min(1.0);
                [c[0] + (target[0] - c[0]) * k, c[1] + (target[1] - c[1]) * k]
            }
            _ => target,
        };
        self.camera = Some(cam);
        Some((cam, amount))
    }

    pub(crate) fn image(&self, i: usize) -> &Image {
        &self.images[i]
    }

    /// The meshes of a 3D model, flattened once.
    pub(crate) fn model_meshes(&mut self, assets: &Assets, path: &str) -> Option<crate::scene3d::ModelMeshes> {
        if let Some(m) = self.model_meshes.get(path) {
            return m.clone();
        }
        let meshes = self.model(assets, path).map(|m| {
            Arc::new(
                m.meshes
                    .iter()
                    .map(|mesh| (Arc::new(crate::scene3d::flatten(mesh)), Arc::new(mesh.indices.clone()), mesh.material.clone()))
                    .collect::<Vec<_>>(),
            )
        });
        self.model_meshes.insert(path.to_string(), meshes.clone());
        meshes
    }

    fn model(&mut self, assets: &Assets, path: &str) -> Option<Arc<wallora_formats::mdl::Model>> {
        self.models
            .entry(path.to_string())
            .or_insert_with(|| {
                let b = assets.get(path)?;
                let model = wallora_formats::mdl::Model::parse(&b).map_err(|_| assets.issue("model", path, "model unreadable or unsupported")).ok()?;
                Some(Arc::new(model))
            })
            .clone()
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        // The pictures go away with the cache: their bytes go back to the wallpaper's budget.
        if let Some(meter) = &self.ram {
            meter.give_back(self.images.iter().map(|i| i.rgba.len() as u64).sum());
        }
    }
}

pub(crate) fn load(cache: &mut Cache, assets: &Assets, name: &str, time: f32) -> Option<usize> {
    if let Some(&i) = cache.names.get(name) {
        return i;
    }
    let img = if name == WHITE {
        Ok(Image { width: 1, height: 1, rgba: vec![255; 4], uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false })
    } else if let Some(path) = name.strip_prefix(USER_FILE) {
        image::open(path).map_err(|e| e.to_string()).map(|p| {
            let p = p.to_rgba8();
            Image { width: p.width(), height: p.height(), rgba: p.into_raw(), uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: true }
        })
    } else if name == crate::web::TEXTURE && let Some(page) = &assets.web {
        let (stream, first) = page.stream().map_err(|_| assets.issue("web", "project.json", "Web renderer unavailable")).ok()?;
        let i = cache.push(first, assets)?;
        if cache.live { cache.web = Some((i, stream)); }
        cache.names.insert(name.to_string(), Some(i));
        return Some(i);
    } else if let Some(path) = name.strip_prefix(crate::assets::VIDEO_FILE)
        && assets.contains(path)
    {
        // A video file (video wallpapers): streamed when live, one frame otherwise.
        if cache.live {
            let opened = match &cache.screens {
                Some(screens) => crate::video::Stream::for_screens(path.into(), screens),
                None => crate::video::Stream::open(path.into()),
            };
            match opened {
                Ok(mut st) => {
                    let first = st.frame_at(time as f64);
                    let Some(i) = cache.push(match first {
                        Some((width, height, rgba, format)) => Image { width, height, rgba, uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format, clamp: false },
                        None => Image { width: 1, height: 1, rgba: vec![0; 4], uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false },
                    }, assets) else {
                        assets.budget_full("video", name);
                        // The video is not tried again while the budget is full.
                        cache.names.insert(name.to_string(), None);
                        return None;
                    };
                    cache.videos.insert(i, st);
                    cache.names.insert(name.to_string(), Some(i));
                    return Some(i);
                }
                Err(e) => Err(e),
            }
        } else {
            crate::video::Video::open(path).frame_at(time as f64).map(|(width, height, rgba)| Image {
                width,
                height,
                rgba,
                uv: [0.0, 0.0, 1.0, 1.0],
                frames: Vec::new(),
                format: 0,
                clamp: false,
            })
        }
    } else {
        match assets.get(&format!("materials/{name}.tex")) {
            Some(b) if cache.live && Texture::parse(&b).is_ok_and(|t| t.is_video()) => {
                // Streamed: a placeholder now, frames from `tick`.
                let stream = Texture::parse(&b)
                    .ok()
                    .and_then(|t| t.images.first()?.first()?.data().ok().map(|d| d.into_owned()))
                    .and_then(|d| crate::video::Stream::from_bytes(&d, cache.screens.is_some()).ok());
                match stream {
                    Some(mut st) => {
                        let first = st.frame_at(time as f64);
                        let Some(i) = cache.push(match first {
                            Some((width, height, rgba, format)) => Image { width, height, rgba, uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format, clamp: false },
                            None => Image { width: 1, height: 1, rgba: vec![0; 4], uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false },
                        }, assets) else {
                            assets.budget_full("video", name);
                            // The video is not tried again while the budget is full.
                            cache.names.insert(name.to_string(), None);
                            return None;
                        };
                        cache.videos.insert(i, st);
                        cache.names.insert(name.to_string(), Some(i));
                        return Some(i);
                    }
                    None => Err("video unreadable".to_string()),
                }
            }
            Some(b) => decode_texture(&b, time),
            None => Err("texture missing".into()),
        }
    };
    if img.is_err() {
        let kind = if name.starts_with(crate::assets::VIDEO_FILE) { "video" } else { "texture" };
        assets.issue(kind, name, "texture or video could not be decoded");
    }
    let i = match img {
        Ok(image) => match cache.push(image, assets) {
            Some(i) => Some(i),
            None => {
                // The picture does not fit in the wallpaper's memory budget: it is refused,
                // as an unreadable texture is.
                assets.budget_full("texture", name);
                None
            }
        },
        Err(_) => None,
    };
    cache.names.insert(name.to_string(), i);
    i
}

/// The triangles of a script layer, one per shape with a usable material.
fn script_meshes(sl: &wallora_scene::ScriptLayer, assets: &Assets, cache: &mut Cache, time: f32) -> Vec<MeshDraw> {
    if !sl.visible || sl.alpha <= 0.0 {
        return Vec::new();
    }
    // origin · rotation (z) · scale, column-major.
    let [ox, oy, oz] = sl.origin;
    let [sx, sy, sz] = sl.scale;
    let (sin, cos) = sl.angles[2].sin_cos();
    let model = [cos * sx, sin * sx, 0.0, 0.0, -sin * sy, cos * sy, 0.0, 0.0, 0.0, 0.0, sz, 0.0, ox, oy, oz, 1.0];
    let mut out = Vec::new();
    for shape in &sl.shapes {
        if shape.indices.is_empty() || shape.vertices.is_empty() {
            continue;
        }
        let Some(pass) = assets.json(&shape.material).and_then(|m| m.get("passes")?.get(0).cloned()) else {
            assets.issue("material", &shape.material, "material of a script model missing");
            continue;
        };
        let (mut textures, mut targets) = (Vec::new(), Vec::new());
        for (slot, t) in pass.get("textures").and_then(Json::as_array).into_iter().flatten().enumerate() {
            match t.as_str() {
                Some(n) if n.starts_with("_rt_") => targets.push((slot as u32, n.to_string())),
                Some(n) => {
                    if let Some(i) = load(cache, assets, n, time) {
                        textures.push((slot as u32, i));
                    }
                }
                None => {}
            }
        }
        let mut combos: BTreeMap<String, i64> = json_map(pass.get("combos")).into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect();
        for &(slot, i) in &textures {
            let f = cache.images[i].format;
            if f != 0 {
                combos.entry(format!("TEX{slot}FORMAT")).or_insert(f as i64);
            }
        }
        out.push(MeshDraw {
            name: sl.name.clone(),
            shader: pass.get("shader").and_then(Json::as_str).unwrap_or("genericimage4").to_string(),
            combos,
            blend: blend_of(&pass),
            textures,
            targets,
            constants: json_map(pass.get("constantshadervalues")),
            format: shape.format.clone(),
            vertices: shape.vertices.clone(),
            indices: shape.indices.clone(),
            model,
            color: [sl.color[0], sl.color[1], sl.color[2], sl.alpha],
            raster: Default::default(),
            order: usize::MAX,
        });
    }
    out
}

/// A script layer drawn in the scene: a quad holding only its triangles.
fn script_quad(sl: &wallora_scene::ScriptLayer, assets: &Assets, cache: &mut Cache, time: f32) -> Option<Quad> {
    let meshes = script_meshes(sl, assets, cache, time);
    if meshes.is_empty() {
        return None;
    }
    Some(Quad {
        name: sl.name.clone(),
        id: -1,
        // Not a scene object: kept out of the per-object reports.
        object_index: usize::MAX,
        offscreen: false,
        passthrough: false,
        copy_background: true,
        corners: [[0.0; 2]; 4],
        uv: [0.0, 0.0, 1.0, 1.0],
        color: [1.0; 4],
        blend: Blend::Translucent,
        image: 0,
        shader: String::new(),
        combos: BTreeMap::new(),
        textures: Vec::new(),
        constants: BTreeMap::new(),
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        size: [0.0; 2],
        effects: Vec::new(),
        sprites: None,
        puppet: None,
        meshes,
        children: Vec::new(),
    })
}

impl Layers {
    fn ignore(&mut self, index: usize, object: &Object, reason: &'static str) {
        self.skipped.push((object.name.clone(), reason));
        if !self.visibility.is_empty() {
            self.ignored.push((index, reason));
        }
    }

    /// Pixel bounds of the geometry supplied to the draw calls, before fragment opacity.
    pub fn pixel_bounds(&self, cover: Cover, simple: bool) -> Vec<Option<Bounds>> {
        let mut bounds: Vec<Option<Bounds>> = vec![None; self.visibility.len()];
        for q in &self.quads {
            if q.offscreen || (simple && q.passthrough) {
                continue;
            }
            let project = |p| cover.point(p, (self.width, self.height));
            let next = match &q.sprites {
                Some(sprites) => Bounds::from_points(sprites.iter().flat_map(|s| s.corners.map(project))),
                None => Bounds::from_points(q.corners.map(project)),
            };
            if let (Some(slot), Some(rect)) = (bounds.get_mut(q.object_index), next) {
                *slot = Some(slot.map_or(rect, |previous| previous.union(rect)));
            }
        }
        bounds
    }

    /// Layers of `scene` at `time` seconds (video textures show the frame of that time).
    pub fn build(scene: &Scene, assets: &Assets, user: &UserValues, time: f32) -> Self {
        Self::build_with(scene, assets, user, time, &mut Cache::default())
    }

    /// Same, keeping what can be kept in `cache` (live playback: call once per frame).
    pub fn build_with(scene: &Scene, assets: &Assets, user: &UserValues, time: f32, cache: &mut Cache) -> Self {
        cache.wallpaper(assets);
        cache.tick(time, assets);
        let general = |k: &str| scene.general.get(k);
        let (width, height) = general("orthogonalprojection")
            .and_then(|l| {
                let v = l.resolve(user);
                Some((v.get("width")?.as_u64()? as u32, v.get("height")?.as_u64()? as u32))
            })
            .unwrap_or((1920, 1080));
        let clear = general("clearcolor").and_then(|l| l.vec3(user)).unwrap_or([0.0; 3]);
        let diagnostic = assets.diagnostics_enabled();
        let mut out = Layers {
            width, height, clear, images: vec![], quads: vec![], skipped: vec![],
            visibility: if diagnostic { Vec::with_capacity(scene.objects.len()) } else { Vec::new() },
            ignored: Vec::new(),
            scene3d: None,
        };
        let three_d = crate::scene3d::is_3d(scene);

        let by_id: HashMap<i64, &Object> = scene.objects.iter().map(|o| (o.id, o)).collect();
        // Layers whose result another layer's effect reads: kept even when hidden (a default album
        // cover blended in by a music player wallpaper, a mask…).
        let read_by_others: HashSet<i64> = scene
            .objects
            .iter()
            .flat_map(|o| o.effects.iter())
            .flat_map(|e| e.passes.iter())
            .flat_map(|p| p.textures.iter().flatten())
            .filter_map(|n| n.strip_prefix("_rt_imageLayerComposite_")?.split('_').next()?.parse().ok())
            // Layers a 3D model draws with (`dependencies`: its materials read their composite).
            .chain(scene.objects.iter().filter(|o| o.kind() == ObjectKind::Model).flat_map(|o| {
                o.other.get("dependencies").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_i64)
            }))
            .collect();
        // A flat scene's `perspective: true` image layers that left the canvas plane: the fitted
        // perspective camera draws them, each at its place among the flat layers. Only the ones
        // it takes leave the flat pass.
        let (perspective, in_perspective) = if three_d {
            (Vec::new(), HashSet::new())
        } else {
            crate::scene3d::ortho_layer_meshes(scene, assets, user, cache, time, &read_by_others)
        };
        let parallax = cache.parallax(scene, user, (width, height), time);
        // Layers attached to a puppet's attachment point (`attachment`): that point's frame, in
        // the parent layer's pixels, for this frame of the parent's animation.
        let mut attached: HashMap<i64, Affine> = HashMap::new();
        for o in &scene.objects {
            let (Some(name), Some(pid)) = (o.other.get("attachment").and_then(Json::as_str), o.parent) else { continue };
            let Some(parent) = by_id.get(&pid) else { continue };
            let puppet = parent.image.as_deref().and_then(|p| assets.json(p)).and_then(|m| m.get("puppet").and_then(Json::as_str).map(str::to_owned));
            if let Some(mdl) = puppet.and_then(|p| cache.model(assets, &p))
                && let Some(a) = crate::puppet::attachment(&mdl, &parent.animationlayers, user, time, name)
            {
                attached.insert(o.id, a);
            }
        }
        let view = camera_view(scene, user, (width, height), time);
        let world = |o: &Object| {
            let mut m = local(o, user);
            if let Some(a) = attached.get(&o.id) {
                m = mul(a, &m);
            }
            let mut visible = o.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
            let mut root = o;
            let mut p = o.parent;
            let mut guard = 0;
            while let (Some(id), true) = (p, guard < 64) {
                let Some(parent) = by_id.get(&id) else { break };
                m = mul(&local(parent, user), &m);
                if let Some(a) = attached.get(&parent.id) {
                    m = mul(a, &m);
                }
                visible &= parent.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
                root = parent;
                p = parent.parent;
                guard += 1;
            }
            if let Some((cam, amount)) = parallax {
                let [ox, oy, _] = vec3(&root.origin, user, [0.0; 3]);
                let [dx, dy, _] = vec3(&root.parallax_depth, user, [0.0; 3]);
                m[4] += (ox - cam[0]) * amount * dx;
                m[5] += (oy - cam[1]) * amount * dy;
            }
            if let Some(v) = &view {
                m = mul(v, &m);
            }
            (m, visible)
        };

        // Debugging aid: WALLORA_HIDE=id1,id2 leaves layers out (images, texts and particles).
        let hide = std::env::var("WALLORA_HIDE").unwrap_or_default();
        let ids: HashSet<i64> = scene.objects.iter().map(|o| o.id).collect();
        for (index, o) in scene.objects.iter().enumerate() {
            for sl in scene.script_layers.iter().filter(|l| l.parent.is_none() && l.before == Some(o.id)) {
                out.quads.extend(script_quad(sl, assets, cache, time));
            }
            let (m, visible) = if diagnostic || matches!(o.kind(), ObjectKind::Image | ObjectKind::Text | ObjectKind::Particle) {
                world(o)
            } else {
                ([0.0; 6], false)
            };
            if diagnostic {
                out.visibility.push(visible);
            }
            if hide.split(',').any(|x| x.trim() == o.id.to_string()) {
                continue;
            }
            if o.kind() == ObjectKind::Particle {
                // 3D scenes draw their particles as billboards in the perspective pass instead.
                if visible && !three_d {
                    let overrides = o.instanceoverride.as_ref().and_then(Json::as_object).map(|m| {
                        Json::Object(
                            m.iter()
                                .map(|(k, v)| {
                                    let r = serde_json::from_value::<Live>(v.clone()).map(|l| l.resolve(user)).unwrap_or_else(|_| v.clone());
                                    (k.clone(), r)
                                })
                                .collect(),
                        )
                    });
                    let def = o.particle.as_deref().and_then(|p| assets.json(p));
                    let mut systems = Vec::new();
                    if let Some(def) = def {
                        // Child systems (`children`) are drawn under their parent at the same place.
                        for c in def.get("children").and_then(Json::as_array).into_iter().flatten() {
                            if let Some(cd) = c.get("name").and_then(Json::as_str).and_then(|n| assets.json(n)) {
                                systems.push(cd);
                            }
                        }
                        systems.push(def);
                    } else {
                        out.ignore(index, o, "particle file missing");
                    }
                    for (k, def) in systems.into_iter().enumerate() {
                        match particle_layer(o, k, def, overrides.as_ref(), assets, cache, m, time) {
                            Ok(mut q) => { q.object_index = index; out.quads.push(q); }
                            Err(why) => out.ignore(index, o, why),
                        }
                    }
                }
                continue;
            }
            if o.kind() == ObjectKind::Text {
                if visible {
                    match text_layer(o, assets, user, cache, m) {
                        Ok(mut q) => { q.object_index = index; out.quads.push(q); }
                        Err(why) => out.ignore(index, o, why),
                    }
                }
                continue;
            }
            if o.kind() != ObjectKind::Image {
                // 3D scenes draw models and directional lights in their own pass.
                let in_3d = three_d && (o.kind() == ObjectKind::Model || (o.kind() == ObjectKind::Light && o.light.as_deref().is_some_and(|l| l.contains("directional"))));
                if o.kind() != ObjectKind::Group && !in_3d {
                    out.ignore(index, o, match o.kind() {
                        ObjectKind::Model => "3D model not rendered",
                        ObjectKind::Sound => "scene sound not played",
                        ObjectKind::Light => "scene light not rendered",
                        _ => "object type not rendered",
                    });
                }
                continue;
            }
            if !visible && !read_by_others.contains(&o.id) {
                continue;
            }
            // A `perspective: true` layer that left the canvas plane is drawn by the perspective
            // pass, at its place among the flat ones.
            if in_perspective.contains(&o.id) {
                continue;
            }
            let Some(model) = o.image.as_deref().and_then(|p| assets.json(p)) else {
                out.ignore(index, o, "image model missing");
                continue;
            };
            let Some(pass) = model
                .get("material")
                .and_then(Json::as_str)
                .and_then(|p| assets.json(p))
                .and_then(|m| m.get("passes")?.get(0).cloned())
            else {
                out.ignore(index, o, "material missing");
                continue;
            };
            let blend = match pass.get("blending").and_then(Json::as_str) {
                Some("additive") => Blend::Additive,
                Some("normal") | Some("disabled") => Blend::Normal,
                _ => Blend::Translucent,
            };
            let mut passthrough = model.get("passthrough").and_then(Json::as_bool).unwrap_or(false);
            let tex_name = match pass.get("textures").and_then(|t| t.get(0)) {
                Some(Json::String(s)) if s == "_rt_FullFrameBuffer" => {
                    passthrough = true;
                    WHITE.to_string()
                }
                Some(Json::String(s)) if s.starts_with("_rt_") => {
                    out.ignore(index, o, "uses a render target");
                    continue;
                }
                _ if pass_texture(&pass, 0, user).is_some() => pass_texture(&pass, 0, user).unwrap_or_default(),
                Some(Json::String(s)) => s.clone(),
                _ => WHITE.to_string(),
            };
            let image = load(cache, assets, &tex_name, time);
            let Some(image) = image else {
                out.ignore(index, o, "texture unreadable (video or missing)");
                continue;
            };
            let img = &cache.images[image];
            let fullscreen = model.get("fullscreen").and_then(Json::as_bool).unwrap_or(false);
            let (w, h, m) = if fullscreen || (passthrough && o.size.is_none()) {
                (width as f32, height as f32, [1.0, 0.0, 0.0, 1.0, width as f32 / 2.0, height as f32 / 2.0])
            } else {
                let def = [(img.uv[2] - img.uv[0]) * img.width as f32, (img.uv[3] - img.uv[1]) * img.height as f32, 0.0];
                let s = o.size.as_ref().and_then(|l| as_vec3(&l.resolve(user))).unwrap_or(def);
                // `alignment` puts the origin on an edge or a corner of the layer instead of its centre
                // (scene y up: `top` hangs the layer below the origin). Checked on 3000562427: the
                // city, aligned `top` at the top of the canvas, fills its upper 1024 / 1440 as in the preview.
                let al = o.other.get("alignment").and_then(Json::as_str).unwrap_or("center");
                let dx = if al.contains("left") { s[0] / 2.0 } else if al.contains("right") { -s[0] / 2.0 } else { 0.0 };
                let dy = if al.contains("top") { -s[1] / 2.0 } else if al.contains("bottom") { s[1] / 2.0 } else { 0.0 };
                (s[0], s[1], mul(&m, &[1.0, 0.0, 0.0, 1.0, dx, dy]))
            };
            let (mut w, mut h, mut m) = (w, h, m);
            let [r, g, b] = vec3(&o.color, user, [1.0; 3]);
            let k = o.brightness.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
            let a = o.alpha.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
            let mut textures = Vec::new();
            if let Some(list) = pass.get("textures").and_then(Json::as_array) {
                for (slot, t) in list.iter().enumerate().skip(1) {
                    let chosen = pass_texture(&pass, slot, user);
                    if let Some(name) = chosen.as_deref().or(t.as_str()).filter(|n| !n.starts_with("_rt_"))
                        && let Some(i) = load(cache, assets, name, time)
                    {
                        textures.push((slot as u32, i));
                    }
                }
            }
            let obj = |k: &str| -> BTreeMap<String, Json> {
                pass.get(k).and_then(Json::as_object).map(|m| m.clone().into_iter().collect()).unwrap_or_default()
            };
            let uv = frame_at(&cache.images[image].frames, time).unwrap_or(cache.images[image].uv);
            let puppet = model.get("puppet").and_then(Json::as_str).and_then(|p| {
                let mdl = cache.model(assets, p)?;
                let img = &cache.images[image];
                crate::puppet::pose(&mdl, &o.animationlayers, user, time, [img.uv[2], img.uv[3]])
            });
            let layer_effects = effects(o, assets, user, &mut out.skipped);
            // Without effects the engine draws a puppet's mesh straight into the scene, wherever
            // its bones take it; here it is first drawn flat into a picture the layer's size
            // (`Renderer::layer_image`), which would cut what goes past the layer's edges (an arm
            // of 3764725758 reaching 3.8× its layer's half-width, seen on 2026-12-13). The layer
            // is widened to the whole mesh. With effects the engine works at the layer's size too.
            let puppet = puppet.map(|mut mesh| {
                if layer_effects.is_empty() {
                    let ([x0, y0], [x1, y1]) = mesh_reach(&mesh.positions, w / 2.0, h / 2.0);
                    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                    for p in &mut mesh.positions {
                        p[0] -= cx;
                        p[1] -= cy;
                    }
                    m = mul(&m, &[1.0, 0.0, 0.0, 1.0, cx, cy]);
                    (w, h) = (x1 - x0, y1 - y0);
                }
                std::sync::Arc::new(mesh)
            });
            let (hw, hh) = (w / 2.0, h / 2.0);
            let corners = [apply(&m, -hw, -hh), apply(&m, hw, -hh), apply(&m, hw, hh), apply(&m, -hw, hh)];
            out.quads.push(Quad {
                name: o.name.clone(),
                id: o.id,
                object_index: index,
                offscreen: !visible,
                passthrough,
                copy_background: o.other.get("copybackground").and_then(Json::as_bool).unwrap_or(true),
                corners,
                uv,
                color: [r * k, g * k, b * k, a],
                blend,
                image,
                shader: pass.get("shader").and_then(Json::as_str).unwrap_or("genericimage4").to_string(),
                combos: {
                    let mut c: BTreeMap<String, i64> = obj("combos").into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect();
                    // Texture formats the shader converts itself (RG88, R8…), as the engine sets them.
                    for (slot, idx) in std::iter::once((0u32, image)).chain(textures.iter().copied()) {
                        let f = cache.images[idx].format;
                        if f != 0 {
                            c.entry(format!("TEX{slot}FORMAT")).or_insert(f as i64);
                        }
                    }
                    // Layer blend mode (screen, add, multiply…): applied by the shader against the scene so far.
                    if let Some(mode) = o.other.get("colorBlendMode").and_then(Json::as_i64).filter(|&m| m != 0) {
                        c.insert("BLENDMODE".into(), mode);
                    }
                    c
                },
                textures,
                constants: obj("constantshadervalues"),
                transform: m,
                size: [w, h],
                effects: layer_effects,
                sprites: None,
                puppet,
                meshes: Vec::new(),
                children: Vec::new(),
            });
        }
        for sl in &scene.script_layers {
            match sl.parent {
                None if !sl.before.is_some_and(|b| ids.contains(&b)) => out.quads.extend(script_quad(sl, assets, cache, time)),
                Some(parent) => {
                    let meshes = script_meshes(sl, assets, cache, time);
                    if let Some(q) = out.quads.iter_mut().find(|q| q.id == parent) {
                        q.children.extend(meshes);
                    }
                }
                None => {}
            }
        }
        // Hidden image layers read by others go first, so their result exists when it is read.
        // Hidden composition layers stay where they are: they copy the scene drawn under them.
        if three_d {
            // Image layers of a 3D scene stand in 3D space: until they are drawn there, they only
            // make the pictures models read; particles and texts are not placed in 3D yet.
            out.quads.retain(|q| q.sprites.is_none() && q.meshes.is_empty());
            for q in &mut out.quads {
                q.offscreen = true;
            }
            out.scene3d = Some(crate::scene3d::build(scene, assets, user, cache, (width, height), time));
        } else if !perspective.is_empty() {
            out.scene3d = Some(crate::scene3d::build_ortho_perspective(scene, user, (width, height), perspective));
        }
        out.quads.sort_by_key(|q| !(q.offscreen && !q.passthrough));
        out.images = cache.images.clone();
        out
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn a_puppet_reaches_past_its_layer() {
        // The arm of 3764725758 swings out of its 125-wide layer: the box follows it.
        let (lo, hi) = mesh_reach(&[[-10.0, 5.0], [150.0, -240.0], [f32::NAN, 1e9]], 62.5, 229.5);
        assert_eq!((lo, hi), ([-62.5, -240.0], [150.0, 229.5]));
        // Inside its layer: the layer's own box.
        assert_eq!(mesh_reach(&[[0.0, 0.0]], 10.0, 20.0), ([-10.0, -20.0], [10.0, 20.0]));
    }

    /// A decoded picture of `bytes` bytes.
    fn picture(bytes: usize) -> Image {
        Image { width: 10, height: 10, rgba: vec![0; bytes], uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false }
    }

    #[test]
    fn a_wallpaper_that_fills_its_memory_budget_is_refused() {
        let assets = Assets::test_files(&[], None);
        // The real budget is 4 GiB; the test uses a small one.
        assets.ram().set_limit(1000);
        let mut cache = Cache::default();
        assert!(cache.push(picture(400), &assets).is_some(), "the first picture fits");
        assert!(cache.push(picture(400), &assets).is_some(), "the second picture fits");
        assert!(cache.push(picture(400), &assets).is_none(), "the third picture does not fit in the budget");
        assert_eq!(assets.ram().used(), 800, "the refused picture is not counted");
    }

    #[test]
    fn the_memory_budget_is_given_back_when_the_pictures_are_freed() {
        let assets = Assets::test_files(&[], None);
        assets.ram().set_limit(1000);
        let mut cache = Cache::default();
        cache.push(picture(400), &assets);
        assert_eq!(assets.ram().used(), 400, "the picture is counted");
        drop(cache);
        assert_eq!(assets.ram().used(), 0, "the bytes of a freed picture go back to the budget");
    }

    #[test]
    fn another_wallpaper_starts_the_memory_budget_again() {
        let first = Assets::test_files(&[], None);
        let second = Assets::test_files(&[], None);
        first.ram().set_limit(1000);
        second.ram().set_limit(1000);
        let mut cache = Cache::default();
        assert!(cache.push(picture(400), &first).is_some());
        assert!(cache.push(picture(400), &first).is_some());
        assert!(cache.push(picture(400), &first).is_none(), "the budget of the first wallpaper is full");
        // Another wallpaper: the pictures of the first one are freed and the budget starts again.
        cache.wallpaper(&second);
        assert_eq!(second.ram().used(), 0, "the second wallpaper starts at zero");
        assert!(cache.push(picture(400), &second).is_some(), "the second wallpaper has its own budget");
        assert!(cache.push(picture(400), &second).is_some());
        assert!(cache.push(picture(400), &second).is_none(), "the budget of the second wallpaper is full too");
    }

    #[test]
    fn user_picture_replaces_the_texture_of_its_slot() {
        let dir = std::env::temp_dir().join(format!("wallora-usertex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("jour.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255])).save(&png).unwrap();
        let pass: Json = serde_json::json!({"textures": ["defaut"], "usertextures": ["newproperty"]});
        let mut user = UserValues::new();
        assert_eq!(pass_texture(&pass, 0, &user), None, "no picture chosen: the material's own texture");
        user.insert("newproperty".into(), Json::String(dir.join("absente.png").display().to_string()));
        assert_eq!(pass_texture(&pass, 0, &user), None, "a file that is gone is ignored");
        user.insert("newproperty".into(), Json::String(png.display().to_string()));
        let name = pass_texture(&pass, 0, &user).unwrap();
        assert_eq!(pass_texture(&pass, 1, &user), None);
        let mut cache = Cache::default();
        let assets = Assets::open(&dir, None).unwrap();
        let i = load(&mut cache, &assets, &name, 0.0).unwrap();
        assert_eq!((cache.images[i].width, cache.images[i].height), (3, 2));
        assert_eq!(&cache.images[i].rgba[..4], &[10, 20, 30, 255]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_video_outside_the_wallpaper_is_not_played() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg missing, skipped");
            return;
        }
        let root = std::env::temp_dir().join(format!("wallora-video-{}", std::process::id()));
        let wallpaper = root.join("wallpaper");
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&wallpaper).unwrap();
        let outside = root.join("outside.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=32x32:rate=10:duration=1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-y"])
            .arg(&outside)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !made {
            eprintln!("no video encoder, skipped");
            return;
        }
        let inside = wallpaper.join("inside.mp4");
        std::fs::copy(&outside, &inside).unwrap();
        let assets = Assets::open(&wallpaper, None).unwrap();
        let mut cache = Cache::default();
        let own = format!("{}{}", crate::assets::VIDEO_FILE, inside.display());
        assert!(load(&mut cache, &assets, &own, 0.0).is_some(), "the wallpaper's own video is played");
        let foreign = format!("{}{}", crate::assets::VIDEO_FILE, outside.display());
        assert!(load(&mut cache, &assets, &foreign, 0.0).is_none(), "a video outside the wallpaper is refused");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn default_camera_projects_around_center_with_animated_zoom() {
        let scene: Scene = serde_json::from_str(r#"{
            "general": {"orthogonalprojection": {"width": 200, "height": 100}},
            "objects": [
                {"id": 1, "camera": "default", "origin": "10 -5 0", "zoom": {
                    "value": 1, "animation": {"options": {"fps": 10, "length": 10, "mode": "single"},
                    "c0": [{"frame": 0, "value": 1}, {"frame": 10, "value": 2}]}
                }},
                {"id": 2, "image": "models/layer.json", "origin": "100 50 0", "size": "20 10"}
            ]
        }"#).unwrap();
        let assets = Assets::test_files(&[
            ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
            ("materials/layer.json", r#"{"passes":[{}]}"#),
        ], None);
        let user = UserValues::new();
        let first = Layers::build(&scene, &assets, &user, 0.0);
        let last = Layers::build(&scene, &assets, &user, 1.0);
        assert_eq!(first.quads[0].corners, [[80.0, 50.0], [100.0, 50.0], [100.0, 60.0], [80.0, 60.0]]);
        assert_eq!(last.quads[0].corners, [[70.0, 45.0], [110.0, 45.0], [110.0, 65.0], [70.0, 65.0]]);
    }

    #[test]
    fn top_left_image_alignment_moves_the_transform_and_the_quad() {
        let scene: Scene = serde_json::from_str(r#"{"objects": [
            {"id": 1, "image": "models/layer.json", "origin": "25 35 0", "size": "12 8", "scale": "2 3 1", "alignment": "topleft"}
        ]}"#).unwrap();
        let assets = Assets::test_files(&[
            ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
            ("materials/layer.json", r#"{"passes":[{}]}"#),
        ], None);
        let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
        let quad = &layers.quads[0];
        assert_eq!(quad.corners, [[25.0, 11.0], [49.0, 11.0], [49.0, 35.0], [25.0, 35.0]]);
        assert_eq!(quad.transform, [2.0, 0.0, 0.0, 3.0, 37.0, 23.0]);
    }

    #[test]
    fn effect_copy_keeps_its_position_without_consuming_a_material_override() {
        let scene: Scene = serde_json::from_str(r#"{"objects": [
            {"id": 1, "image": "models/layer.json", "effects": [
                {"file":"effects/history.json", "passes": [{"combos":{"TEST":11}}, {"combos":{"TEST":22}}]}
            ]}
        ]}"#).unwrap();
        let assets = Assets::test_files(&[
            ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
            ("materials/layer.json", r#"{"passes":[{}]}"#),
            ("materials/accumulate.json", r#"{"passes":[{"shader":"accumulate"}]}"#),
            ("materials/combine.json", r#"{"passes":[{"shader":"combine"}]}"#),
            ("effects/history.json", r#"{"passes":[
                {"material":"materials/accumulate.json"},
                {"command":"copy","source":"previous","target":"_rt_history"},
                {"material":"materials/combine.json"}
            ]}"#),
        ], None);
        let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
        let passes = &layers.quads[0].effects[0].passes;
        assert_eq!(passes.len(), 3);
        assert_eq!(passes[0].shader, "accumulate");
        assert_eq!(passes[0].combos["TEST"], 11);
        assert_eq!(passes[1].copy_from.as_deref(), Some("previous"));
        assert_eq!(passes[1].target.as_deref(), Some("_rt_history"));
        assert!(passes[1].combos.is_empty());
        assert_eq!(passes[2].shader, "combine");
        assert_eq!(passes[2].combos["TEST"], 22);
    }
}
