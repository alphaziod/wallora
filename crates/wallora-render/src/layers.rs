//! Turns a scene into a flat list of textured quads (image layers only, no effects yet).

use crate::assets::Assets;
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap};
use wallora_formats::tex::{Encoding, Texture};
use wallora_scene::{live::as_vec3, Live, Object, ObjectKind, Scene, UserValues};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Translucent,
    Additive,
}

/// Decoded image ready for upload, plus the useful area (in 0..1) inside it.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub uv: [f32; 4],
}

pub struct Quad {
    pub name: String,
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
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    pub clear: [f32; 3],
    pub images: Vec<Image>,
    pub quads: Vec<Quad>,
    /// Objects not drawn yet, with the reason (for reports).
    pub skipped: Vec<(String, &'static str)>,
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

fn local(o: &Object, user: &UserValues) -> Affine {
    let [x, y, _] = vec3(&o.origin, user, [0.0; 3]);
    let [sx, sy, _] = vec3(&o.scale, user, [1.0; 3]);
    let [_, _, rz] = vec3(&o.angles, user, [0.0; 3]);
    let (s, c) = rz.sin_cos();
    [c * sx, s * sx, -s * sy, c * sy, x, y]
}

pub fn decode_texture(bytes: &[u8]) -> Result<Image, String> {
    let t = Texture::parse(bytes).map_err(|e| e.to_string())?;
    if t.is_video() {
        return Err("video texture".into());
    }
    let mip = t.images.first().and_then(|m| m.first()).ok_or("no image")?;
    let (width, height, rgba) = match t.encoding {
        Encoding::Raw => (mip.width, mip.height, mip.rgba(t.format).map_err(|e| e.to_string())?),
        Encoding::FreeImage(_) => {
            let data = mip.data().map_err(|e| e.to_string())?;
            let img = image::load_from_memory(&data).map_err(|e| e.to_string())?.to_rgba8();
            (img.width(), img.height(), img.into_raw())
        }
    };
    let (iw, ih) = t.image_size;
    let mut uv = [0.0, 0.0, (iw as f32 / width as f32).min(1.0), (ih as f32 / height as f32).min(1.0)];
    // Sprite sheet: show the first frame.
    if let Some(f) = t.animation.as_ref().and_then(|a| a.frames.first()) {
        uv = [f.x / width as f32, f.y / height as f32, (f.x + f.width) / width as f32, (f.y + f.height) / height as f32];
    }
    Ok(Image { width, height, rgba, uv })
}

const WHITE: &str = "\0white";

fn load(images: &mut Vec<Image>, cache: &mut HashMap<String, Option<usize>>, assets: &Assets, name: &str) -> Option<usize> {
    *cache.entry(name.to_string()).or_insert_with(|| {
        let img = if name == WHITE {
            Ok(Image { width: 1, height: 1, rgba: vec![255; 4], uv: [0.0, 0.0, 1.0, 1.0] })
        } else {
            match assets.get(&format!("materials/{name}.tex")) {
                Some(b) => decode_texture(&b),
                None => Err("texture missing".into()),
            }
        };
        img.ok().map(|i| {
            images.push(i);
            images.len() - 1
        })
    })
}

impl Layers {
    pub fn build(scene: &Scene, assets: &Assets, user: &UserValues) -> Self {
        let general = |k: &str| scene.general.get(k);
        let (width, height) = general("orthogonalprojection")
            .and_then(|l| {
                let v = l.resolve(user);
                Some((v.get("width")?.as_u64()? as u32, v.get("height")?.as_u64()? as u32))
            })
            .unwrap_or((1920, 1080));
        let clear = general("clearcolor").and_then(|l| l.vec3(user)).unwrap_or([0.0; 3]);
        let mut out = Layers { width, height, clear, images: vec![], quads: vec![], skipped: vec![] };
        let mut cache: HashMap<String, Option<usize>> = HashMap::new();

        let by_id: HashMap<i64, &Object> = scene.objects.iter().map(|o| (o.id, o)).collect();
        let world = |o: &Object| {
            let mut m = local(o, user);
            let mut visible = o.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
            let mut p = o.parent;
            let mut guard = 0;
            while let (Some(id), true) = (p, guard < 64) {
                let Some(parent) = by_id.get(&id) else { break };
                m = mul(&local(parent, user), &m);
                visible &= parent.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
                p = parent.parent;
                guard += 1;
            }
            (m, visible)
        };

        for o in &scene.objects {
            if o.kind() != ObjectKind::Image {
                if o.kind() != ObjectKind::Group {
                    out.skipped.push((o.name.clone(), "not an image layer yet"));
                }
                continue;
            }
            let (m, visible) = world(o);
            if !visible {
                continue;
            }
            let Some(model) = o.image.as_deref().and_then(|p| assets.json(p)) else {
                out.skipped.push((o.name.clone(), "image model missing"));
                continue;
            };
            let Some(pass) = model
                .get("material")
                .and_then(Json::as_str)
                .and_then(|p| assets.json(p))
                .and_then(|m| m.get("passes")?.get(0).cloned())
            else {
                out.skipped.push((o.name.clone(), "material missing"));
                continue;
            };
            let blend = match pass.get("blending").and_then(Json::as_str) {
                Some("additive") => Blend::Additive,
                Some("normal") | Some("disabled") => Blend::Normal,
                _ => Blend::Translucent,
            };
            let tex_name = match pass.get("textures").and_then(|t| t.get(0)) {
                Some(Json::String(s)) if s.starts_with("_rt_") => {
                    out.skipped.push((o.name.clone(), "uses a render target"));
                    continue;
                }
                Some(Json::String(s)) => s.clone(),
                _ => WHITE.to_string(),
            };
            let image = load(&mut out.images, &mut cache, assets, &tex_name);
            let Some(image) = image else {
                out.skipped.push((o.name.clone(), "texture unreadable (video or missing)"));
                continue;
            };
            let img = &out.images[image];
            let fullscreen = model.get("fullscreen").and_then(Json::as_bool).unwrap_or(false);
            let (w, h, m) = if fullscreen {
                (width as f32, height as f32, [1.0, 0.0, 0.0, 1.0, width as f32 / 2.0, height as f32 / 2.0])
            } else {
                let def = [(img.uv[2] - img.uv[0]) * img.width as f32, (img.uv[3] - img.uv[1]) * img.height as f32, 0.0];
                let s = o.size.as_ref().and_then(|l| as_vec3(&l.resolve(user))).unwrap_or(def);
                (s[0], s[1], m)
            };
            let (hw, hh) = (w / 2.0, h / 2.0);
            let corners = [apply(&m, -hw, -hh), apply(&m, hw, -hh), apply(&m, hw, hh), apply(&m, -hw, hh)];
            let [r, g, b] = vec3(&o.color, user, [1.0; 3]);
            let k = o.brightness.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
            let a = o.alpha.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
            let mut textures = Vec::new();
            if let Some(list) = pass.get("textures").and_then(Json::as_array) {
                for (slot, t) in list.iter().enumerate().skip(1) {
                    if let Some(name) = t.as_str().filter(|n| !n.starts_with("_rt_"))
                        && let Some(i) = load(&mut out.images, &mut cache, assets, name)
                    {
                        textures.push((slot as u32, i));
                    }
                }
            }
            let obj = |k: &str| -> BTreeMap<String, Json> {
                pass.get(k).and_then(Json::as_object).map(|m| m.clone().into_iter().collect()).unwrap_or_default()
            };
            let uv = out.images[image].uv;
            out.quads.push(Quad {
                name: o.name.clone(),
                corners,
                uv,
                color: [r * k, g * k, b * k, a],
                blend,
                image,
                shader: pass.get("shader").and_then(Json::as_str).unwrap_or("genericimage4").to_string(),
                combos: obj("combos").into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect(),
                textures,
                constants: obj("constantshadervalues"),
                transform: m,
                size: [w, h],
            });
        }
        out
    }
}
