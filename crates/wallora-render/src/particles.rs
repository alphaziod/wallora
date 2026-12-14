//! Particle systems (`particles/*.json`): simulated on the CPU, frame by frame, with a seeded random
//! generator so a given wallpaper and time always give the same picture. The result is a list of
//! textured sprites in scene pixels (y up), drawn like the other layers.
//!
//! Default values the engine uses for missing keys come partly from `wallpaper64.exe` (read with
//! `outils/defauts.py`: fade 0.5, oscillation frequency 1, exponent 1, drag 0…) and otherwise from the
//! editor's documented defaults; they are marked "editor" below.

use serde_json::Value as Json;

/// The emitters a particle system may have: the corpus never has more than one per system (324
/// systems measured), so the cap is generous and only stops a hostile file from multiplying the
/// work of every step.
const MAX_EMITTERS: usize = 16;

/// One sprite to draw: corners in scene pixels (y up), texture region, colour with alpha.
#[derive(Debug, Clone, Copy)]
pub struct Sprite {
    pub corners: [[f32; 2]; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
}

/// One particle of a 3D scene: a billboard in world space, corners in the camera's right/up plane
/// around the particle position (`map` put it there), spin applied in that plane.
#[derive(Debug, Clone, Copy)]
pub struct Sprite3d {
    pub corners: [[f32; 3]; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
}

type V3 = [f32; 3];

fn num(j: Option<&Json>, d: f32) -> f32 {
    let x = match j {
        Some(Json::Number(n)) => n.as_f64().unwrap_or(d as f64) as f32,
        Some(Json::String(s)) => s.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(d),
        Some(Json::Bool(b)) => *b as u8 as f32,
        _ => d,
    };
    // "NaN" and "inf" parse, and 1e300 overflows to infinity: a rate or a distance that is not
    // a number would only poison the simulation it feeds.
    if x.is_finite() { x } else { d }
}

/// A vector value: "x y z", or one number (applied to x, y and z unless `scalar_z`).
fn vec3(j: Option<&Json>, d: V3) -> V3 {
    let out = match j {
        Some(Json::String(s)) => {
            let p: Vec<f32> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            match p.len() {
                0 => d,
                1 => [p[0]; 3],
                2 => [p[0], p[1], 0.0],
                _ => [p[0], p[1], p[2]],
            }
        }
        Some(Json::Number(n)) => [n.as_f64().unwrap_or(0.0) as f32; 3],
        _ => d,
    };
    if out.iter().all(|x| x.is_finite()) { out } else { d }
}

/// Deterministic xorshift generator.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1)
    }
    pub fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next_f32()
    }
    /// `exponent` skews the draw toward `a` (engine: t^exponent).
    fn range_exp(&mut self, a: f32, b: f32, exponent: f32) -> f32 {
        a + (b - a) * self.next_f32().powf(exponent.max(0.01))
    }
    fn range3(&mut self, a: V3, b: V3) -> V3 {
        [self.range(a[0], b[0]), self.range(a[1], b[1]), self.range(a[2], b[2])]
    }
}

#[derive(Debug, Clone)]
enum Emitter {
    Sphere { origin: V3, min: f32, max: f32, directions: V3, rate: f32, instant: f32, speed: (f32, f32) },
    Box { origin: V3, min: V3, max: V3, directions: V3, rate: f32, instant: f32, speed: (f32, f32) },
}

#[derive(Debug, Clone, Default)]
pub struct Particle {
    pos: V3,
    vel: V3,
    rot: V3,
    angular: V3,
    size: f32,
    color: V3,
    alpha: f32,
    life: f32,
    age: f32,
    frame: f32,
    /// Random phases and frequencies for oscillators and turbulence.
    seed: [f32; 4],
}

/// A particle system definition, read from its JSON with the scene's `instanceoverride` applied.
pub struct System {
    def: Json,
    emitters: Vec<Emitter>,
    pub maxcount: usize,
    pub starttime: f32,
    pub material: String,
    rate_mul: f32,
    size_mul: f32,
    alpha_mul: f32,
    life_mul: f32,
    speed_mul: f32,
    color_override: Option<V3>,
    brightness: f32,
}

fn components<'a>(def: &'a Json, key: &str) -> impl Iterator<Item = &'a Json> {
    def.get(key).and_then(Json::as_array).into_iter().flatten()
}

impl System {
    pub fn new(def: Json, overrides: Option<&Json>) -> Self {
        let o = |k: &str, d: f32| overrides.map(|ov| num(ov.get(k), d)).unwrap_or(d);
        let mut emitters = Vec::new();
        for e in components(&def, "emitter") {
            let origin = vec3(e.get("origin"), [0.0; 3]);
            let directions = vec3(e.get("directions"), [1.0, 1.0, 0.0]);
            let rate = num(e.get("rate"), 5.0); // editor
            let instant = num(e.get("instantaneous"), 0.0);
            let speed = (num(e.get("speedmin"), 0.0), num(e.get("speedmax"), 0.0));
            match e.get("name").and_then(Json::as_str) {
                Some("boxrandom") => emitters.push(Emitter::Box {
                    origin,
                    min: vec3(e.get("distancemin"), [0.0; 3]),
                    max: vec3(e.get("distancemax"), [256.0; 3]), // editor
                    directions,
                    rate,
                    instant,
                    speed,
                }),
                _ => emitters.push(Emitter::Sphere {
                    origin,
                    min: num(e.get("distancemin"), 0.0),
                    max: num(e.get("distancemax"), 256.0), // editor
                    directions,
                    rate,
                    instant,
                    speed,
                }),
            }
        }
        // A file can ask for as many emitters as it wants, and the work of a step grows with
        // them: the count is capped (the corpus never has more than one emitter per system, so no
        // wallpaper of it is touched).
        emitters.truncate(MAX_EMITTERS);
        let color_override = overrides.and_then(|ov| ov.get("colorn")).map(|c| vec3(Some(c), [1.0; 3]));
        Self {
            maxcount: ((num(def.get("maxcount"), 100.0) * o("count", 1.0)).round().max(0.0) as usize).min(20_000),
            starttime: num(def.get("starttime"), 0.0),
            material: def.get("material").and_then(Json::as_str).unwrap_or_default().to_string(),
            emitters,
            rate_mul: o("rate", 1.0),
            size_mul: o("size", 1.0),
            alpha_mul: o("alpha", 1.0),
            life_mul: o("lifetime", 1.0),
            speed_mul: o("speed", 1.0),
            brightness: o("brightness", 1.0),
            color_override,
            def,
        }
    }

    fn spawn(&self, rng: &mut Rng, e: &Emitter) -> Particle {
        let mut p = Particle { size: 20.0, color: [1.0; 3], alpha: 1.0, life: 1.0, ..Default::default() };
        let (pos, dir, speed) = match e {
            Emitter::Sphere { origin, min, max, directions, speed, .. } => {
                // Random direction (masked), random distance.
                let mut d = [rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)];
                for i in 0..3 {
                    d[i] *= directions[i];
                }
                let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
                let d = [d[0] / l, d[1] / l, d[2] / l];
                let r = rng.range(*min, *max);
                ([origin[0] + d[0] * r, origin[1] + d[1] * r, origin[2] + d[2] * r], d, rng.range(speed.0, speed.1))
            }
            Emitter::Box { origin, min, max, directions, speed, .. } => {
                let mut q = [0.0; 3];
                let mut d = [0.0; 3];
                for i in 0..3 {
                    let s = if rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
                    q[i] = origin[i] + s * rng.range(min[i], max[i]) * directions[i].abs().min(1.0).max(if max[i] > 0.0 { 1.0 } else { 0.0 });
                    d[i] = s * directions[i];
                }
                (q, d, rng.range(speed.0, speed.1))
            }
        };
        p.pos = pos;
        p.vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
        p.seed = [rng.next_f32(), rng.next_f32(), rng.next_f32(), rng.next_f32()];
        for i in components(&self.def, "initializer") {
            let exp = num(i.get("exponent"), 1.0);
            match i.get("name").and_then(Json::as_str).unwrap_or("") {
                "lifetimerandom" => p.life = rng.range_exp(num(i.get("min"), 1.0), num(i.get("max"), 1.0), exp),
                "sizerandom" => p.size = rng.range_exp(num(i.get("min"), 20.0), num(i.get("max"), 40.0), exp), // editor
                "alpharandom" => p.alpha = rng.range_exp(num(i.get("min"), 1.0), num(i.get("max"), 1.0), exp),
                "colorrandom" => {
                    let c = rng.range3(vec3(i.get("min"), [255.0; 3]), vec3(i.get("max"), [255.0; 3]));
                    p.color = [c[0] / 255.0, c[1] / 255.0, c[2] / 255.0];
                }
                "hsvcolorrandom" => {
                    let h = rng.range(num(i.get("huemin"), 0.0), num(i.get("huemax"), 360.0)) / 360.0;
                    let s = rng.range(num(i.get("saturationmin"), 1.0), num(i.get("saturationmax"), 1.0));
                    let v = rng.range(num(i.get("valuemin"), 1.0), num(i.get("valuemax"), 1.0));
                    p.color = hsv(h, s, v);
                }
                "velocityrandom" => {
                    let v = rng.range3(vec3(i.get("min"), [-32.0, -32.0, 0.0]), vec3(i.get("max"), [32.0, 32.0, 0.0])); // editor
                    for k in 0..3 {
                        p.vel[k] += v[k];
                    }
                }
                "rotationrandom" => {
                    let (a, b) = (rot3(i.get("min")), rot3(i.get("max")));
                    p.rot = rng.range3(a, if i.get("max").is_some() { b } else { [0.0, 0.0, std::f32::consts::TAU] });
                }
                "angularvelocityrandom" => {
                    p.angular = rng.range3(rot3(i.get("min")), if i.get("max").is_some() { rot3(i.get("max")) } else { [0.0, 0.0, 5.0] });
                }
                "turbulentvelocityrandom" => {
                    let speed = rng.range(num(i.get("speedmin"), 100.0), num(i.get("speedmax"), 250.0)); // editor
                    let a = rng.range(0.0, std::f32::consts::TAU);
                    p.vel[0] += a.cos() * speed;
                    p.vel[1] += a.sin() * speed;
                }
                "positionoffsetrandom" => {
                    let d = num(i.get("distance"), 0.0);
                    let a = rng.range(0.0, std::f32::consts::TAU);
                    let r = d * rng.next_f32().sqrt();
                    p.pos[0] += a.cos() * r;
                    p.pos[1] += a.sin() * r;
                }
                "randomframe" | "mapsequencearoundcontrolpoint" | "mapsequencebetweencontrolpoints" => {}
                _ => {}
            }
        }
        p.life *= self.life_mul;
        p.size *= self.size_mul;
        p.alpha *= self.alpha_mul;
        for v in &mut p.vel {
            *v *= self.speed_mul;
        }
        if let Some(c) = self.color_override {
            p.color = c;
        }
        p.frame = rng.next_f32();
        p
    }

    /// Particles alive at `time` seconds (plus the system's `starttime`), simulated at `fps`.
    pub(crate) fn simulate(&self, time: f32, fps: f32, seed: u64) -> Vec<Particle> {
        let mut run = Run::new(self, seed);
        run.advance(self, (self.starttime + time).max(0.0), fps);
        run.alive
    }

    fn step(&self, p: &mut Particle, dt: f32, t: f32) {
        p.age += dt;
        for op in components(&self.def, "operator") {
            match op.get("name").and_then(Json::as_str).unwrap_or("") {
                "movement" => {
                    let g = vec3(op.get("gravity"), [0.0; 3]);
                    let drag = num(op.get("drag"), 0.0);
                    for k in 0..3 {
                        p.vel[k] += g[k] * dt;
                        p.vel[k] -= p.vel[k] * drag.min(1.0 / dt) * dt;
                    }
                }
                "angularmovement" => {
                    let f = vec3(op.get("force"), [0.0; 3]);
                    let drag = num(op.get("drag"), 0.0);
                    for k in 0..3 {
                        p.angular[k] += f[k] * dt;
                        p.angular[k] -= p.angular[k] * drag.min(1.0 / dt) * dt;
                    }
                }
                "turbulence" => {
                    let scale = num(op.get("scale"), 0.005);
                    let speed = num(op.get("speedmin"), 500.0) + (num(op.get("speedmax"), 1000.0) - num(op.get("speedmin"), 500.0)) * p.seed[0]; // editor
                    let ts = num(op.get("timescale"), 1.0);
                    let mask = vec3(op.get("mask"), [1.0, 1.0, 0.0]);
                    let n = curl(p.pos[0] * scale, p.pos[1] * scale, t * ts);
                    p.vel[0] += n[0] * speed * mask[0] * dt;
                    p.vel[1] += n[1] * speed * mask[1] * dt;
                }
                "vortex" => {
                    let c = vec3(op.get("offset"), [0.0; 3]);
                    let (dx, dy) = (p.pos[0] - c[0], p.pos[1] - c[1]);
                    let d = (dx * dx + dy * dy).sqrt().max(1e-3);
                    let (inner, outer) = (num(op.get("distanceinner"), 500.0), num(op.get("distanceouter"), 650.0));
                    let speed = if d <= inner { num(op.get("speedinner"), 2500.0) } else if d >= outer { num(op.get("speedouter"), 0.0) } else {
                        let k = (d - inner) / (outer - inner).max(1e-3);
                        num(op.get("speedinner"), 2500.0) * (1.0 - k) + num(op.get("speedouter"), 0.0) * k
                    };
                    p.vel[0] += -dy / d * speed * dt;
                    p.vel[1] += dx / d * speed * dt;
                }
                "controlpointattract" => {
                    // A control point linked to the mouse (flag 1) has no effect without a pointer.
                    let Some(c) = self.control_point(op.get("controlpoint").and_then(Json::as_u64).unwrap_or(0) as usize) else { continue };
                    let (dx, dy) = (c[0] - p.pos[0], c[1] - p.pos[1]);
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < num(op.get("threshold"), 512.0) && d > 1e-3 {
                        let s = num(op.get("scale"), 100.0);
                        p.vel[0] += dx / d * s * dt;
                        p.vel[1] += dy / d * s * dt;
                    }
                }
                "capvelocity" => {
                    let m = num(op.get("maxspeed"), 100.0);
                    let l = (p.vel[0] * p.vel[0] + p.vel[1] * p.vel[1] + p.vel[2] * p.vel[2]).sqrt();
                    if l > m {
                        for v in &mut p.vel {
                            *v *= m / l;
                        }
                    }
                }
                _ => {}
            }
        }
        for k in 0..3 {
            p.pos[k] += p.vel[k] * dt;
            p.rot[k] += p.angular[k] * dt;
        }
    }

    fn control_point(&self, i: usize) -> Option<V3> {
        match components(&self.def, "controlpoint").find(|c| c.get("id").and_then(Json::as_u64) == Some(i as u64)) {
            Some(c) if c.get("flags").and_then(Json::as_u64).unwrap_or(0) & 1 != 0 => None,
            Some(c) => Some(vec3(c.get("offset"), [0.0; 3])),
            None => Some([0.0; 3]),
        }
    }

    /// `oscillateposition`: a small sway around the simulated position.
    fn sway(&self, p: &Particle, t: f32) -> [f32; 2] {
        let mut o = [0.0; 2];
        for op in components(&self.def, "operator").filter(|op| op.get("name").and_then(Json::as_str) == Some("oscillateposition")) {
            let f = num(op.get("frequencymin"), 0.0) + (num(op.get("frequencymax"), 5.0) - num(op.get("frequencymin"), 0.0)) * p.seed[3];
            let s = num(op.get("scalemin"), 0.0) + (num(op.get("scalemax"), 1.0) - num(op.get("scalemin"), 0.0)) * p.seed[1];
            let mask = vec3(op.get("mask"), [1.0, 1.0, 0.0]);
            let ph = p.seed[2] * std::f32::consts::TAU;
            o[0] += (t * f * std::f32::consts::TAU + ph).sin() * s * mask[0];
            o[1] += (t * f * std::f32::consts::TAU + ph * 1.7).cos() * s * mask[1];
        }
        o
    }

    /// Size, colour and alpha of a particle once the life-dependent operators are applied.
    fn look(&self, p: &Particle, t: f32) -> (f32, V3, f32) {
        let life = (p.age / p.life.max(1e-4)).clamp(0.0, 1.0);
        let (mut size, mut color, mut alpha) = (p.size, p.color, p.alpha);
        for op in components(&self.def, "operator") {
            let ramp = |op: &Json| {
                let (s, e) = (num(op.get("starttime"), 0.0), num(op.get("endtime"), 1.0));
                ((life - s) / (e - s).max(1e-4)).clamp(0.0, 1.0)
            };
            match op.get("name").and_then(Json::as_str).unwrap_or("") {
                "alphafade" => {
                    let (fin, fout) = (num(op.get("fadeintime"), 0.5), num(op.get("fadeouttime"), 0.5)); // engine
                    let a = if fin > 0.0 { (life / fin).min(1.0) } else { 1.0 };
                    let b = if fout > 0.0 { ((1.0 - life) / fout).min(1.0) } else { 1.0 };
                    alpha *= a * b;
                }
                "sizechange" => {
                    let k = ramp(op);
                    size *= num(op.get("startvalue"), 1.0) + (num(op.get("endvalue"), 0.0) - num(op.get("startvalue"), 1.0)) * k;
                }
                "alphachange" => {
                    let k = ramp(op);
                    alpha *= num(op.get("startvalue"), 1.0) + (num(op.get("endvalue"), 0.0) - num(op.get("startvalue"), 1.0)) * k;
                }
                "colorchange" => {
                    let k = ramp(op);
                    let (a, b) = (vec3(op.get("startvalue"), [1.0; 3]), vec3(op.get("endvalue"), [1.0; 3]));
                    for i in 0..3 {
                        color[i] *= a[i] + (b[i] - a[i]) * k;
                    }
                }
                "oscillatealpha" | "oscillatesize" => {
                    let f = num(op.get("frequencymin"), 1.0) + (num(op.get("frequencymax"), 5.0) - num(op.get("frequencymin"), 1.0)) * p.seed[1]; // engine
                    let lo = num(op.get("scalemin"), 0.0);
                    let hi = num(op.get("scalemax"), 1.0);
                    let phase = num(op.get("phasemin"), 0.0) + (num(op.get("phasemax"), std::f32::consts::TAU) - num(op.get("phasemin"), 0.0)) * p.seed[2];
                    let s = lo + (hi - lo) * (0.5 + 0.5 * (t * f + phase).sin());
                    if op.get("name").and_then(Json::as_str) == Some("oscillatealpha") { alpha *= s } else { size *= s }
                }
                _ => {}
            }
        }
        for c in &mut color {
            *c *= self.brightness;
        }
        (size, color, alpha)
    }

    /// Sprites at `time`, placed by the object transform `m` (scene pixels, y up) with uniform scale `s`.
    pub fn sprites(&self, time: f32, seed: u64, m: &[f32; 6], s: f32, frames: &[[f32; 4]], frame_times: &[f32]) -> Vec<Sprite> {
        let particles = self.simulate(time, 30.0, seed);
        self.sprites_of(&particles, time, m, s, frames, frame_times)
    }

    /// Sprites of particles already simulated (see [`Run`]).
    pub(crate) fn sprites_of(&self, particles: &[Particle], time: f32, m: &[f32; 6], s: f32, frames: &[[f32; 4]], frame_times: &[f32]) -> Vec<Sprite> {
        let mode = self.def.get("animationmode").and_then(Json::as_str).unwrap_or("");
        let mult = num(self.def.get("sequencemultiplier"), 1.0);
        let renderer = components(&self.def, "renderer").next();
        let trail = renderer.and_then(|r| r.get("name")).and_then(Json::as_str).is_some_and(|n| n.contains("trail"));
        let trail_len = renderer.map(|r| num(r.get("length"), 0.05)).unwrap_or(0.05); // engine
        let total: f32 = frame_times.iter().sum::<f32>().max(1e-4);
        let t_all = self.starttime + time;
        let mut out = Vec::with_capacity(particles.len());
        for p in particles {
            let (size, color, alpha) = self.look(p, t_all);
            if alpha <= 0.0 || size <= 0.0 {
                continue;
            }
            let uv = if frames.is_empty() {
                [0.0, 0.0, 1.0, 1.0]
            } else {
                let n = frames.len();
                let life = (p.age / p.life.max(1e-4)).clamp(0.0, 0.9999);
                let i = match mode {
                    "randomframe" => (p.frame * n as f32) as usize,
                    "sequence" => (life * n as f32 * mult) as usize,
                    _ => {
                        // Plays at the texture's own frame times.
                        let mut x = (p.age * mult) % total;
                        let mut i = 0;
                        while i + 1 < n && x > frame_times[i] {
                            x -= frame_times[i];
                            i += 1;
                        }
                        i
                    }
                };
                frames[i % n]
            };
            let sw = self.sway(p, t_all);
            let (px, py) = (p.pos[0] + sw[0], p.pos[1] + sw[1]);
            let c = [m[0] * px + m[2] * py + m[4], m[1] * px + m[3] * py + m[5]];
            let h = size * s / 2.0;
            let (sin, cos) = p.rot[2].sin_cos();
            let (ax, ay, bx, by) = if trail {
                // Stretched along the velocity.
                let v = [m[0] * p.vel[0] + m[2] * p.vel[1], m[1] * p.vel[0] + m[3] * p.vel[1]];
                let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-3);
                let half_len = (l * trail_len).max(h);
                (v[0] / l * half_len, v[1] / l * half_len, -v[1] / l * h, v[0] / l * h)
            } else {
                (cos * h, sin * h, -sin * h, cos * h)
            };
            let corners = [
                [c[0] - ax - bx, c[1] - ay - by],
                [c[0] + ax - bx, c[1] + ay - by],
                [c[0] + ax + bx, c[1] + ay + by],
                [c[0] - ax + bx, c[1] - ay + by],
            ];
            out.push(Sprite { corners, uv, color: [color[0], color[1], color[2], alpha.clamp(0.0, 1.0)] });
        }
        out
    }

    /// Sprites of particles already simulated, as 3D billboards: each particle position goes
    /// through `map` (the object's world matrix), then the four corners spread in the plane of the
    /// camera's `right`/`up` unit axes by the particle's world size (`size × scale`). The particle's
    /// spin turns the corners in that plane. Frame selection and life operators as `sprites_of`.
    #[allow(clippy::too_many_arguments)]
    pub fn sprites3d(
        &self,
        particles: &[Particle],
        time: f32,
        map: impl Fn([f32; 3]) -> [f32; 3],
        right: [f32; 3],
        up: [f32; 3],
        scale: f32,
        frames: &[[f32; 4]],
        frame_times: &[f32],
    ) -> Vec<Sprite3d> {
        let mode = self.def.get("animationmode").and_then(Json::as_str).unwrap_or("");
        let mult = num(self.def.get("sequencemultiplier"), 1.0);
        let total: f32 = frame_times.iter().sum::<f32>().max(1e-4);
        let t_all = self.starttime + time;
        let mut out = Vec::with_capacity(particles.len());
        for p in particles {
            let (size, color, alpha) = self.look(p, t_all);
            if alpha <= 0.0 || size <= 0.0 {
                continue;
            }
            let uv = if frames.is_empty() {
                [0.0, 0.0, 1.0, 1.0]
            } else {
                let n = frames.len();
                let life = (p.age / p.life.max(1e-4)).clamp(0.0, 0.9999);
                let i = match mode {
                    "randomframe" => (p.frame * n as f32) as usize,
                    "sequence" => (life * n as f32 * mult) as usize,
                    _ => {
                        let mut x = (p.age * mult) % total;
                        let mut i = 0;
                        while i + 1 < n && x > frame_times[i] {
                            x -= frame_times[i];
                            i += 1;
                        }
                        i
                    }
                };
                frames[i % n]
            };
            let sway = self.sway(p, t_all);
            let world = map([p.pos[0] + sway[0], p.pos[1] + sway[1], p.pos[2]]);
            let h = size * scale / 2.0;
            // Spin around the view axis: two perpendicular half-diagonals in the right/up plane.
            let (sin, cos) = p.rot[2].sin_cos();
            let (ax, ay, az) = (right[0] * cos + up[0] * sin, right[1] * cos + up[1] * sin, right[2] * cos + up[2] * sin);
            let (bx, by) = (up[0] * cos - right[0] * sin, up[1] * cos - right[1] * sin);
            let bz = up[2] * cos - right[2] * sin;
            let corner = |sa: f32, sb: f32| {
                [world[0] + ax * h * sa + bx * h * sb, world[1] + ay * h * sa + by * h * sb, world[2] + az * h * sa + bz * h * sb]
            };
            out.push(Sprite3d {
                corners: [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)],
                uv,
                color: [color[0], color[1], color[2], alpha.clamp(0.0, 1.0)],
            });
        }
        out
    }
}

/// A simulation kept between frames: advanced, never restarted (unless time goes backwards).
pub struct Run {
    rng: Rng,
    seed: u64,
    pub(crate) alive: Vec<Particle>,
    acc: Vec<f32>,
    /// Seconds simulated, `starttime` included.
    t: f32,
    started: bool,
    #[cfg(test)]
    full_spawn_checks: usize,
}

// How many particles an emitter's instantaneous count may spawn at once: the system's own cap,
// whatever the file says. 1e30 as usize is usize::MAX, and every turn of the loop past a full
// list only looked at it: a wallpaper could freeze the player on its first frame.
fn instant_count(instant: f32, maxcount: usize) -> usize {
    (instant as usize).min(maxcount)
}

// What one step may spawn for an emitter. acc is capped at maxcount + 1 so that an absurd rate
// (or an infinite one, which never comes back under 1.0) cannot spin the loop forever; the
// spawns it drops could not have happened anyway.
fn capped_acc(acc: f32, maxcount: usize) -> f32 {
    if acc.is_nan() { 0.0 } else { acc.min(maxcount as f32 + 1.0) }
}

impl Run {
    pub fn new(system: &System, seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            seed,
            alive: Vec::new(),
            acc: vec![0.0; system.emitters.len()],
            t: 0.0,
            started: false,
            #[cfg(test)]
            full_spawn_checks: 0,
        }
    }

    /// Simulates up to `total` seconds (`starttime` included) in steps of 1/`fps`.
    pub fn advance(&mut self, system: &System, total: f32, fps: f32) {
        if total + 1e-4 < self.t {
            *self = Run::new(system, self.seed);
        }
        // The first call warms the system up (`starttime` can be long); later calls only catch up
        // with playback, and a long stall is skipped rather than simulated.
        let first = !self.started;
        if !self.started {
            self.started = true;
            for e in &system.emitters {
                let instant = match e {
                    Emitter::Sphere { instant, .. } | Emitter::Box { instant, .. } => *instant,
                };
                for _ in 0..instant_count(instant, system.maxcount) {
                    if self.alive.len() < system.maxcount {
                        let p = system.spawn(&mut self.rng, e);
                        self.alive.push(p);
                    }
                }
            }
        }
        let dt = 1.0 / fps;
        let mut budget = if first { (600.0 * fps) as usize } else { (10.0 * fps) as usize };
        while self.t + dt <= total + 1e-4 && budget > 0 {
            budget -= 1;
            self.t += dt;
            for (ei, e) in system.emitters.iter().enumerate() {
                let (rate, instant) = match e {
                    Emitter::Sphere { rate, instant, .. } | Emitter::Box { rate, instant, .. } => (*rate, *instant),
                };
                if instant > 0.0 && rate <= 0.0 {
                    continue;
                }
                self.acc[ei] = capped_acc(self.acc[ei] + rate * system.rate_mul * dt, system.maxcount);
                while self.acc[ei] >= 1.0 {
                    // The system is full: the spawns that are left could not have happened anyway,
                    // so the loop stops here instead of spinning through the whole cap once per
                    // emitter and per step. The accumulator is emptied, as the loop that ran it
                    // to the end did.
                    if self.alive.len() >= system.maxcount {
                        #[cfg(test)]
                        {
                            self.full_spawn_checks += 1;
                        }
                        self.acc[ei] = 0.0;
                        break;
                    }
                    self.acc[ei] -= 1.0;
                    let p = system.spawn(&mut self.rng, e);
                    self.alive.push(p);
                }
            }
            let t = self.t;
            for p in &mut self.alive {
                system.step(p, dt, t);
            }
            self.alive.retain(|p| p.age < p.life);
        }
        if budget == 0 {
            self.t = total;
        }
    }
}

/// `rotationrandom` / `angularvelocityrandom` values: "x y z" or one number for z (radians).
fn rot3(j: Option<&Json>) -> V3 {
    match j {
        Some(Json::Number(n)) => [0.0, 0.0, n.as_f64().unwrap_or(0.0) as f32],
        other => vec3(other, [0.0; 3]),
    }
}

fn hsv(h: f32, s: f32, v: f32) -> V3 {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Smooth pseudo-random field in [-1, 1]², changing with `t` (our own noise, not the engine's).
fn curl(x: f32, y: f32, t: f32) -> [f32; 2] {
    let n = |x: f32, y: f32| (x * 1.7 + (y * 2.3 + t).sin()).sin() * (y * 1.3 - (x * 1.9 - t * 0.7).cos()).cos();
    let e = 0.01;
    [(n(x, y + e) - n(x, y - e)) / (2.0 * e) * 0.3, -(n(x + e, y) - n(x - e, y)) / (2.0 * e) * 0.3]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_number_that_is_not_a_number_falls_back() {
        assert_eq!(num(Some(&json!("NaN")), 5.0), 5.0);
        assert_eq!(num(Some(&json!("inf")), 5.0), 5.0);
        assert_eq!(num(Some(&json!(1e300)), 5.0), 5.0);
        assert_eq!(num(Some(&json!("2.5")), 5.0), 2.5);
        assert_eq!(num(Some(&json!(3)), 5.0), 3.0);
        assert_eq!(vec3(Some(&json!("NaN 0 0")), [1.0; 3]), [1.0; 3]);
        assert_eq!(vec3(Some(&json!("1 2 3")), [0.0; 3]), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn a_hostile_count_cannot_spin_the_simulation() {
        // The counts a file can ask for, and what a step really turns on.
        assert_eq!(instant_count(1e30, 50), 50);
        assert_eq!(instant_count(3.7, 50), 3);
        assert_eq!(instant_count(0.0, 50), 0);
        assert_eq!(instant_count(-3.0, 50), 0);
        assert_eq!(instant_count(f32::NAN, 50), 0);
        assert_eq!(capped_acc(1e30, 50), 51.0);
        assert_eq!(capped_acc(f32::INFINITY, 50), 51.0);
        assert_eq!(capped_acc(f32::NAN, 50), 0.0);
        assert_eq!(capped_acc(0.5, 50), 0.5);
        assert_eq!(capped_acc(12.0, 50), 12.0);
        // And the whole first step ends, on a system that asks for everything at once.
        let def = json!({"maxcount": 50, "starttime": 0, "material": "m",
            "emitter": [{"name": "sphererandom", "instantaneous": 1e30, "rate": 1e30, "distancemax": 100}],
            "initializer": [{"name": "lifetimerandom", "min": 2, "max": 2}],
            "operator": [{"name": "alphafade"}], "renderer": [{"name": "sprite"}]});
        let s = System::new(def, None);
        let mut run = Run::new(&s, 7);
        run.advance(&s, 1.0, 30.0);
        assert!(run.alive.len() <= s.maxcount, "{}", run.alive.len());
        assert!(!run.alive.is_empty(), "the system still emits");
    }

    #[test]
    fn emits_and_fades() {
        let def = json!({"maxcount": 50, "starttime": 0, "material": "m",
            "emitter": [{"name": "sphererandom", "rate": 10, "distancemax": 100}],
            "initializer": [{"name": "lifetimerandom", "min": 2, "max": 2}],
            "operator": [{"name": "alphafade"}], "renderer": [{"name": "sprite"}]});
        let s = System::new(def, None);
        let p = s.simulate(1.0, 30.0, 7);
        assert!((8..=11).contains(&p.len()), "{}", p.len());
        let a = s.simulate(1.0, 30.0, 7);
        assert_eq!(p.len(), a.len());
        assert_eq!(p[0].pos, a[0].pos, "deterministic");
        assert!(p.iter().all(|q| (q.pos[0] * q.pos[0] + q.pos[1] * q.pos[1]).sqrt() <= 100.01 + 1.0));
        let sprites = s.sprites(1.0, 7, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0, &[], &[]);
        assert_eq!(sprites.len(), p.len());
    }

    /// A file can ask for as many emitters as it wants, and the work of a step grows with them:
    /// the count is capped.
    #[test]
    fn a_system_keeps_only_a_handful_of_emitters() {
        let mut em = Vec::new();
        for i in 0..100 {
            em.push(json!({"name": "sphererandom", "rate": 5, "distancemax": 100, "id": i}));
        }
        let def = json!({"maxcount": 100, "starttime": 0, "material": "m", "emitter": em,
            "initializer": [{"name": "lifetimerandom", "min": 2, "max": 2}],
            "operator": [{"name": "alphafade"}], "renderer": [{"name": "sprite"}]});
        let s = System::new(def, None);
        assert!(s.emitters.len() <= MAX_EMITTERS, "{} emitters", s.emitters.len());
    }

    /// An emitter stops its spawn loop after the first check at capacity in each warm-up step.
    #[test]
    fn a_hostile_system_stops_spawning_at_capacity_during_warmup() {
        const FPS: usize = 30;
        let mut em = Vec::new();
        for i in 0..100 {
            em.push(json!({"name": "sphererandom", "rate": 1e9, "instantaneous": 0, "distancemax": 100, "id": i}));
        }
        let def = json!({"starttime": 1e9, "material": "m", "emitter": em,
            "initializer": [{"name": "lifetimerandom", "min": 1, "max": 1}],
            "operator": [{"name": "alphafade"}], "renderer": [{"name": "sprite"}]});
        let s = System::new(def, None);
        let mut run = Run::new(&s, 7);
        run.advance(&s, s.starttime, FPS as f32);
        assert_eq!(s.emitters.len(), MAX_EMITTERS);
        assert_eq!(run.t, s.starttime);
        assert!(run.full_spawn_checks > 0, "the system must reach capacity");
        let max_checks = 600 * FPS * MAX_EMITTERS;
        assert!(
            run.full_spawn_checks <= max_checks,
            "{} attempts to spawn at capacity with a budget of {max_checks}",
            run.full_spawn_checks
        );
    }
}
