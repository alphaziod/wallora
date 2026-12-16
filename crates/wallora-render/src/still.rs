//! A wallpaper that does not move is not drawn again.
//!
//! Each frame, the player asks the renderer for the key of the picture it would draw
//! (`Renderer::still_key`): every input of the picture as one number. When the key stays the
//! same, the picture would too: the frame is neither drawn nor presented, and the compositor
//! keeps showing the last one (under GNOME it no longer composes a 4096×2304 window at every
//! frame for nothing). A picture is still presented once a second, whatever happens: a lost
//! window content (an X server without compositor) comes back by itself.
//!
//! Anything that changes by itself gives no key: a shader reading the time, an effect keeping
//! a picture for the next frame, particles, puppets, script meshes, 3D scenes. Pictures are
//! told apart by address: a video frame or a new text is a new picture.
//! `WALLORA_ALWAYS_DRAW=1` draws every frame (measures, comparisons).

use crate::layers::{EffectChain, Layers, Quad};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// Drawn at least this often, still or not.
pub const REFRESH: Duration = Duration::from_secs(1);
/// Frames drawn with the same key before the next ones are skipped: the pointer's last
/// position (`g_PointerPositionLast`) catches up with it one frame after it stops.
const SETTLE: u32 = 2;

/// The key of the layers' picture, without the size and inputs (see `Renderer::still_key`);
/// `None` when a layer changes by itself.
pub fn layers_key(layers: &Layers) -> Option<u64> {
    if layers.scene3d.is_some() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (layers.width, layers.height).hash(&mut h);
    floats(&mut h, &layers.clear);
    for image in &layers.images {
        (std::sync::Arc::as_ptr(image) as usize, image.width, image.height).hash(&mut h);
    }
    for q in &layers.quads {
        quad(&mut h, q)?;
    }
    Some(h.finish())
}

fn quad(h: &mut impl Hasher, q: &Quad) -> Option<()> {
    if q.sprites.is_some() || q.puppet.is_some() || !q.meshes.is_empty() || !q.children.is_empty() {
        return None;
    }
    (&q.name, q.id, q.object_index, q.offscreen, q.passthrough, q.copy_background).hash(h);
    q.corners.iter().for_each(|c| floats(h, c));
    floats(h, &q.uv);
    floats(h, &q.color);
    floats(h, &q.transform);
    floats(h, &q.size);
    (format!("{:?}", q.blend), q.image, &q.shader, &q.combos, &q.textures).hash(h);
    constants(h, &q.constants);
    q.effects.iter().for_each(|e| effect(h, e));
    Some(())
}

fn effect(h: &mut impl Hasher, e: &EffectChain) {
    (&e.file, e.index).hash(h);
    for f in &e.fbos {
        (&f.name, f.scale.to_bits(), f.float, f.unique).hash(h);
    }
    for p in &e.passes {
        (&p.shader, format!("{:?}", p.blend), &p.combos, &p.textures, &p.target, &p.copy_from).hash(h);
        constants(h, &p.constants);
    }
}

fn constants(h: &mut impl Hasher, c: &BTreeMap<String, serde_json::Value>) {
    for (k, v) in c {
        (k, v.to_string()).hash(h);
    }
}

fn floats(h: &mut impl Hasher, v: &[f32]) {
    v.iter().for_each(|f| f.to_bits().hash(h));
}

/// `key` with more of what the picture depends on (the window's size and format…).
pub fn and(key: Option<u64>, more: impl Hash) -> Option<u64> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (key?, more).hash(&mut h);
    Some(h.finish())
}

/// Whether every frame is drawn (`WALLORA_ALWAYS_DRAW=1`).
pub fn always_draw() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WALLORA_ALWAYS_DRAW").is_some_and(|v| v == "1"))
}

/// One screen's memory of its last frames drawn.
#[derive(Default)]
pub struct Stillness {
    last: Option<u64>,
    same: u32,
    drawn_at: Option<Instant>,
}

impl Stillness {
    /// Whether the frame of `key` may be skipped: the same key as the frames drawn last,
    /// drawn less than `REFRESH` ago. `force` (a resize, the first frames) draws it anyway.
    /// A frame not skipped is taken as drawn.
    pub fn skip(&mut self, key: Option<u64>, force: bool, now: Instant) -> bool {
        let same = key.is_some() && key == self.last;
        if !force && same && self.same >= SETTLE && !always_draw() && self.drawn_at.is_some_and(|t| now.saturating_duration_since(t) < REFRESH) {
            return true;
        }
        self.same = if same { self.same.saturating_add(1) } else { 0 };
        self.last = key;
        self.drawn_at = Some(now);
        false
    }

    /// Draw the next frame whatever its key (another wallpaper, a lost surface).
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_key_is_drawn_settle_times_then_skipped_until_the_refresh() {
        let mut s = Stillness::default();
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        // A new key, then the same twice more: drawn three times.
        assert!(!s.skip(Some(7), false, ms(0)));
        assert!(!s.skip(Some(7), false, ms(16)));
        assert!(!s.skip(Some(7), false, ms(33)));
        assert!(s.skip(Some(7), false, ms(50)));
        assert!(s.skip(Some(7), false, ms(900)));
        // Once a second it is presented anyway, then skipped again.
        assert!(!s.skip(Some(7), false, ms(1040)));
        assert!(s.skip(Some(7), false, ms(1060)));
        // Forced (a resize): drawn.
        assert!(!s.skip(Some(7), true, ms(1070)));
        // Another key: drawn again until it settles.
        assert!(!s.skip(Some(8), false, ms(1080)));
        assert!(!s.skip(Some(8), false, ms(1090)));
        // Moving by itself: never skipped.
        for n in 0..5 {
            assert!(!s.skip(None, false, ms(1100 + n)));
        }
        s.forget();
        assert!(!s.skip(Some(8), false, ms(1200)));
    }

    fn layers() -> Layers {
        Layers { width: 4, height: 4, clear: [0.0; 3], images: vec![], quads: vec![], skipped: vec![], visibility: vec![], ignored: vec![], scene3d: None }
    }

    #[test]
    fn empty_layers_have_a_stable_key_and_the_size_changes_it() {
        let a = layers();
        assert_eq!(layers_key(&a), layers_key(&layers()));
        let mut b = layers();
        b.width = 5;
        assert_ne!(layers_key(&a), layers_key(&b));
        let mut c = layers();
        c.clear = [0.0, 0.0, 0.1];
        assert_ne!(layers_key(&a), layers_key(&c));
    }
}
