use serde_json::{Value, json};
use std::collections::BTreeMap;
use wallora_render::{Assets, Layers, Renderer, diagnostics::Cover};
use wallora_scene::{Live, ObjectKind, Scene, UserValues};

pub struct RenderTarget {
    pub pixels: (u32, u32),
    cover: Cover,
    surface: (u32, u32),
    simple: bool,
}

impl RenderTarget {
    pub fn image(size: (u32, u32), simple: bool) -> Self {
        Self {
            pixels: size,
            cover: Cover::uncropped(size),
            surface: size,
            simple,
        }
    }

    /// The physical output may be smaller than the surface (GNOME/Xwayland).
    pub fn screen(
        renderer: &Renderer<'_>,
        surface: (u32, u32),
        pixels: (u32, u32),
    ) -> Option<Self> {
        Some(Self {
            pixels,
            cover: renderer.cover(surface)?,
            surface,
            simple: false,
        })
    }
}

/// `cameraparallaxamount` when the camera parallax is on (layers then move with the pointer).
fn camera_parallax(scene: &Scene, user: &UserValues) -> Option<f64> {
    let get = |key| scene.general.get(key).map(|v| v.resolve(user));
    get("cameraparallax").and_then(|v| v.as_bool()).filter(|on| *on)?;
    Some(get("cameraparallaxamount").and_then(|v| v.as_f64()).unwrap_or(0.5))
}

pub(crate) fn anchors(
    assets: &Assets,
    scene: &Scene,
    layers: &Layers,
    user: &UserValues,
    outputs: &[RenderTarget],
) -> (Value, BTreeMap<&'static str, usize>) {
    let source_size = (layers.width, layers.height);
    let ortho = scene
        .general
        .get("orthogonalprojection")
        .map(|v| v.resolve(user));
    let perspective = scene
        .general
        .get("perspectiveprojection")
        .map(|v| v.resolve(user));
    let projection = if assets.auto_projection()
        || ortho.as_ref().and_then(|v| v["auto"].as_bool()) == Some(true)
    {
        "auto"
    } else if perspective.is_some_and(|v| v.is_object() || v.as_bool() == Some(true)) {
        "perspective"
    } else {
        "orthographic"
    };
    let surface_bounds: Vec<_> = outputs
        .iter()
        .map(|out| layers.pixel_bounds(out.cover, out.simple))
        .collect();
    let output_info: Vec<_> = outputs.iter().map(|out| {
        let scale = out.cover.scale(source_size);
        let offset = out.cover.offset();
        let k = [out.pixels.0 as f32 / out.surface.0.max(1) as f32, out.pixels.1 as f32 / out.surface.1.max(1) as f32];
        json!({
            "size_px": out.pixels, "surface_size_px": out.surface, "crop_uv": out.cover.uv,
            "scale": [scale[0] * k[0], scale[1] * k[1]], "offset_px": [offset[0] * k[0], offset[1] * k[1]],
        })
    }).collect();
    let mut quads = vec![None; scene.objects.len()];
    for quad in &layers.quads {
        if let Some(slot) = quads.get_mut(quad.object_index) {
            *slot = Some(quad);
        }
    }
    let mut counts = BTreeMap::new();
    let objects: Vec<_> = scene.objects.iter().enumerate().map(|(index, object)| {
        let quad = quads[index];
        let image_model = || object.image.as_deref().and_then(|name| assets.json(name));
        let kind = match object.kind() {
            ObjectKind::Image if quad.is_some_and(|q| q.passthrough) => "composition",
            ObjectKind::Image if quad.is_some_and(|q| q.puppet.is_some()) => "puppet",
            ObjectKind::Image if quad.is_none() => match image_model() {
                Some(model) if model["puppet"].is_string() => "puppet",
                Some(model) if model["passthrough"].as_bool() == Some(true) => "composition",
                _ => "image",
            },
            ObjectKind::Image => "image",
            ObjectKind::Particle => "particle",
            ObjectKind::Model => "model",
            ObjectKind::Text => "text",
            ObjectKind::Sound => "sound",
            ObjectKind::Light => "light",
            ObjectKind::Group if object.other.contains_key("camera") => "camera",
            ObjectKind::Group if object.other.contains_key("type") => "unknown",
            ObjectKind::Group => "group",
        };
        *counts.entry(kind).or_default() += 1;
        let vec = |value: &Option<Live>, default| value.as_ref().and_then(|v| v.vec3(user)).unwrap_or(default);
        let size = quad.filter(|q| q.sprites.is_none()).map(|q| q.size).or_else(||
            object.size.as_ref()?.vec3(user).map(|[x, y, _]| [x, y])
        );
        let blend = quad.map(|q| format!("{:?}", q.blend));
        let effects: Vec<_> = object.effects.iter().map(|effect| effect.file.as_str()).collect();
        let rects: Vec<_> = outputs.iter().zip(&surface_bounds).map(|(out, bounds)| {
            let k = [out.pixels.0 as f32 / out.surface.0.max(1) as f32, out.pixels.1 as f32 / out.surface.1.max(1) as f32];
            let pixel = |[x, y, w, h]: [f32; 4]| [x * k[0], y * k[1], w * k[0], h * k[1]];
            json!({
                "rect_px": bounds[index].map(|bounds| pixel(bounds.rect())),
                "clipped_rect_px": bounds[index].and_then(|bounds| bounds.clipped(out.surface)).map(|bounds| pixel(bounds.rect())),
            })
        }).collect();
        json!({
            "index": index, "id": object.id, "name": object.name, "type": kind,
            "visible": layers.visibility.get(index).copied().unwrap_or(false),
            "origin": vec(&object.origin, [0.0; 3]), "scale": vec(&object.scale, [1.0; 3]),
            "angles": vec(&object.angles, [0.0; 3]), "size": size,
            "alignment": object.other.get("alignment").and_then(Value::as_str).unwrap_or("center"),
            "horizontal_alignment": object.other.get("horizontalalign").and_then(Value::as_str),
            "vertical_alignment": object.other.get("verticalalign").and_then(Value::as_str),
            "parallax_depth": vec(&object.parallax_depth, [0.0; 3]), "blend": blend,
            "effects": effects, "outputs": rects,
        })
    }).collect();
    (
        json!({
            "scene_size": source_size, "projection": projection, "render_projection": "orthographic",
            "camera_parallax": camera_parallax(scene, user),
            "outputs": output_info, "objects": objects,
        }),
        counts,
    )
}
