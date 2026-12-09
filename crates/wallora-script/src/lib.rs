//! Runs the JavaScript (SceneScript) attached to scene values and writes their results back into
//! the scene, so the renderer sees plain values. Scripts run in QuickJS with Wallora's own runtime
//! (`runtime.js`): no file, network or process access, a memory cap and a time limit.

use serde_json::{json, Value as Json};
use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::sync::Arc;
use wallora_scene::{Live, Object, Scene, ScriptLayer, ScriptShape, UserValues, VertexAttribute};

mod js;
use js::Js;

const RUNTIME_JS: &str = include_str!("runtime.js");

/// Where a script's result goes.
#[derive(Debug, Clone)]
enum Target {
    /// A field of an object (`visible`, `origin`…).
    Field(usize, &'static str),
    /// A shader constant of an effect pass.
    Constant { object: usize, effect: usize, pass: usize, key: String },
    /// A particle `instanceoverride` value (rate, count, size…).
    Override { object: usize, key: String },
    /// A text layer property kept as raw JSON (`pointsize`, `horizontalalign`…).
    Other { object: usize, key: &'static str },
    /// A shader constant of a 3D model's material.
    Material { index: usize, key: String },
    /// A global setting of the scene (`bloomhdrstrength`…).
    General { key: String },
}

/// Text layer properties scripts change (clock and date layouts move their text around).
/// Also a light's `intensity`.
const OTHER_FIELDS: [&str; 4] = ["pointsize", "horizontalalign", "verticalalign", "intensity"];

#[derive(Debug, Default)]
pub struct Outcome {
    /// Scripts run and frames simulated.
    pub scripts: usize,
    pub frames: u32,
    /// Messages from `console.log`.
    pub log: Vec<String>,
    /// Scripts that failed (they keep their value).
    pub errors: Vec<String>,
}

pub struct Options {
    /// Seconds simulated (scripts run frame by frame up to this time).
    pub time: f32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    /// Wall-clock limit for the whole run.
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self { time: 0.0, fps: 30, width: 1920, height: 1080, timeout: Duration::from_secs(10) }
    }
}

const FIELDS: [&str; 8] = ["origin", "scale", "angles", "visible", "alpha", "color", "brightness", "text"];

fn field<'a>(o: &'a Object, name: &str) -> Option<&'a Live> {
    match name {
        "origin" => o.origin.as_ref(),
        "scale" => o.scale.as_ref(),
        "angles" => o.angles.as_ref(),
        "visible" => o.visible.as_ref(),
        "alpha" => o.alpha.as_ref(),
        "color" => o.color.as_ref(),
        "brightness" => o.brightness.as_ref(),
        "text" => o.text.as_ref(),
        _ => None,
    }
}

fn field_mut<'a>(o: &'a mut Object, name: &str) -> Option<&'a mut Option<Live>> {
    Some(match name {
        "origin" => &mut o.origin,
        "scale" => &mut o.scale,
        "angles" => &mut o.angles,
        "visible" => &mut o.visible,
        "alpha" => &mut o.alpha,
        "color" => &mut o.color,
        "brightness" => &mut o.brightness,
        "text" => &mut o.text,
        _ => return None,
    })
}

/// A plain value: the script's result replaces the value, user binding and script.
fn set(slot: &mut Option<Live>, v: Json) {
    let animation = slot.as_ref().and_then(|l| l.animation.clone());
    *slot = Some(Live { value: v, user: None, script: None, animation });
}

/// Resolves `scriptproperties`: plain values, or `{"user": name, "value": v}` bindings.
fn script_properties(p: &Json, user: &UserValues) -> Json {
    match p {
        Json::Object(m) => Json::Object(
            m.iter()
                .map(|(k, v)| {
                    let r = match v {
                        Json::Object(b) if b.contains_key("value") => match b.get("user") {
                            Some(Json::String(n)) => user.get(n).cloned().unwrap_or_else(|| b["value"].clone()),
                            Some(Json::Object(u)) => u
                                .get("name")
                                .and_then(Json::as_str)
                                .and_then(|n| user.get(n))
                                .cloned()
                                .unwrap_or_else(|| b["value"].clone()),
                            _ => b["value"].clone(),
                        },
                        other => other.clone(),
                    };
                    (k.clone(), r)
                })
                .collect(),
        ),
        _ => Json::Null,
    }
}

/// The scripts of a scene: where each result goes, and the runtime's input.
fn collect(scene: &Scene, user: &UserValues, opts: &Options) -> (Vec<Target>, Option<Json>) {
    let mut targets = Vec::new();
    let mut scripts = Vec::new();
    let mut layers = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        let mut fields = serde_json::Map::new();
        for f in FIELDS {
            if let Some(l) = field(o, f) {
                fields.insert(f.into(), l.resolve(user));
                if let Some(s) = &l.script {
                    targets.push(Target::Field(i, f));
                    scripts.push(json!({"layer": o.id, "field": f, "value": l.resolve(user),
                        "properties": script_properties(&s.properties, user), "source": s.source}));
                }
            }
        }
        // The layer's size, read by scripts (`thisScene.getLayer(…).size.x`); changes are not applied back.
        if let Some(l) = &o.size {
            fields.insert("size".into(), l.resolve(user));
        }
        for k in OTHER_FIELDS {
            let Some(l) = o.other.get(k).and_then(|v| serde_json::from_value::<Live>(v.clone()).ok()) else { continue };
            fields.insert(k.into(), l.resolve(user));
            if let Some(s) = &l.script {
                targets.push(Target::Other { object: i, key: k });
                scripts.push(json!({"layer": o.id, "field": k, "value": l.resolve(user),
                    "properties": script_properties(&s.properties, user), "source": s.source}));
            }
        }
        for (k, v) in o.instanceoverride.as_ref().and_then(Json::as_object).into_iter().flatten() {
            let Ok(l) = serde_json::from_value::<Live>(v.clone()) else { continue };
            if let Some(s) = &l.script {
                targets.push(Target::Override { object: i, key: k.clone() });
                scripts.push(json!({"layer": o.id, "field": k, "value": l.resolve(user),
                    "properties": script_properties(&s.properties, user), "source": s.source}));
            }
        }
        let effects: Vec<Json> = o.effects.iter().map(|e| {
            let passes: Vec<_> = e.passes.iter().map(|p| {
                p.constantshadervalues.iter().map(|(k, l)| (k.clone(), l.resolve(user))).collect::<serde_json::Map<_, _>>()
            }).collect();
            let visible = e.visible.as_ref().and_then(|v| v.bool(user)).unwrap_or(true);
            json!({"name": e.name, "visible": visible, "passes": passes})
        }).collect();
        layers.push(json!({"id": o.id, "name": o.name, "fields": fields, "effects": effects}));
        for (ei, e) in o.effects.iter().enumerate() {
            for (pi, p) in e.passes.iter().enumerate() {
                for (k, l) in &p.constantshadervalues {
                    if let Some(s) = &l.script {
                        targets.push(Target::Constant { object: i, effect: ei, pass: pi, key: k.clone() });
                        scripts.push(json!({"layer": o.id, "field": k, "effect": ei, "pass": pi, "value": l.resolve(user),
                            "properties": script_properties(&s.properties, user), "source": s.source}));
                    }
                }
            }
        }
    }
    for (k, l) in &scene.general {
        if let Some(s) = &l.script {
            targets.push(Target::General { key: k.clone() });
            scripts.push(json!({"layer": -1, "field": k, "value": l.resolve(user),
                "properties": script_properties(&s.properties, user), "source": s.source}));
        }
    }
    for (index, m) in scene.model_materials.iter().enumerate() {
        for (k, l) in &m.constants {
            if let Some(s) = &l.script {
                targets.push(Target::Material { index, key: k.clone() });
                scripts.push(json!({"layer": m.object, "field": k, "value": l.resolve(user),
                    "properties": script_properties(&s.properties, user), "source": s.source}));
            }
        }
    }
    if scripts.is_empty() {
        return (targets, None);
    }
    let input = json!({
        "width": opts.width, "height": opts.height, "time": opts.time, "fps": opts.fps,
        "user": user, "layers": layers, "scripts": scripts,
    });
    (targets, Some(input))
}

/// Writes the runtime's results into `scene`.
fn write_back(scene: &mut Scene, targets: &[Target], out: &Json, outcome: &mut Outcome) {
    outcome.frames = out["frames"].as_u64().unwrap_or(0) as u32;
    outcome.log.extend(out["log"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)));
    outcome.errors.extend(out["errors"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)));
    // Layer properties changed by any script (its own value, or another layer through thisScene).
    for l in out["layers"].as_array().into_iter().flatten() {
        let Some(id) = l["id"].as_i64() else { continue };
        let Some(o) = scene.objects.iter_mut().find(|o| o.id == id) else { continue };
        for (k, v) in l["fields"].as_object().into_iter().flatten() {
            if let Some(slot) = field_mut(o, k) {
                set(slot, v.clone());
            } else if OTHER_FIELDS.contains(&k.as_str()) {
                o.other.insert(k.clone(), v.clone());
            }
        }
        for change in l["effects"].as_array().into_iter().flatten() {
            let Some(index) = change["index"].as_u64().and_then(|i| usize::try_from(i).ok()) else { continue };
            let Some(effect) = o.effects.get_mut(index) else { continue };
            if let Some(visible) = change["visible"].as_bool() {
                set(&mut effect.visible, json!(visible));
            }
            for pass in change["passes"].as_array().into_iter().flatten() {
                let Some(index) = pass["index"].as_u64().and_then(|i| usize::try_from(i).ok()) else { continue };
                let Some(values) = pass["values"].as_object() else { continue };
                effect.scripted_materials.entry(index).or_default().extend(
                    values.iter().map(|(key, value)| (key.clone(), value.clone())),
                );
            }
        }
    }
    // Each script's own value.
    for v in out["values"].as_array().into_iter().flatten() {
        let (Some(i), Some(value)) = (v["index"].as_u64(), v.get("value")) else { continue };
        if value.is_null() {
            continue;
        }
        match targets.get(i as usize) {
            Some(Target::Field(o, f)) => {
                if let Some(slot) = field_mut(&mut scene.objects[*o], f) {
                    set(slot, value.clone());
                }
            }
            Some(Target::General { key }) => {
                let mut slot = scene.general.remove(key);
                set(&mut slot, value.clone());
                if let Some(l) = slot {
                    scene.general.insert(key.clone(), l);
                }
            }
            Some(Target::Material { index, key }) => {
                if let Some(l) = scene.model_materials.get_mut(*index).and_then(|m| m.constants.get_mut(key)) {
                    let mut slot = Some(l.clone());
                    set(&mut slot, value.clone());
                    if let Some(v) = slot {
                        *l = v;
                    }
                }
            }
            Some(Target::Constant { object, effect, pass, key }) => {
                let consts = &mut scene.objects[*object].effects[*effect].passes[*pass].constantshadervalues;
                let mut slot = consts.remove(key);
                set(&mut slot, value.clone());
                if let Some(l) = slot {
                    consts.insert(key.clone(), l);
                }
            }
            Some(Target::Other { object, key }) => {
                scene.objects[*object].other.insert((*key).to_string(), value.clone());
            }
            Some(Target::Override { object, key }) => {
                if let Some(Json::Object(m)) = scene.objects[*object].instanceoverride.as_mut() {
                    m.insert(key.clone(), value.clone());
                }
            }
            None => {}
        }
    }
}

/// Runs every script of `scene` from the start up to `opts.time` and replaces scripted values by
/// their results. Scripts that fail keep their value.
pub fn apply(scene: &mut Scene, user: &UserValues, opts: &Options) -> Outcome {
    let (targets, input) = collect(scene, user, opts);
    let mut outcome = Outcome { scripts: targets.len(), ..Default::default() };
    let Some(input) = input else { return outcome };
    let result = match run(&input.to_string(), opts.timeout) {
        Ok((r, created)) => {
            scene.script_layers = created;
            r
        }
        Err(e) => {
            outcome.errors.push(e);
            return outcome;
        }
    };
    match serde_json::from_str::<Json>(&result) {
        Ok(out) => write_back(scene, &targets, &out, &mut outcome),
        Err(_) => outcome.errors.push("script runtime returned no result".into()),
    }
    outcome
}

fn run(input: &str, timeout: Duration) -> Result<(String, Vec<ScriptLayer>), String> {
    let deadline = std::sync::Arc::new(std::sync::Mutex::new(Instant::now() + timeout));
    let mut js = Js::new(deadline)?;
    js.eval(RUNTIME_JS, None)?;
    let out = js.eval("__walloraRun(__input)", Some(input))?;
    let created = created_layers(&mut js, &mut HashMap::new());
    Ok((out, created))
}

/// Model buffers already copied, by (model, shape): unchanged ones are reused.
type MeshCache = HashMap<(u32, usize), (Arc<Vec<f32>>, Arc<Vec<u16>>)>;

/// The layers scripts created, with their models (`__walloraCreated`).
fn created_layers(js: &mut Js, cache: &mut MeshCache) -> Vec<ScriptLayer> {
    let Ok(text) = js.eval("__walloraCreated()", None) else { return Vec::new() };
    let Ok(Json::Array(list)) = serde_json::from_str::<Json>(&text) else { return Vec::new() };
    // The typed arrays are read only when a buffer changed.
    let changed = list.iter().flat_map(|l| l["shapes"].as_array().into_iter().flatten()).any(|s| s["vertices"].is_number() || s["indices"].is_number());
    let mut buffers: Vec<Option<Vec<u8>>> = if changed { js.buffers().into_iter().map(Some).collect() } else { Vec::new() };
    let mut take = |v: &Json| v.as_u64().and_then(|i| buffers.get_mut(i as usize)).and_then(Option::take);
    let v3 = |v: &Json, d: f32| -> [f32; 3] { [0, 1, 2].map(|i| v.get(i).and_then(Json::as_f64).map_or(d, |x| x as f32)) };
    let mut out = Vec::new();
    let mut alive = std::collections::HashSet::new();
    for l in &list {
        let model = l["model"].as_u64().unwrap_or(0) as u32;
        let mut shapes = Vec::new();
        for (i, sh) in l["shapes"].as_array().into_iter().flatten().enumerate() {
            alive.insert((model, i));
            let entry = cache.entry((model, i)).or_insert_with(|| (Arc::new(Vec::new()), Arc::new(Vec::new())));
            if let Some(bytes) = take(&sh["vertices"]) {
                // Float32Array expected; other arrays are not vertex data the renderer reads.
                entry.0 = Arc::new(if sh["vertexType"] == "f32" { bytemuck::pod_collect_to_vec(&bytes) } else { Vec::new() });
            }
            if let Some(bytes) = take(&sh["indices"]) {
                entry.1 = Arc::new(match sh["indexType"].as_str() {
                    Some("u16") => bytemuck::pod_collect_to_vec(&bytes),
                    // 32-bit indices: kept when they fit 16 bits.
                    Some("u32") => bytemuck::pod_collect_to_vec::<u8, u32>(&bytes).into_iter().map(|i| i.min(u16::MAX as u32) as u16).collect(),
                    _ => Vec::new(),
                });
            }
            shapes.push(ScriptShape {
                material: sh["material"].as_str().unwrap_or_default().to_string(),
                format: sh["format"].as_array().into_iter().flatten().filter_map(|f| f.as_i64().and_then(VertexAttribute::from_index)).collect(),
                vertices: entry.0.clone(),
                indices: entry.1.clone(),
            });
        }
        let id = |k: &str| l[k].as_f64().map(|v| v as i64);
        out.push(ScriptLayer {
            name: l["name"].as_str().unwrap_or_default().to_string(),
            before: id("before"),
            parent: id("parent"),
            visible: l["visible"].as_bool().unwrap_or(true),
            origin: v3(&l["origin"], 0.0),
            scale: v3(&l["scale"], 1.0),
            angles: v3(&l["angles"], 0.0),
            color: v3(&l["color"], 1.0),
            alpha: l["alpha"].as_f64().unwrap_or(1.0) as f32,
            shapes,
        });
    }
    cache.retain(|k, _| alive.contains(k));
    out
}

/// Scripts kept running between frames (for live playback): set up once, then stepped.
pub struct Host {
    js: Js,
    targets: Vec<Target>,
    deadline: std::sync::Arc<std::sync::Mutex<Instant>>,
    /// Per-frame time limit.
    pub budget: Duration,
    /// Errors from the setup, reported with the first step.
    pending: Vec<String>,
    pub scripts: usize,
    /// Spectrum handed to the scripts at the next step, as JSON.
    audio: Option<String>,
    /// Pointer handed to the scripts at the next step, as JSON.
    pointer: Option<String>,
    /// Buffers of the models scripts made, kept between frames.
    meshes: MeshCache,
}

impl Host {
    /// Pointer for the coming frame: position in screen pixels from the top left, in scene
    /// pixels (y up), and whether the left and right buttons are down. Scripts see it in
    /// `input` and get `cursorMove`, `cursorDown`, `cursorUp`, `cursorClick` events.
    pub fn set_pointer(&mut self, screen: [f32; 2], world: [f32; 2], left: bool, right: bool) {
        self.pointer = Some(json!({"screen": screen, "world": world, "left": left, "right": right}).to_string());
    }

    /// Spectrum of the coming frame for `engine.registerAudioBuffers`: per resolution (16, 32,
    /// 64), the left and right bands.
    pub fn set_audio(&mut self, spectra: &[(usize, &[f32], &[f32])]) {
        let mut m = serde_json::Map::new();
        for (n, l, r) in spectra {
            m.insert(n.to_string(), json!([l, r]));
        }
        self.audio = Some(Json::Object(m).to_string());
    }

    /// None when the scene has no script.
    pub fn new(scene: &Scene, user: &UserValues, opts: &Options) -> Result<Option<Self>, String> {
        let (targets, input) = collect(scene, user, opts);
        let Some(input) = input else { return Ok(None) };
        let deadline = std::sync::Arc::new(std::sync::Mutex::new(Instant::now() + opts.timeout));
        let mut js = Js::new(deadline.clone())?;
        js.eval(RUNTIME_JS, None)?;
        let init = js.eval("__walloraInit(__input)", Some(&input.to_string()))?;
        let pending = serde_json::from_str::<Json>(&init)
            .ok()
            .and_then(|j| j["errors"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        Ok(Some(Self { js, scripts: targets.len(), targets, deadline, budget: Duration::from_millis(50), pending, audio: None, pointer: None, meshes: HashMap::new() }))
    }

    /// Runs one frame of `dt` seconds and writes the results into `scene` (a fresh copy of the
    /// scene each frame: results are absolute values).
    pub fn step(&mut self, scene: &mut Scene, dt: f32) -> Outcome {
        let mut outcome = Outcome { scripts: self.scripts, errors: std::mem::take(&mut self.pending), ..Default::default() };
        if let Ok(mut d) = self.deadline.lock() {
            *d = Instant::now() + self.budget;
        }
        let audio = self.audio.take().unwrap_or_else(|| "undefined".into());
        let pointer = self.pointer.take().unwrap_or_else(|| "undefined".into());
        match self.js.eval(&format!("__walloraStep({dt}, true, {audio}, {pointer})"), None) {
            Ok(r) => match serde_json::from_str::<Json>(&r) {
                Ok(out) => write_back(scene, &self.targets, &out, &mut outcome),
                Err(_) => outcome.errors.push("script runtime returned no result".into()),
            },
            Err(e) => outcome.errors.push(e),
        }
        // Reading the created layers is not part of the script's time budget.
        if let Ok(mut d) = self.deadline.lock() {
            *d = Instant::now() + Duration::from_secs(1);
        }
        scene.script_layers = created_layers(&mut self.js, &mut self.meshes);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_and_exports() {
        let scene_json = r#"{"objects": [
            {"id": 1, "name": "a", "origin": {"value": "10 20 0", "script": "export function update(value) { value.x += 5; return value; }"}},
            {"id": 2, "name": "b", "visible": {"value": false, "script": "import * as WEMath from 'WEMath';\nexport var scriptProperties = createScriptProperties().addSlider({name:'k', value: 1}).finish();\nexport function update(v) { thisScene.getLayer('a').alpha = WEMath.mix(0, 1, scriptProperties.k); return true; }", "scriptproperties": {"k": 0.5}}}
        ]}"#;
        let mut scene: Scene = serde_json::from_str(scene_json).unwrap();
        let out = apply(&mut scene, &UserValues::new(), &Options { time: 1.0, fps: 2, ..Default::default() });
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.frames, 3);
        let origin = scene.objects[0].origin.as_ref().unwrap();
        assert!(origin.script.is_none());
        assert_eq!(origin.value, json!("25 20 0"));
        assert_eq!(scene.objects[1].visible.as_ref().unwrap().value, json!(true));
        assert_eq!(scene.objects[0].alpha.as_ref().unwrap().value, json!(0.5));
    }

    #[test]
    fn host_steps_like_a_full_run() {
        let src = r#"{"objects": [{"id": 1, "name": "a", "origin": {"value": "10 20 0", "script": "export function update(value) { value.x += 5; return value; }"}}]}"#;
        let base: Scene = serde_json::from_str(src).unwrap();
        let mut host = Host::new(&base, &UserValues::new(), &Options::default()).unwrap().unwrap();
        let mut last = base.clone();
        for _ in 0..3 {
            last = base.clone();
            let out = host.step(&mut last, 0.5);
            assert!(out.errors.is_empty(), "{:?}", out.errors);
        }
        assert_eq!(last.objects[0].origin.as_ref().unwrap().value, json!("25 20 0"));
    }

    #[test]
    fn scripts_update_effects_across_live_frames() {
        let base: Scene = serde_json::from_value(json!({"objects": [
            {"id": 1, "name": "pond", "effects": [
                {"name": "water", "file": "water.json", "visible": false, "passes": [
                    {}, {"constantshadervalues": {"strength": 2}}
                ]}
            ]},
            {"id": 2, "brightness": 1, "visible": {"value": true, "script": r#"
                const fx = thisScene.getLayer('pond').getEffect('water');
                const light = fx.getMaterial(1);
                let frame = 0;
                export function update(value) {
                    if (frame++ === 0) {
                        thisLayer.alpha = fx.getMaterialCount();
                        light.strength = light.strength + 1;
                        fx.getMaterial(2).setValue('tint', new Vec3(1, 0.5, 0));
                    }
                    fx.visible = frame === 1;
                    thisLayer.brightness = fx.getMaterial(1).strength;
                    return value;
                }
            "#}}
        ]})).unwrap();
        let user = UserValues::new();
        let mut host = Host::new(&base, &user, &Options::default()).unwrap().unwrap();
        for expected_visibility in [true, false] {
            let mut scene = base.clone();
            let out = host.step(&mut scene, 0.1);
            assert!(out.errors.is_empty(), "{:?}", out.errors);
            let effect = &scene.objects[0].effects[0];
            assert_eq!(effect.visible.as_ref().unwrap().bool(&user), Some(expected_visibility));
            assert_eq!(effect.scripted_materials[&1]["strength"], json!(3));
            assert_eq!(effect.scripted_materials[&2]["tint"], json!("1 0.5 0"));
            assert_eq!(scene.objects[1].alpha.as_ref().unwrap().value, json!(2));
            assert_eq!(scene.objects[1].brightness.as_ref().unwrap().value, json!(3));
        }
        let mut still = base.clone();
        let out = apply(&mut still, &user, &Options::default());
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(still.objects[0].effects[0].scripted_materials[&1]["strength"], json!(3));
    }

    #[test]
    fn pointer_events_reach_scripts() {
        let src = r#"{"objects": [{"id": 1, "name": "a", "origin": {"value": "0 0 0", "script": "let n = 0; export function cursorClick(e) { n = e.worldPosition.x; } export function update(value) { value.x = n + (input.cursorLeftDown ? 1000 : 0); return value; }"}}]}"#;
        let base: Scene = serde_json::from_str(src).unwrap();
        let mut host = Host::new(&base, &UserValues::new(), &Options::default()).unwrap().unwrap();
        let mut s = base.clone();
        host.set_pointer([10.0, 10.0], [40.0, 50.0], true, false);
        host.step(&mut s, 0.1);
        assert_eq!(s.objects[0].origin.as_ref().unwrap().value, json!("1000 0 0"));
        let mut s = base.clone();
        host.set_pointer([10.0, 10.0], [40.0, 50.0], false, false);
        let out = host.step(&mut s, 0.1);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(s.objects[0].origin.as_ref().unwrap().value, json!("40 0 0"));
    }

    #[test]
    fn minified_imports_and_exports() {
        let mut scene: Scene = serde_json::from_str(
            r#"{"objects": [{"id": 1, "name": "a", "origin": {"value": "10 20 0", "script": "import*as $m from'WEMath';export function update($v){$v.x+=5;return $v;}"}}]}"#,
        )
        .unwrap();
        let out = apply(&mut scene, &UserValues::new(), &Options::default());
        assert!(out.errors.is_empty(), "{:?}", out.errors);
    }

    #[test]
    fn runaway_script_is_stopped() {
        let mut scene: Scene = serde_json::from_str(
            r#"{"objects": [{"id": 1, "name": "a", "visible": {"value": true, "script": "export function update(v) { while (true) {} }"}}]}"#,
        )
        .unwrap();
        let t = Instant::now();
        let out = apply(&mut scene, &UserValues::new(), &Options { timeout: Duration::from_millis(300), ..Default::default() });
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(!out.errors.is_empty());
    }

    /// A script cannot take the memory of the machine: the buffers it asks for are
    /// capped, and the script fails instead of taking the reader down.
    #[test]
    fn a_script_cannot_exhaust_the_memory() {
        let src = r#"{"objects": [{"id": 1, "name": "a", "visible": {"value": true, "script":
            "let n = 0; export function update(v) { if (n++ === 0) globalThis.keep = new ArrayBuffer(1024 * 1024 * 1024); v.x = n; return v; }"}}]}"#;
        let base: Scene = serde_json::from_str(src).unwrap();
        let mut host = Host::new(&base, &UserValues::new(), &Options::default()).unwrap().unwrap();
        let mut scene = base.clone();
        let out = host.step(&mut scene, 0.1);
        assert!(!out.errors.is_empty(), "the script should have failed");
        assert!(out.errors[0].contains("not enough memory"), "{:?}", out.errors);
        // The reader is still standing: the next frame runs.
        let mut scene = base.clone();
        let out = host.step(&mut scene, 0.1);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(scene.objects[0].visible.as_ref().unwrap().value, json!(true));
    }

    /// A script may hold the buffers it needs: the cap leaves the small ones free.
    #[test]
    fn a_script_may_hold_a_buffer() {
        let src = r#"{"objects": [{"id": 1, "name": "a", "visible": {"value": true, "script":
            "export function update(v) { globalThis.keep = new ArrayBuffer(1024 * 1024); v.x = globalThis.keep.byteLength; return v; }"}}]}"#;
        let mut scene: Scene = serde_json::from_str(src).unwrap();
        let out = apply(&mut scene, &UserValues::new(), &Options { time: 0.0, fps: 1, ..Default::default() });
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(scene.objects[0].visible.as_ref().unwrap().value, json!(true));
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;

    /// Clock and date scripts use the locale functions: they must answer, not abort.
    #[test]
    fn dates_and_locale_functions_answer() {
        let src = r#"{"objects": [{"id": 1, "name": "clock", "text": {"value": "", "script":
            "export function update(v) { const d = new Date(2026, 11, 5, 23, 7, 9); return [d.toLocaleTimeString(), d.toLocaleDateString(), (1234.5).toLocaleString(), typeof Intl, String(d.getHours()).padStart(2, '0')].join('|'); }"}}]}"#;
        let mut scene: Scene = serde_json::from_str(src).unwrap();
        let out = apply(&mut scene, &UserValues::new(), &Options { time: 0.0, fps: 1, ..Default::default() });
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let text = scene.objects[0].text.as_ref().unwrap().value.to_string();
        eprintln!("locale output: {text}");
        assert!(text.contains("|23"), "{text}");
    }
}
