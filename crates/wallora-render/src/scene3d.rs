//! 3D scenes (no `orthogonalprojection`): a perspective camera, `.mdl` models drawn with depth,
//! and directional lights, as Wallpaper Engine's scene renderer does.
//!
//! Matrices are column-major for column vectors (`M · v`); the shaders, written for row vectors
//! (`mul(v, M)`), get them transposed.

use crate::layers::{blend_of, json_map, load, Cache, MeshDraw};
use crate::material::Raster;
use crate::Assets;
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap};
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
    pub ambient: [f32; 3],
    pub skylight: [f32; 3],
    /// Model meshes in drawing order (opaque first, then blended ones).
    pub meshes: Vec<MeshDraw>,
    /// Colour the pass starts from.
    pub clear: [f32; 3],
    /// Drawn in floating point (`hdr`), then bloomed and brought back to the screen's range.
    pub hdr: bool,
    pub bloom: Option<Bloom>,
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

    // Directional lights: they shine along their local −Z (`WALLORA_LIGHT_AXIS` to check others).
    let axis = match std::env::var("WALLORA_LIGHT_AXIS").as_deref() {
        Ok("+z") => [0.0, 0.0, 1.0],
        Ok("-y") => [0.0, -1.0, 0.0],
        Ok("+y") => [0.0, 1.0, 0.0],
        Ok("-x") => [-1.0, 0.0, 0.0],
        Ok("+x") => [1.0, 0.0, 0.0],
        _ => [0.0, 0.0, -1.0],
    };
    let mut lights = Vec::new();
    for o in scene.objects.iter().filter(|o| o.kind() == ObjectKind::Light) {
        if !o.light.as_deref().is_some_and(|l| l.contains("directional")) {
            continue;
        }
        let (m, visible) = world(o, &by_id, user);
        if !visible {
            continue;
        }
        let shine = normalize(turn(&m, axis));
        let color = vec3(&o.color, user, [1.0; 3]);
        let intensity = other_floats(o, "intensity").and_then(|v| v.first().copied()).unwrap_or(1.0);
        lights.push(([-shine[0], -shine[1], -shine[2]], color.map(|c| c * intensity)));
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
                depth_write: flag("depthwrite"),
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
                raster,
            };
            if blend == crate::layers::Blend::Normal { opaque.push(draw) } else { blended.push(draw) }
        }
    }
    opaque.extend(blended);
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
    let mut out = Scene3d {
        view_projection,
        eye,
        lights,
        ambient: color("ambientcolor"),
        skylight: color("skylightcolor"),
        meshes: opaque,
        clear,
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
        eprintln!("3D: eye {:?}, {} lights {:?}, {} meshes", out.eye, out.lights.len(), out.lights, out.meshes.len());
    }
    out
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
