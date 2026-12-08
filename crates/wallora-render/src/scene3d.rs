//! 3D scenes (no `orthogonalprojection`): a perspective camera, `.mdl` models drawn with depth,
//! and directional lights, as Wallpaper Engine's scene renderer does.
//!
//! Matrices are column-major for column vectors (`M · v`); the shaders, written for row vectors
//! (`mul(v, M)`), get them transposed.

use crate::layers::{blend_of, json_map, load, Cache, MeshDraw};
use crate::material::Raster;
use crate::Assets;
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use wallora_scene::{Live, Object, ObjectKind, Scene, UserValues, VertexAttribute};

pub type Mat4 = [f32; 16];

pub const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// What the 3D pass draws this frame.
pub struct Scene3d {
    pub view_projection: Mat4,
    pub eye: [f32; 3],
    /// Directional lights: direction towards the light (unit), colour × intensity.
    pub lights: Vec<([f32; 3], [f32; 3])>,
    /// Point lights: world origin, radiance colour (colour × intensity²), radius, exponent.
    pub point: Vec<([f32; 3], [f32; 3], f32, f32)>,
    /// Spot lights: world origin, radiance colour, shining direction (unit), inner and outer cone
    /// half-angle cosines, radius, exponent.
    pub spot: Vec<Spot>,
    /// The shadow-casting directional light (`…shadow` kind): its index in `lights`, the
    /// light-space clip matrix the shadow pass renders with (x/y in [−1..1], depth in [0..1]),
    /// and the lookup matrix (world → map [0..1]³, matching the framebuffer's rows and columns).
    pub shadow: Option<(usize, Mat4, Mat4)>,
    pub ambient: [f32; 3],
    pub skylight: [f32; 3],
    /// Model meshes in drawing order (opaque first, then blended ones).
    pub meshes: Vec<MeshDraw>,
    /// Particle billboards, drawn after every mesh (translucent), depth-tested but not written.
    pub sprites: Vec<SpriteBatch>,
    /// Colour the pass starts from.
    pub clear: [f32; 3],
    /// Draw over what the flat pass already painted (orthogonal scenes with `perspective: true`
    /// layers): keep the colour instead of clearing it.
    pub no_clear: bool,
    /// Drawn in floating point (`hdr`), then bloomed and brought back to the screen's range.
    pub hdr: bool,
    pub bloom: Option<Bloom>,
}

/// A spot light of the scene (see `Scene3d::spot`).
pub struct Spot {
    pub origin: [f32; 3],
    pub color: [f32; 3],
    pub direction: [f32; 3],
    /// Half-angle cosines of the inner (full light) and outer (fading to nothing) cones.
    pub inner: f32,
    pub outer: f32,
    pub radius: f32,
    pub exponent: f32,
}

/// One particle system drawn in 3D: its picture, blend and the projected billboards.
pub struct SpriteBatch {
    /// Index into `Layers::images`.
    pub image: usize,
    pub blend: crate::layers::Blend,
    /// Clip-space corners sorted far to near.
    pub sprites: Vec<ClipSprite>,
}

/// A billboard projected to clip space (x, y, z, w; the depth test divides by `w`).
pub struct ClipSprite {
    pub corners: [[f32; 4]; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
}

/// HDR bloom settings (`bloomhdr*` of the scene).
#[derive(Debug, Clone, Copy)]
pub struct Bloom {
    pub strength: f32,
    pub threshold: f32,
    pub feather: f32,
    pub scatter: f32,
    pub iterations: u32,
    pub tint: [f32; 3],
}

/// Vertex layout of `.mdl` meshes as uploaded: position, normal, tangent, uv.
pub const MODEL_LAYOUT: [VertexAttribute; 4] = [VertexAttribute::Position, VertexAttribute::Normal, VertexAttribute::Tangent, VertexAttribute::Uv];

pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut o = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}

fn translate([x, y, z]: [f32; 3]) -> Mat4 {
    let mut m = IDENTITY;
    m[12] = x;
    m[13] = y;
    m[14] = z;
    m
}

fn scale([x, y, z]: [f32; 3]) -> Mat4 {
    let mut m = IDENTITY;
    m[0] = x;
    m[5] = y;
    m[10] = z;
    m
}

fn axis_rotation(axis: usize, a: f32) -> Mat4 {
    let (s, c) = a.sin_cos();
    let mut m = IDENTITY;
    let (i, j) = match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    m[i * 4 + i] = c;
    m[j * 4 + i] = -s;
    m[i * 4 + j] = s;
    m[j * 4 + j] = c;
    m
}

/// Euler angles (radians) to a rotation; X applied first, then Y, then Z
/// (`WALLORA_EULER` = order of application, for checking against the engine).
pub fn rotation([x, y, z]: [f32; 3]) -> Mat4 {
    let order = std::env::var("WALLORA_EULER").unwrap_or_else(|_| "xyz".into());
    let mut m = IDENTITY;
    for ch in order.chars() {
        let (axis, a) = match ch {
            'x' => (0, x),
            'y' => (1, y),
            _ => (2, z),
        };
        m = mul(&axis_rotation(axis, a), &m);
    }
    m
}

/// Perspective projection, vertical field of view in degrees, depth 0..1.
fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y.to_radians() * 0.5).tan();
    let mut m = [0.0; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = far / (near - far);
    m[11] = -1.0;
    m[14] = near * far / (near - far);
    m
}

/// The shadow-casting light's clip matrix (to render its map) and lookup matrix (to sample it
/// back), for the world bounds `lo..hi` seen along `shine`.
fn shadow_matrices(lo: [f32; 3], hi: [f32; 3], shine: [f32; 3]) -> (Mat4, Mat4) {
    let centre = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let eye = [centre[0] - shine[0] * 1000.0, centre[1] - shine[1] * 1000.0, centre[2] - shine[2] * 1000.0];
    let up = if shine[1].abs() > 0.99 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let view = look_at(eye, centre, up);
    // World bounds seen from the light, grown a little (acne margin).
    let mut slo = [f32::MAX; 3];
    let mut shi = [f32::MIN; 3];
    for corner in [[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [lo[0], hi[1], lo[2]], [hi[0], hi[1], lo[2]], [lo[0], lo[1], hi[2]], [hi[0], lo[1], hi[2]], [lo[0], hi[1], hi[2]], [hi[0], hi[1], hi[2]]] {
        let p = [view[0] * corner[0] + view[4] * corner[1] + view[8] * corner[2] + view[12], view[1] * corner[0] + view[5] * corner[1] + view[9] * corner[2] + view[13], view[2] * corner[0] + view[6] * corner[1] + view[10] * corner[2] + view[14]];
        for k in 0..3 {
            slo[k] = slo[k].min(p[k]);
            shi[k] = shi[k].max(p[k]);
        }
    }
    let m = 5.0;
    if std::env::var_os("WALLORA_DUMP_SHADOW").is_some() {
        eprintln!("SHADOW BOUNDS slo {:?} shi {:?}", slo, shi);
    }
    let (w, h) = (shi[0] - slo[0] + 2.0 * m, shi[1] - slo[1] + 2.0 * m);
    // The view z grows towards the light (`look_at` looks down −z): the nearest bounds edge is
    // `shi[2]`, so the depth range runs nearest → 0, farthest → 1.
    let (near, far) = (shi[2] + m, slo[2] - m);
    // Recentre the light-space bounds on the origin before the ortho boxes: the offset is the
    // middle of the bounds *as the light sees them*. Pushing a world point through the view
    // instead put the map off the geometry as soon as the scene was not centred on the origin.
    let mut recenter = IDENTITY;
    recenter[12] = -(slo[0] + shi[0]) / 2.0;
    recenter[13] = -(slo[1] + shi[1]) / 2.0;
    let centred = mul(&recenter, &view);
    // Render: clip space (x/y in [−1..1], depth already in [0..1], the WebGPU range). The
    // bounds are already centred on the origin, so the offsets stay zero.
    let mut proj = [0.0; 16];
    proj[0] = 2.0 / w;
    proj[5] = 2.0 / h;
    // `far < near` (the depth range runs towards the light): guard on the magnitude.
    let z_span = (far - near).abs().max(1e-3) * (far - near).signum();
    proj[10] = 1.0 / z_span;
    proj[12] = 0.0;
    proj[13] = 0.0;
    proj[14] = -near / z_span;
    proj[15] = 1.0;
    let proj = mul(&proj, &centred);
    // Lookup: map coordinates as the framebuffer stores them (columns grow with +x, rows grow
    // with −y), so a fragment lands on the texel the shader samples back. The same centred
    // view applies once; the depth uses the raw ortho range (the pass writes clip z/w).
    let mut lookup = [0.0; 16];
    lookup[0] = 1.0 / w;
    lookup[5] = -1.0 / h;
    lookup[10] = 1.0 / z_span;
    lookup[12] = 0.5;
    lookup[13] = 0.5;
    lookup[14] = -near / z_span;
    lookup[15] = 1.0;
    let lookup = mul(&lookup, &centred);
    (proj, lookup)
}


fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn look_at(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> Mat4 {
    let f = normalize(sub(center, eye));
    let s = normalize(cross(f, up));
    let u = cross(s, f);
    [s[0], u[0], -f[0], 0.0, s[1], u[1], -f[1], 0.0, s[2], u[2], -f[2], 0.0, -dot(s, eye), -dot(u, eye), dot(f, eye), 1.0]
}

/// Rotates a direction by the upper 3×3 of `m`.
fn turn(m: &Mat4, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r] * v[0] + m[4 + r] * v[1] + m[8 + r] * v[2])
}

/// Inverse of a rotation · translation (no scale).
fn rigid_inverse(m: &Mat4) -> Mat4 {
    let mut o = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            o[c * 4 + r] = m[r * 4 + c];
        }
    }
    let t = [m[12], m[13], m[14]];
    for r in 0..3 {
        o[12 + r] = -(0..3).map(|k| o[k * 4 + r] * t[k]).sum::<f32>();
    }
    o
}

/// Inverse transpose of the upper 3×3 (normals), as a column-major 3×3.
pub fn normal_matrix(m: &Mat4) -> [f32; 9] {
    let a = |r: usize, c: usize| m[c * 4 + r];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    let d = if det.abs() < 1e-20 { 1.0 } else { 1.0 / det };
    // Cofactor matrix / det = inverse transpose.
    let cof = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        (a(r1, c1) * a(r2, c2) - a(r1, c2) * a(r2, c1)) * d
    };
    let mut o = [0.0; 9];
    for c in 0..3 {
        for r in 0..3 {
            o[c * 3 + r] = cof(r, c);
        }
    }
    o
}

fn vec3(l: &Option<Live>, user: &UserValues, default: [f32; 3]) -> [f32; 3] {
    l.as_ref().and_then(|l| l.vec3(user)).unwrap_or(default)
}

/// A value of `other` (light fields): number, "x y z", or a scripted `{value}`.
fn other_floats(o: &Object, key: &str) -> Option<Vec<f32>> {
    let v = o.other.get(key)?;
    let v = v.get("value").unwrap_or(v);
    match v {
        Json::Number(n) => Some(vec![n.as_f64()? as f32]),
        Json::String(s) => s.split_whitespace().map(|x| x.parse().ok()).collect(),
        _ => None,
    }
}

fn local(o: &Object, user: &UserValues) -> Mat4 {
    let t = translate(vec3(&o.origin, user, [0.0; 3]));
    let r = rotation(vec3(&o.angles, user, [0.0; 3]));
    let s = scale(vec3(&o.scale, user, [1.0; 3]));
    mul(&t, &mul(&r, &s))
}

/// World matrix and visibility of an object (parents included).
fn world(o: &Object, by_id: &HashMap<i64, &Object>, user: &UserValues) -> (Mat4, bool) {
    let mut m = local(o, user);
    let mut visible = o.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
    let mut p = o.parent;
    for _ in 0..64 {
        let Some(parent) = p.and_then(|id| by_id.get(&id)) else { break };
        m = mul(&local(parent, user), &m);
        visible &= parent.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
        p = parent.parent;
    }
    (m, visible)
}

/// True when the scene is drawn in perspective (3D scene).
pub fn is_3d(scene: &Scene) -> bool {
    scene.general.get("orthogonalprojection").is_none_or(|v| v.value.is_null())
}

/// Whether a layer carries `perspective: true` (itself or a parent) and left the canvas plane:
/// turned about X or Y, or at a depth (itself or a parent). Wallpaper Engine sees such a layer
/// through the scene's perspective camera (`ortho_perspective_view`). One that lies in the plane
/// — as every `perspective: true` layer of the corpus does — is a flat layer like the others.
pub fn out_of_plane(o: &Object, by_id: &HashMap<i64, &Object>, user: &UserValues) -> bool {
    let (mut flagged, mut tilted) = (false, false);
    let mut cur = Some(o);
    for _ in 0..64 {
        let Some(obj) = cur else { break };
        flagged |= obj.other.get("perspective").and_then(Json::as_bool) == Some(true);
        tilted |= vec3(&obj.origin, user, [0.0; 3])[2] != 0.0 || vec3(&obj.angles, user, [0.0; 3])[..2] != [0.0; 2];
        cur = obj.parent.and_then(|id| by_id.get(&id)).copied();
    }
    flagged && tilted
}

/// The perspective camera of an orthogonal scene's `perspective: true` layers: in front of the
/// canvas centre, far enough that the canvas plane fills `perspectiveoverridefov` (90° when the
/// scene leaves it out) — a layer lying in that plane lands where the flat pass draws it, and
/// one that comes nearer grows away from the centre. The scene's own camera and zoom are left
/// out: the flat pass draws the canvas without them. Returns the eye and the view projection
/// over the canvas's proportions.
pub fn ortho_perspective_view(scene: &Scene, user: &UserValues, (width, height): (u32, u32)) -> ([f32; 3], Mat4) {
    let number = |k: &str, default: f32| scene.general.get(k).and_then(|l| l.f32(user)).filter(|v| v.is_finite()).unwrap_or(default);
    // A field of view the scene cannot mean (none, or a straight line) would put the camera nowhere.
    let fov = match number("perspectiveoverridefov", 90.0) {
        f if (1.0..179.0).contains(&f) => f,
        _ => 90.0,
    };
    let (w, h) = (width as f32, height as f32);
    let eye = [w / 2.0, h / 2.0, (h / 2.0) / (fov.to_radians() * 0.5).tan()];
    let view = look_at(eye, [w / 2.0, h / 2.0, 0.0], [0.0, 1.0, 0.0]);
    let (near, far) = (number("nearz", 0.01).max(1e-4), number("farz", 10000.0).max(1.0));
    (eye, mul(&perspective(fov, w / h.max(1.0), near, far), &view))
}

/// The `perspective: true` image layers of an orthogonal scene that left the canvas plane, as
/// meshes for the perspective pass, sorted by their place in the scene (the renderer cuts this
/// list at each flat layer, whatever the layers' blending), with the id of every layer taken:
/// the flat pass skips those, and only those — one whose material cannot be drawn stays in it.
/// Layers with an effect chain of their own, and layers another one's effect reads, stay in the
/// flat pass too (which applies the effects; the perspective pass draws raw textures only).
pub fn ortho_layer_meshes(scene: &Scene, assets: &Assets, user: &UserValues, cache: &mut Cache, time: f32, read_by_others: &HashSet<i64>) -> (Vec<MeshDraw>, HashSet<i64>) {
    let by_id: HashMap<i64, &Object> = scene.objects.iter().map(|o| (o.id, o)).collect();
    let (mut meshes, mut taken) = (Vec::new(), HashSet::new());
    for (index, o) in scene.objects.iter().enumerate() {
        if o.kind() != ObjectKind::Image || !o.effects.is_empty() || read_by_others.contains(&o.id) || !out_of_plane(o, &by_id, user) {
            continue;
        }
        let (matrix, visible) = world(o, &by_id, user);
        if !visible {
            continue;
        }
        if let Some(mut draw) = image_quad_mesh(o, matrix, assets, cache, user, time, false) {
            draw.order = index;
            meshes.push(draw);
            taken.insert(o.id);
        }
    }
    (meshes, taken)
}

/// One image layer as a quad mesh for the 3D pass (local corners, world `matrix` carries
/// origin/angles/scale). `None` when the layer has no usable material or texture.
pub fn image_quad_mesh(o: &Object, matrix: Mat4, assets: &Assets, cache: &mut Cache, user: &UserValues, time: f32, hdr: bool) -> Option<MeshDraw> {
    let model = o.image.as_deref().and_then(|p| assets.json(p))?;
    let pass = model.get("material").and_then(Json::as_str).and_then(|p| assets.json(p)).and_then(|m| m.get("passes")?.get(0).cloned())?;
    if pass.get("textures").and_then(|t| t.get(0)).and_then(Json::as_str).is_some_and(|n| n.starts_with("_rt_")) {
        return None;
    }
    let tex_name = crate::layers::pass_texture(&pass, 0, user)
        .or_else(|| pass.get("textures").and_then(|t| t.get(0)).and_then(Json::as_str).map(str::to_string))
        .unwrap_or_else(|| "\0white".into());
    let image = load(cache, assets, &tex_name, time)?;
    let img = cache.image(image);
    let def = [(img.uv[2] - img.uv[0]) * img.width as f32, (img.uv[3] - img.uv[1]) * img.height as f32, 0.0];
    let size = o.size.as_ref().and_then(|l| wallora_scene::live::as_vec3(&l.resolve(user))).unwrap_or(def);
    let (w, h) = (size[0] / 2.0, size[1] / 2.0);
    let al = o.other.get("alignment").and_then(Json::as_str).unwrap_or("center");
    let (dx, dy) = (
        if al.contains("left") { w } else if al.contains("right") { -w } else { 0.0 },
        if al.contains("top") { -h } else if al.contains("bottom") { h } else { 0.0 },
    );
    let uv = crate::layers::frame_at(&img.frames, time).unwrap_or(img.uv);
    let [r, g, b] = vec3(&o.color, user, [1.0; 3]);
    let k = o.brightness.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
    let a = o.alpha.as_ref().and_then(|l| l.f32(user)).unwrap_or(1.0);
    let tint = [r * k, g * k, b * k, a];
    let pos = [[-w + dx, -h + dy, 0.0], [w + dx, -h + dy, 0.0], [w + dx, h + dy, 0.0], [-w + dx, h + dy, 0.0]];
    let uvs = [[uv[0], uv[3]], [uv[2], uv[3]], [uv[2], uv[1]], [uv[0], uv[1]]];
    let mut vertices = Vec::with_capacity(4 * 16);
    for (p, t) in pos.iter().zip(uvs.iter()) {
        vertices.extend_from_slice(&[p[0], p[1], p[2], 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, t[0], t[1], tint[0], tint[1], tint[2], tint[3]]);
    }
    let mut combos: BTreeMap<String, i64> = json_map(pass.get("combos")).into_iter().filter_map(|(k, v)| Some((k, v.as_i64()?))).collect();
    let f = cache.image(image).format;
    if f != 0 {
        combos.entry("TEX0FORMAT".into()).or_insert(f as i64);
    }
    if hdr && !std::env::var("WALLORA_3D_DEBUG").is_ok_and(|d| d.contains("nohdrcombo")) {
        combos.insert("HDR".into(), 1);
    }
    let flag = |k: &str| pass.get(k).and_then(Json::as_str).is_none_or(|v| v != "disabled");
    let mut textures = vec![(0u32, image)];
    if let Some(list) = pass.get("textures").and_then(Json::as_array) {
        for (slot, t) in list.iter().enumerate().skip(1) {
            let chosen = crate::layers::pass_texture(&pass, slot, user);
            if let Some(name) = chosen.as_deref().or(t.as_str()).filter(|n| !n.starts_with("_rt_"))
                && let Some(i) = load(cache, assets, name, time)
            {
                textures.push((slot as u32, i));
                let f = cache.image(i).format;
                if f != 0 {
                    combos.entry(format!("TEX{slot}FORMAT")).or_insert(f as i64);
                }
            }
        }
    }
    let blend = blend_of(&pass);
    Some(MeshDraw {
        name: o.name.clone(),
        shader: pass.get("shader").and_then(Json::as_str).unwrap_or("genericimage4").to_string(),
        combos,
        blend,
        textures,
        targets: Vec::new(),
        constants: json_map(pass.get("constantshadervalues")),
        format: vec![VertexAttribute::Position, VertexAttribute::Normal, VertexAttribute::Tangent, VertexAttribute::Uv, VertexAttribute::Color],
        vertices: Arc::new(vertices),
        indices: Arc::new(vec![0u16, 1, 2, 0, 2, 3]),
        model: matrix,
        // The engine's image shaders take the layer's tint from `g_Color4` (the vertex colour
        // is theirs only with the VERTEXCOLOR combo).
        color: tint,
        order: usize::MAX,
        raster: Raster {
            depth: true,
            depth_test: flag("depthtest"),
            // A blended surface must not write depth: whatever is drawn after it, behind it,
            // would disappear instead of showing through.
            depth_write: blend == crate::layers::Blend::Normal && flag("depthwrite"),
            cull: match pass.get("cullmode").and_then(Json::as_str) {
                Some("nocull") => 0,
                _ => 1,
            },
        },
    })
}

/// Meshes of a model, uploaded once: (vertices in `MODEL_LAYOUT`, indices, material path).
pub type ModelMeshes = Arc<Vec<(Arc<Vec<f32>>, Arc<Vec<u16>>, String)>>;

pub fn build(scene: &Scene, assets: &Assets, user: &UserValues, cache: &mut Cache, (width, height): (u32, u32), time: f32) -> Scene3d {
    let by_id: HashMap<i64, &Object> = scene.objects.iter().map(|o| (o.id, o)).collect();
    let general = |k: &str| scene.general.get(k);
    let gf = |k: &str, d: f32| general(k).and_then(|l| l.f32(user)).unwrap_or(d);
    let aspect = width as f32 / height.max(1) as f32;

    // Camera: the scene's camera object when it has one, else the editor camera (eye, center, up).
    let camera = scene.objects.iter().find(|o| o.other.get("camera").is_some_and(|c| c.as_str() == Some("default")));
    let (view, eye, fov) = match camera {
        Some(c) => {
            let (m, _) = world(c, &by_id, user);
            // Camera frame without its scale.
            let pos = [m[12], m[13], m[14]];
            let r = rotation(vec3(&c.angles, user, [0.0; 3]));
            let frame = mul(&translate(pos), &r);
            let fov = c.other.get("fov").and_then(Json::as_f64).map_or(gf("fov", 50.0), |f| f as f32);
            (rigid_inverse(&frame), pos, fov)
        }
        None => {
            let p = |s: &Option<String>, d: [f32; 3]| {
                s.as_deref().and_then(|s| {
                    let v: Vec<f32> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    (v.len() == 3).then(|| [v[0], v[1], v[2]])
                })
                .unwrap_or(d)
            };
            let eye = p(&scene.camera.eye, [0.0, 0.0, 1.0]);
            let center = p(&scene.camera.center, [0.0; 3]);
            let up = p(&scene.camera.up, [0.0, 1.0, 0.0]);
            (look_at(eye, center, up), eye, gf("fov", 50.0))
        }
    };
    let (near, far) = (gf("nearz", 0.01).max(1e-4), gf("farz", 10000.0));
    let view_projection = mul(&perspective(fov, aspect, near, far), &view);

    // Lights: directional ones shine along their local −Z (`WALLORA_LIGHT_AXIS` to check others);
    // point and spot lights sit at their world origin with the engine's radius/exponent falloff.
    let axis = match std::env::var("WALLORA_LIGHT_AXIS").as_deref() {
        Ok("+z") => [0.0, 0.0, 1.0],
        Ok("-y") => [0.0, -1.0, 0.0],
        Ok("+y") => [0.0, 1.0, 0.0],
        Ok("-x") => [-1.0, 0.0, 0.0],
        Ok("+x") => [1.0, 0.0, 0.0],
        _ => [0.0, 0.0, -1.0],
    };
    let mut lights = Vec::new();
    let mut point = Vec::new();
    let mut spot = Vec::new();
    let mut shadow_light: Option<(usize, [f32; 3])> = None;
    for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Light) {
        let Some(kind) = o.light.as_deref() else { continue };
        let is_point = kind.contains("pointlight");
        let is_spot = kind.contains("spotlight");
        if !kind.contains("directional") && !is_point && !is_spot {
            continue;
        }
        let (m, visible) = world(o, &by_id, user);
        if !visible {
            continue;
        }
        let color = vec3(&o.color, user, [1.0; 3]);
        let intensity = other_floats(o, "intensity").and_then(|v| v.first().copied()).unwrap_or(1.0);
        if kind.contains("directional") {
            let shine = normalize(turn(&m, axis));
            if kind.contains("shadow") && shadow_light.is_none() {
                shadow_light = Some((lights.len(), shine));
            }
            lights.push(([-shine[0], -shine[1], -shine[2]], color.map(|c| c * intensity)));
        }
        if is_point || is_spot {
            // The shader contract multiplies the radiance by the intensity twice (`.w * .w` of the
            // engine's packing); we fold it here. Radius/exponent: the editor's falloff settings,
            // key names as exported by the editor (`radius`, `exponent`) — 🟡 no real fund with a
            // point light is in the corpus to check them against.
            let f = |keys: &[&str], d: f32| {
                keys.iter().find_map(|k| other_floats(o, k).and_then(|v| v.first().copied())).unwrap_or(d)
            };
            let radiance = color.map(|c| c * intensity * intensity);
            let origin = [m[12], m[13], m[14]];
            let radius = f(&["radius"], 1000.0).max(1e-3);
            let exponent = f(&["exponent"], 1.0).max(1e-3);
            if is_spot {
                let dir = normalize(turn(&m, axis));
                let cos = |deg: f32| deg.to_radians().cos();
                let inner = cos(f(&["innerangle", "inner"], 30.0));
                let outer = cos(f(&["outerangle", "outer"], 45.0));
                spot.push(Spot { origin, color: radiance, direction: dir, inner, outer, radius, exponent });
            } else {
                point.push((origin, radiance, radius, exponent));
            }
        }
    }

    let hdr = general("hdr").and_then(|l| l.bool(user)).unwrap_or(false);
    let mut opaque = Vec::new();
    let mut blended = Vec::new();
    for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Model) {
        let (matrix, visible) = world(o, &by_id, user);
        if !visible {
            continue;
        }
        let Some(path) = o.model.as_deref() else { continue };
        let Some(meshes) = cache.model_meshes(assets, path) else { continue };
        for (vertices, indices, material) in meshes.iter() {
            if indices.is_empty() {
                continue;
            }
            if std::env::var("WALLORA_3D_ONLY").is_ok_and(|only| !only.split(',').any(|w| material.contains(w))) {
                continue;
            }
            let Some(pass) = assets.json(material).and_then(|m| m.get("passes")?.get(0).cloned()) else {
                assets.issue("material", material, "material of a model missing");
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
                let f = cache.image(i).format;
                if f != 0 {
                    combos.entry(format!("TEX{slot}FORMAT")).or_insert(f as i64);
                }
            }
            // HDR scenes: materials apply their `brightness` (values above 1 feed the bloom).
            if hdr && !std::env::var("WALLORA_3D_DEBUG").is_ok_and(|d| d.contains("nohdrcombo")) {
                combos.insert("HDR".into(), 1);
            }
            let blending = pass.get("blending").and_then(Json::as_str).unwrap_or("normal");
            let blend = if blending == "alphatocoverage" {
                // The shader sharpens its alpha to 0 or 1 (`ALPHATOCOVERAGE`); blended, that cuts
                // the shape out (eye highlights) without multisampling.
                combos.insert("ALPHATOCOVERAGE".into(), 1);
                crate::layers::Blend::Translucent
            } else {
                blend_of(&pass)
            };
            let flag = |k: &str| pass.get(k).and_then(Json::as_str).is_none_or(|v| v != "disabled");
            let raster = Raster {
                depth: true,
                depth_test: flag("depthtest"),
                // A blended surface must not write depth: whatever is drawn after it, behind it,
                // would disappear instead of showing through.
                depth_write: blend == crate::layers::Blend::Normal && flag("depthwrite"),
                cull: match pass.get("cullmode").and_then(Json::as_str) {
                    Some("nocull") => 0,
                    _ => match std::env::var("WALLORA_CULL").as_deref() {
                        Ok("front") => 2,
                        Ok("none") => 0,
                        _ => 1,
                    },
                },
            };
            // Constants as the material scripts left them this frame (`model_materials`).
            let live = scene.model_materials.iter().find(|m| m.object == o.id && &m.path == material).filter(|_| !std::env::var("WALLORA_3D_DEBUG").is_ok_and(|d| d.contains("nomatscripts")));
            let constants = json_map(pass.get("constantshadervalues"))
                .into_iter()
                .map(|(k, v)| {
                    let v = match live.and_then(|m| m.constants.get(&k)) {
                        Some(l) => l.resolve(user),
                        None if v.get("script").is_some() => v.get("value").cloned().unwrap_or(Json::Null),
                        None => v,
                    };
                    (k, v)
                })
                .collect();
            let draw = MeshDraw {
                name: o.name.clone(),
                shader: pass.get("shader").and_then(Json::as_str).unwrap_or("generic4").to_string(),
                combos,
                blend,
                textures,
                targets,
                constants,
                format: MODEL_LAYOUT.to_vec(),
                vertices: vertices.clone(),
                indices: indices.clone(),
                model: matrix,
                color: [1.0; 4],
                order: usize::MAX,
                raster,
            };
            if blend == crate::layers::Blend::Normal { opaque.push(draw) } else { blended.push(draw) }
        }
    }
    // Image layers of a 3D scene stand in the scene's space: a quad in the object's own plane,
    // placed by origin, angles and scale. Their 2D quad (kept by `Layers::build` when an effect
    // reads it) only feeds composites; effects of the layer itself are not drawn into the 3D picture.
    for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Image) {
        let (matrix, visible) = world(o, &by_id, user);
        if !visible {
            continue;
        }
        if let Some(draw) = image_quad_mesh(o, matrix, assets, cache, user, time, hdr) {
            if draw.blend == crate::layers::Blend::Normal { opaque.push(draw) } else { blended.push(draw) }
        }
    }
    opaque.extend(blended);

    // Particle systems: billboards in the object's world matrix, camera-facing (right/up of the
    // view), drawn after every mesh, depth-tested but not written.
    let mut sprite_batches: Vec<SpriteBatch> = Vec::new();
    {
        let (right, up) = (turn(&view, [1.0, 0.0, 0.0]), turn(&view, [0.0, 1.0, 0.0]));
        for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Particle) {
            let (matrix, visible) = world(o, &by_id, user);
            if !visible {
                continue;
            }
            let Some(def) = o.particle.as_deref().and_then(|p| assets.json(p)) else { continue };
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
            // Child systems are drawn under their parent at the same place (as the 2D pass does).
            let mut systems = Vec::new();
            if let Some(root) = def.as_object() {
                for c in root.get("children").and_then(Json::as_array).into_iter().flatten() {
                    if let Some(cd) = c.get("name").and_then(Json::as_str).and_then(|n| assets.json(n)) {
                        systems.push(cd);
                    }
                }
            }
            systems.push(def);
            for (index, def) in systems.into_iter().enumerate() {
                let system = crate::particles::System::new(def, overrides.as_ref());
                let Ok(picture) = crate::layers::particle_picture(cache, assets, &system, time) else { continue };
                let seed = (o.id as u64) << 8 ^ index as u64 ^ 0x5eed;
                let run = cache.runs.entry((o.id, index)).or_insert_with(|| crate::particles::Run::new(&system, seed));
                run.advance(&system, (system.starttime + time).max(0.0), 30.0);
                // Uniform world scale of the object (snow of 蓮之空: 0.1).
                let m = &matrix;
                let det = (m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9]) + m[8] * (m[1] * m[6] - m[2] * m[5])).abs();
                let scale = det.sqrt();
                let place = |p: [f32; 3]| {
                    [m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12], m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13], m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]]
                };
                let billboards = system.sprites3d(&run.alive, time, place, right, up, scale, &picture.frames, &picture.times);
                let project = |p: [f32; 3]| -> [f32; 4] {
                    [
                        view_projection[0] * p[0] + view_projection[4] * p[1] + view_projection[8] * p[2] + view_projection[12],
                        view_projection[1] * p[0] + view_projection[5] * p[1] + view_projection[9] * p[2] + view_projection[13],
                        view_projection[2] * p[0] + view_projection[6] * p[1] + view_projection[10] * p[2] + view_projection[14],
                        view_projection[3] * p[0] + view_projection[7] * p[1] + view_projection[11] * p[2] + view_projection[15],
                    ]
                };
                let mut sprites: Vec<ClipSprite> = billboards
                    .into_iter()
                    .filter_map(|sp| {
                        let clip: Vec<_> = sp.corners.iter().map(|c| project(*c)).collect();
                        // Behind the camera (or clipped to nothing): dropped, the GPU cannot clip a
                        // pre-projected triangle across w = 0.
                        if clip.iter().any(|q| q[3] <= 1e-3) {
                            return None;
                        }
                        Some(ClipSprite {
                            corners: [clip[0], clip[1], clip[2], clip[3]],
                            uv: sp.uv,
                            color: [sp.color[0] * picture.overbright, sp.color[1] * picture.overbright, sp.color[2] * picture.overbright, sp.color[3]],
                        })
                    })
                    .collect();
                // Painter's algorithm inside the batch: far first (`w` is the view distance).
                sprites.sort_by(|a, b| {
                    let wa = a.corners.iter().map(|c| c[3]).sum::<f32>();
                    let wb = b.corners.iter().map(|c| c[3]).sum::<f32>();
                    wb.partial_cmp(&wa).unwrap_or(std::cmp::Ordering::Equal)
                });
                if !sprites.is_empty() {
                    sprite_batches.push(SpriteBatch { image: picture.image, blend: picture.blend, sprites });
                }
            }
        }
    }

    let color = |k: &str| general(k).and_then(|l| l.vec3(user)).unwrap_or([1.0; 3]);
    let bloom = (hdr && general("bloom").and_then(|l| l.bool(user)).unwrap_or(false)).then(|| Bloom {
        strength: gf("bloomhdrstrength", 2.0),
        threshold: gf("bloomhdrthreshold", 1.0),
        feather: gf("bloomhdrfeather", 0.1),
        scatter: gf("bloomhdrscatter", 1.0),
        iterations: gf("bloomhdriterations", 5.0).clamp(1.0, 10.0) as u32,
        tint: general("bloomtint").and_then(|l| l.vec3(user)).unwrap_or([1.0; 3]),
    });
    let clear = if general("clearenabled").and_then(|l| l.bool(user)).unwrap_or(true) {
        general("clearcolor").and_then(|l| l.vec3(user)).unwrap_or([0.0; 3])
    } else {
        [0.0; 3]
    };
    // The shadow-casting directional light: a `…shadow` kind casts (the plain kinds never do, as
    // the engine only asks the shadow kinds for maps). Its map covers the drawn meshes' bounds,
    // seen along the light's shining direction, orthographically, mapped to [0..1]³.
    let shadow = shadow_light.and_then(|(index, shine)| {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        let mut place = |p: [f32; 3]| {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        };
        for mesh in opaque.iter().filter(|m| m.blend == crate::layers::Blend::Normal) {
            let stride: usize = mesh.format.iter().map(|a| a.floats()).sum();
            for v in mesh.vertices.chunks(stride) {
                place([mesh.model[0] * v[0] + mesh.model[4] * v[1] + mesh.model[8] * v[2] + mesh.model[12], mesh.model[1] * v[0] + mesh.model[5] * v[1] + mesh.model[9] * v[2] + mesh.model[13], mesh.model[2] * v[0] + mesh.model[6] * v[1] + mesh.model[10] * v[2] + mesh.model[14]]);
            }
        }
        // Nothing opaque to cast: no shadow map at all (the pass used to panic on an empty one).
        if lo[0] > hi[0] {
            return None;
        }
        let (clip, lookup) = shadow_matrices(lo, hi, shine);
        Some((index, clip, lookup))
    });
    let mut out = Scene3d {
        view_projection,
        eye,
        lights,
        point,
        spot,
        shadow,
        ambient: color("ambientcolor"),
        skylight: color("skylightcolor"),
        meshes: opaque,
        sprites: sprite_batches,
        clear,
        no_clear: false,
        hdr,
        bloom,
    };
    // Debugging: WALLORA_3D_DEBUG=nolights,noambient,unlit,nobloom,nomatscripts,bloomx=K;
    // WALLORA_3D_ONLY=word1,word2 draws only the meshes whose material path holds a word.
    let debug = std::env::var("WALLORA_3D_DEBUG").unwrap_or_default();
    if let Some(k) = debug.split(',').find_map(|p| p.strip_prefix("bloomx=")?.parse::<f32>().ok())
        && let Some(b) = &mut out.bloom
    {
        b.strength *= k;
    }
    if debug.contains("nobloom") {
        out.bloom = None;
    }
    if debug.contains("nolights") {
        out.lights.clear();
    }
    if debug.contains("noambient") {
        out.ambient = [0.0; 3];
        out.skylight = [0.0; 3];
    }
    if debug.contains("unlit") {
        for m in &mut out.meshes {
            m.combos.insert("LIGHTING".into(), 0);
        }
    }
    if !debug.is_empty() {
        eprintln!("3D: eye {:?}, {} lights {:?}, {} meshes, {} sprite batches ({} sprites)", out.eye, out.lights.len(), out.lights, out.meshes.len(), out.sprites.len(), out.sprites.iter().map(|b| b.sprites.len()).sum::<usize>());
    }
    out
}

/// The perspective pass of an orthogonal scene: its `perspective: true` layers that left the
/// canvas plane (`meshes`, in the scene's order), seen by the fitted camera over what the flat
/// pass paints — the player draws each among the flat layers, at its place. No lights, no HDR:
/// the scene is a flat one.
pub fn build_ortho_perspective(scene: &Scene, user: &UserValues, (width, height): (u32, u32), meshes: Vec<MeshDraw>) -> Scene3d {
    let (eye, view_projection) = ortho_perspective_view(scene, user, (width, height));
    Scene3d {
        view_projection,
        eye,
        lights: Vec::new(),
        point: Vec::new(),
        spot: Vec::new(),
        shadow: None,
        ambient: [0.0; 3],
        skylight: [0.0; 3],
        meshes,
        sprites: Vec::new(),
        clear: [0.0; 3],
        no_clear: true,
        hdr: false,
        bloom: None,
    }
}

/// Reads the constants of the 3D models' materials into the scene (`Scene::model_materials`), so
/// their scripts run with the others. Call once after loading the scene.
pub fn attach_model_materials(scene: &mut Scene, assets: &Assets) {
    let mut out = Vec::new();
    for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Model) {
        let Some(model) = o.model.as_deref().and_then(|p| assets.get(p)).and_then(|b| wallora_formats::mdl::Model::parse(&b).ok()) else { continue };
        let mut seen = std::collections::HashSet::new();
        for mesh in &model.meshes {
            if !seen.insert(mesh.material.clone()) {
                continue;
            }
            let Some(pass) = assets.json(&mesh.material).and_then(|m| m.get("passes")?.get(0).cloned()) else { continue };
            let constants: BTreeMap<String, Live> = json_map(pass.get("constantshadervalues"))
                .into_iter()
                .filter_map(|(k, v)| Some((k, serde_json::from_value::<Live>(v).ok()?)))
                .collect();
            if constants.values().any(|l| l.script.is_some()) {
                out.push(wallora_scene::ModelMaterial { object: o.id, path: mesh.material.clone(), constants });
            }
        }
    }
    scene.model_materials = out;
}

/// Flattens an `.mdl` mesh to `MODEL_LAYOUT` floats.
pub fn flatten(mesh: &wallora_formats::mdl::Mesh) -> Vec<f32> {
    let mut v = Vec::with_capacity(mesh.vertices.len() * 12);
    for x in &mesh.vertices {
        v.extend_from_slice(&x.position);
        v.extend_from_slice(&x.normal);
        v.extend_from_slice(&x.tangent);
        v.extend_from_slice(&x.uv);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_map_covers_a_scene_that_is_not_centred_on_the_origin() {
        let corners = |lo: [f32; 3], hi: [f32; 3]| {
            let mut out = Vec::new();
            for x in [lo[0], hi[0]] {
                for y in [lo[1], hi[1]] {
                    for z in [lo[2], hi[2]] {
                        out.push([x, y, z]);
                    }
                }
            }
            out
        };
        let clip_of = |m: &Mat4, p: [f32; 3]| {
            let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
            [
                (m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w,
                (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w,
                (m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]) / w,
            ]
        };
        // A scene off the origin, lit from above and from the side: every corner of its bounds
        // must land inside the map, or the geometry it casts is cut off — an empty map.
        for (lo, hi, shine) in [
            ([10.0, 0.0, -1.0], [12.0, 2.0, 1.0], [0.0, -1.0, 0.0]),
            ([-40.0, 7.0, 3.0], [-38.0, 9.0, 5.0], [0.29, -0.91, 0.29]),
        ] {
            let (clip, _) = shadow_matrices(lo, hi, shine);
            for c in corners(lo, hi) {
                let p = clip_of(&clip, c);
                assert!(p[0].abs() <= 1.0 && p[1].abs() <= 1.0, "{c:?} lands outside the map: {p:?}");
                assert!((0.0..=1.0).contains(&p[2]), "{c:?} lands outside the depth range: {p:?}");
            }
        }
    }

    #[test]
    fn camera_looks_down_minus_z() {
        let v = look_at([0.0, 0.0, 1.0], [0.0; 3], [0.0, 1.0, 0.0]);
        let p = perspective(50.0, 1.0, 0.1, 100.0);
        let m = mul(&p, &v);
        // The origin, 1 unit in front of the camera, lands in the centre, depth inside 0..1.
        let clip = [0, 1, 2, 3].map(|r| m[12 + r]);
        assert!(clip[0].abs() < 1e-6 && clip[1].abs() < 1e-6);
        let z = clip[2] / clip[3];
        assert!(z > 0.0 && z < 1.0, "{z}");
        // A camera frame and its rigid inverse cancel out.
        let f = mul(&translate([1.0, 2.0, 3.0]), &rotation([0.3, -0.7, 0.2]));
        let i = mul(&rigid_inverse(&f), &f);
        for (a, b) in i.iter().zip(IDENTITY.iter()) {
            assert!((a - b).abs() < 1e-5);
        }
        // Normal matrix of a uniform scale · rotation: the rotation, scaled by 1/s.
        let n = normal_matrix(&mul(&rotation([0.0, 0.5, 0.0]), &scale([2.0; 3])));
        let r = rotation([0.0, 0.5, 0.0]);
        assert!((n[0] - r[0] / 2.0).abs() < 1e-5 && (n[2] - r[2] / 2.0).abs() < 1e-5);
    }
}
