//! Puppets: an image layer whose model has a `.mdl` mesh with a skeleton. The mesh is posed on the
//! CPU for the requested time (bone keys interpolated, vertices skinned) and handed to the GPU as a
//! flat 2D mesh in layer pixels (origin at the layer centre, y up).

use wallora_formats::mdl::{Animation, Key, Model};
use wallora_scene::{AnimationLayer, UserValues};

/// A posed mesh, ready to draw: positions in layer pixels, texture coordinates, triangles.
#[derive(Debug, Clone)]
pub struct PuppetMesh {
    pub positions: Vec<[f32; 2]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

type M4 = [f32; 16];

const IDENTITY: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Column-major product `a × b`.
fn mul(a: &M4, b: &M4) -> M4 {
    let mut m = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            m[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    m
}

/// Inverse of an affine matrix (last row 0 0 0 1).
fn inverse_affine(m: &M4) -> M4 {
    let (a, b, c) = (m[0], m[4], m[8]);
    let (d, e, f) = (m[1], m[5], m[9]);
    let (g, h, i) = (m[2], m[6], m[10]);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return IDENTITY;
    }
    let k = 1.0 / det;
    let r = [
        (e * i - f * h) * k,
        (c * h - b * i) * k,
        (b * f - c * e) * k,
        (f * g - d * i) * k,
        (a * i - c * g) * k,
        (c * d - a * f) * k,
        (d * h - e * g) * k,
        (b * g - a * h) * k,
        (a * e - b * d) * k,
    ];
    let t = [m[12], m[13], m[14]];
    let rt = [
        -(r[0] * t[0] + r[1] * t[1] + r[2] * t[2]),
        -(r[3] * t[0] + r[4] * t[1] + r[5] * t[2]),
        -(r[6] * t[0] + r[7] * t[1] + r[8] * t[2]),
    ];
    [r[0], r[3], r[6], 0.0, r[1], r[4], r[7], 0.0, r[2], r[5], r[8], 0.0, rt[0], rt[1], rt[2], 1.0]
}

/// Local matrix of a key: translation × rotation (Z·Y·X, radians) × scale.
fn trs(k: &Key) -> M4 {
    let (sx, cx) = k[3].sin_cos();
    let (sy, cy) = k[4].sin_cos();
    let (sz, cz) = k[5].sin_cos();
    // R = Rz · Ry · Rx, columns.
    let r = [
        [cz * cy, sz * cy, -sy],
        [cz * sy * sx - sz * cx, sz * sy * sx + cz * cx, cy * sx],
        [cz * sy * cx + sz * sx, sz * sy * cx - cz * sx, cy * cx],
    ];
    let s = [k[6], k[7], k[8]];
    [
        r[0][0] * s[0], r[0][1] * s[0], r[0][2] * s[0], 0.0,
        r[1][0] * s[1], r[1][1] * s[1], r[1][2] * s[1], 0.0,
        r[2][0] * s[2], r[2][1] * s[2], r[2][2] * s[2], 0.0,
        k[0], k[1], k[2], 1.0,
    ]
}

/// The bone key at `frame` (fractional), linearly interpolated.
fn sample(track: &[Key], frame: f32) -> Option<Key> {
    let n = track.len();
    if n == 0 {
        return None;
    }
    let f = frame.clamp(0.0, (n - 1) as f32);
    let i = f.floor() as usize;
    let j = (i + 1).min(n - 1);
    let t = f - i as f32;
    let (a, b) = (track[i], track[j]);
    let mut k = [0.0; 9];
    for c in 0..9 {
        k[c] = a[c] + (b[c] - a[c]) * t;
    }
    Some(k)
}

/// Frame of `anim` shown at `time` seconds played at `rate`, following its loop mode.
fn frame_at(anim: &Animation, time: f32, rate: f32) -> f32 {
    let last = anim.frame_count.saturating_sub(1).max(1) as f32;
    let f = time * anim.fps * rate;
    match anim.mode.as_str() {
        "mirror" => {
            let p = f.rem_euclid(2.0 * last);
            if p > last { 2.0 * last - p } else { p }
        }
        "single" => f.clamp(0.0, last),
        _ => f.rem_euclid(last),
    }
}

/// Poses the model's first mesh at `time`. `uv_scale` maps the mesh's 0..1 texture coordinates onto
/// the useful area of a padded texture.
pub fn pose(model: &Model, layers: &[AnimationLayer], user: &UserValues, time: f32, uv_scale: [f32; 2]) -> Option<PuppetMesh> {
    let mesh = model.meshes.first()?;
    let (rest, posed) = bones(model, layers, user, time);
    let skin: Vec<M4> = rest.iter().zip(&posed).map(|(r, p)| mul(p, &inverse_affine(r))).collect();

    let mut positions = Vec::with_capacity(mesh.vertices.len());
    let mut uvs = Vec::with_capacity(mesh.vertices.len());
    for v in &mesh.vertices {
        let [x, y, z] = v.position;
        let total: f32 = v.weights.iter().sum();
        let (mut px, mut py) = (0.0, 0.0);
        if skin.is_empty() || total <= 0.0 {
            px = x;
            py = y;
        } else {
            for (&b, &w) in v.bones.iter().zip(&v.weights) {
                if w <= 0.0 {
                    continue;
                }
                let m = skin.get(b as usize).unwrap_or(&IDENTITY);
                px += w / total * (m[0] * x + m[4] * y + m[8] * z + m[12]);
                py += w / total * (m[1] * x + m[5] * y + m[9] * z + m[13]);
            }
        }
        positions.push([px, py]);
        uvs.push([v.uv[0] * uv_scale[0], v.uv[1] * uv_scale[1]]);
    }
    // Parts whose bone is faded out at this frame (eyes that blink, swapped expressions) are left out.
    let indices = match opacity(model, layers, user, time) {
        Some(op) => mesh
            .bone_ranges
            .iter()
            .filter(|r| op.get(r.bone as usize).is_none_or(|&o| o >= 0.5))
            .flat_map(|r| &mesh.indices[r.first_index as usize..(r.first_index + r.index_count) as usize])
            .map(|&i| i as u32)
            .collect(),
        None => mesh.indices.iter().map(|&i| i as u32).collect(),
    };
    Some(PuppetMesh { positions, uvs, indices })
}

/// Opacity of every bone at `time` in the animation played, when it has opacity tracks.
fn opacity(model: &Model, layers: &[AnimationLayer], user: &UserValues, time: f32) -> Option<Vec<f32>> {
    let l = layers.iter().find(|l| l.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true))?;
    let a = model.animations.iter().find(|a| a.id == l.animation).filter(|a| !a.opacity.is_empty())?;
    let f = frame_at(a, time, l.rate.as_ref().and_then(|r| r.f32(user)).unwrap_or(1.0));
    let (i, t) = (f.floor() as usize, f.fract());
    Some(a.opacity.iter().map(|track| {
        let v0 = track.get(i).or(track.last()).copied().unwrap_or(1.0);
        let v1 = track.get(i + 1).copied().unwrap_or(v0);
        v0 + (v1 - v0) * t
    }).collect())
}

/// Where the attachment point `name` of the puppet is at `time`, as a 2D affine transform
/// (`[a, b, c, d, tx, ty]`, layer pixels from the layer centre, y up): layers attached to it
/// (an object's `attachment`) are placed in that frame, so they follow the animated bone.
pub fn attachment(model: &Model, layers: &[AnimationLayer], user: &UserValues, time: f32, name: &str) -> Option<[f32; 6]> {
    let a = model.attachments.iter().find(|a| a.name == name)?;
    let (_, posed) = bones(model, layers, user, time);
    let bone = posed.get(a.bone as usize).copied().unwrap_or(IDENTITY);
    let m = mul(&bone, &a.matrix);
    Some([m[0], m[1], m[4], m[5], m[12], m[13]])
}

/// Rest and posed world matrices of every bone at `time`.
fn bones(model: &Model, layers: &[AnimationLayer], user: &UserValues, time: f32) -> (Vec<M4>, Vec<M4>) {
    let skeleton = model.skeleton.as_ref();
    let bones = skeleton.map(|s| s.bones.as_slice()).unwrap_or_default();

    // The animation played: the first visible layer (blending several layers comes later).
    let playing = layers.iter().find(|l| l.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true)).and_then(|l| {
        let a = model.animations.iter().find(|a| a.id == l.animation)?;
        Some((a, frame_at(a, time, l.rate.as_ref().and_then(|r| r.f32(user)).unwrap_or(1.0))))
    });

    let mut rest = vec![IDENTITY; bones.len()];
    let mut posed = vec![IDENTITY; bones.len()];
    for (i, b) in bones.iter().enumerate() {
        let local = b.matrix;
        let anim_local = playing
            .and_then(|(a, f)| a.tracks.get(i).and_then(|t| sample(t, f)))
            .map(|k| trs(&k))
            .unwrap_or(local);
        match b.parent.filter(|&p| p < i) {
            Some(p) => {
                rest[i] = mul(&rest[p], &local);
                posed[i] = mul(&posed[p], &anim_local);
            }
            None => {
                rest[i] = local;
                posed[i] = anim_local;
            }
        }
    }
    (rest, posed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_trs() {
        let m = trs(&[10.0, -4.0, 0.0, 0.0, 0.0, 0.7, 2.0, 0.5, 1.0]);
        let p = mul(&m, &inverse_affine(&m));
        for (a, b) in p.iter().zip(IDENTITY.iter()) {
            assert!((a - b).abs() < 1e-5, "{p:?}");
        }
    }
}
