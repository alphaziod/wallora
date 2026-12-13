//! Scene description of a wallpaper: `project.json` (metadata + user properties) and
//! `scene.json` (camera, global settings, objects/layers, effects).

pub mod framing;
pub mod live;
pub mod sound;
pub mod xray;

pub use live::{Live, UserBinding, UserValues};
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;

/// `null` is accepted wherever an empty list or map is expected (seen in real files).
fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Parses JSON as written by the original editor: UTF-8 with an optional BOM.
pub fn from_slice<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> serde_json::Result<T> {
    serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
}

// ---------- project.json ----------

#[derive(Debug, Clone, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub title: String,
    /// `scene`, `video`, `web`, … (case varies between files).
    #[serde(default, rename = "type")]
    pub kind: String,
    /// Main file: `scene.json`, a video, `index.html`…
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub tags: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub general: ProjectGeneral,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProjectGeneral {
    #[serde(default, deserialize_with = "nullable")]
    pub properties: BTreeMap<String, Property>,
}

/// A setting shown to the user.
#[derive(Debug, Clone, Deserialize)]
pub struct Property {
    /// `bool`, `slider`, `color`, `combo`, `text`, `textinput`, `group`, …
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub value: Json,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub order: Option<i64>,
    /// Expression that hides the property depending on others.
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub options: Vec<PropertyOption>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PropertyOption {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: Json,
}

impl Project {
    /// Default values of all user properties.
    pub fn default_values(&self) -> UserValues {
        self.general.properties.iter().map(|(k, p)| (k.clone(), p.value.clone())).collect()
    }

    /// Properties in display order.
    pub fn ordered_properties(&self) -> Vec<(&str, &Property)> {
        let mut v: Vec<_> = self.general.properties.iter().map(|(k, p)| (k.as_str(), p)).collect();
        v.sort_by_key(|(_, p)| p.order.unwrap_or(i64::MAX));
        v
    }
}

// ---------- scene.json ----------

#[derive(Debug, Clone, Deserialize)]
pub struct Scene {
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default, deserialize_with = "nullable")]
    pub camera: Camera,
    /// Global settings (clear colour, bloom, parallax, camera shake…), all live values.
    #[serde(default, deserialize_with = "nullable")]
    pub general: BTreeMap<String, Live>,
    #[serde(default, deserialize_with = "nullable")]
    pub objects: Vec<Object>,
    /// Layers created by scripts (`thisScene.createLayer` with a model from
    /// `thisScene.createModelData`), written by the script host at every frame.
    #[serde(skip)]
    pub script_layers: Vec<ScriptLayer>,
    /// Shader constants of the 3D models' materials (files of the wallpaper), filled when the
    /// scene is loaded so scripts in them run (`brightness` = `globalThis.stageBri`…).
    #[serde(skip)]
    pub model_materials: Vec<ModelMaterial>,
}

/// The constants of one material of one model object.
#[derive(Debug, Clone)]
pub struct ModelMaterial {
    /// The model object's id.
    pub object: i64,
    /// The material file (`materials/models/…json`).
    pub path: String,
    pub constants: BTreeMap<String, Live>,
}

/// A layer a script created, drawing its own triangles with a material.
#[derive(Debug, Clone)]
pub struct ScriptLayer {
    pub name: String,
    /// Drawn just under this scene object (`thisScene.sortLayer`); None: above every object.
    pub before: Option<i64>,
    /// Drawn into this object instead of the scene (`setParent`): for a composition layer that
    /// does not copy the background, its picture is what its children draw.
    pub parent: Option<i64>,
    pub visible: bool,
    pub origin: [f32; 3],
    pub scale: [f32; 3],
    pub angles: [f32; 3],
    pub color: [f32; 3],
    pub alpha: f32,
    pub shapes: Vec<ScriptShape>,
}

/// One shape of a script model: a material and indexed triangles.
#[derive(Debug, Clone)]
pub struct ScriptShape {
    /// Material file (`materials/….json`).
    pub material: String,
    /// Vertex attributes in buffer order, as `IModelData` names: position, normal, tangent,
    /// uv, uv2, color, blendindices, blendweights.
    pub format: Vec<VertexAttribute>,
    pub vertices: std::sync::Arc<Vec<f32>>,
    pub indices: std::sync::Arc<Vec<u16>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VertexAttribute {
    Position,
    Normal,
    Tangent,
    Uv,
    Uv2,
    Color,
    BlendIndices,
    BlendWeights,
}

impl VertexAttribute {
    /// From the engine's `IModelData` constant.
    pub fn from_index(i: i64) -> Option<Self> {
        Some(match i {
            0 => Self::Position,
            1 => Self::Normal,
            2 => Self::Tangent,
            3 => Self::Uv,
            4 => Self::Uv2,
            5 => Self::Color,
            6 => Self::BlendIndices,
            7 => Self::BlendWeights,
            _ => return None,
        })
    }

    /// Floats per vertex.
    pub fn floats(self) -> usize {
        match self {
            Self::Position | Self::Normal => 3,
            Self::Uv | Self::Uv2 => 2,
            Self::Tangent | Self::Color | Self::BlendIndices | Self::BlendWeights => 4,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Camera {
    #[serde(default)]
    pub center: Option<String>,
    #[serde(default)]
    pub eye: Option<String>,
    #[serde(default)]
    pub up: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Image,
    Particle,
    Model,
    Text,
    Sound,
    Light,
    /// No content of its own: parent of other objects.
    Group,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Object {
    /// Missing in some editor-made scenes (then 0).
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub parent: Option<i64>,
    #[serde(default)]
    pub origin: Option<Live>,
    #[serde(default)]
    pub angles: Option<Live>,
    #[serde(default)]
    pub scale: Option<Live>,
    #[serde(default)]
    pub size: Option<Live>,
    #[serde(default)]
    pub visible: Option<Live>,
    #[serde(default)]
    pub alpha: Option<Live>,
    #[serde(default)]
    pub color: Option<Live>,
    #[serde(default)]
    pub brightness: Option<Live>,
    #[serde(default, rename = "parallaxDepth")]
    pub parallax_depth: Option<Live>,
    /// Path of the image model (`models/x.json`).
    #[serde(default)]
    pub image: Option<String>,
    /// Path of the particle system (`particles/x.json`).
    #[serde(default)]
    pub particle: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub text: Option<Live>,
    #[serde(default)]
    pub sound: Option<Json>,
    #[serde(default)]
    pub light: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub effects: Vec<Effect>,
    #[serde(default, deserialize_with = "nullable")]
    pub animationlayers: Vec<AnimationLayer>,
    /// Multipliers applied to a particle system.
    #[serde(default)]
    pub instanceoverride: Option<Json>,
    /// Everything not modelled above, kept as written.
    #[serde(flatten)]
    pub other: Map<String, Json>,
}

impl Scene {
    /// Replaces every keyframe-animated value by its value at `time` seconds (user bindings resolved
    /// for those values). Scripts are left to `wallora-script`.
    pub fn animate(&mut self, user: &UserValues, time: f64) {
        fn fix(slot: &mut Live, user: &UserValues, time: f64) {
            if slot.animation.is_some() {
                *slot = Live { value: slot.animated(user, time), user: None, script: slot.script.clone(), animation: None };
            }
        }
        for l in self.general.values_mut() {
            fix(l, user, time);
        }
        for o in &mut self.objects {
            // A camera object's keyframes move it from where it stands (3521337568 ends at "0 0").
            if o.other.contains_key("camera")
                && let Some(a) = o.origin.as_mut().and_then(|l| l.animation.as_mut())
            {
                a.relative = true;
            }
            for l in o.values_mut().flatten() {
                fix(l, user, time);
            }
            for e in &mut o.effects {
                for p in &mut e.passes {
                    for l in p.constantshadervalues.values_mut() {
                        fix(l, user, time);
                    }
                }
            }
            if let Some(Json::Object(m)) = o.instanceoverride.as_mut() {
                for v in m.values_mut() {
                    if let Ok(mut l) = serde_json::from_value::<Live>(v.clone())
                        && l.animation.is_some()
                    {
                        fix(&mut l, user, time);
                        *v = l.value;
                    }
                }
            }
        }
    }
}

impl Object {
    /// Every value of the object that can be animated or scripted.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Option<Live>> {
        [
            &mut self.origin,
            &mut self.angles,
            &mut self.scale,
            &mut self.size,
            &mut self.visible,
            &mut self.alpha,
            &mut self.color,
            &mut self.brightness,
            &mut self.parallax_depth,
            &mut self.text,
        ]
        .into_iter()
    }

    pub fn kind(&self) -> ObjectKind {
        if self.image.is_some() {
            ObjectKind::Image
        } else if self.particle.is_some() {
            ObjectKind::Particle
        } else if self.model.is_some() {
            ObjectKind::Model
        } else if self.text.is_some() {
            ObjectKind::Text
        } else if self.sound.is_some() {
            ObjectKind::Sound
        } else if self.light.is_some() {
            ObjectKind::Light
        } else {
            ObjectKind::Group
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Effect {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    /// `effects/<name>/effect.json`.
    pub file: String,
    #[serde(default)]
    pub visible: Option<Live>,
    /// Per-pass overrides, in pass order.
    #[serde(default, deserialize_with = "nullable")]
    pub passes: Vec<PassOverride>,
    /// SceneScript writes by pass index, including passes with no serialized overrides.
    #[serde(skip)]
    pub scripted_materials: BTreeMap<usize, BTreeMap<String, Json>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PassOverride {
    #[serde(default)]
    pub id: Option<i64>,
    /// Shader uniform values by material name.
    #[serde(default, deserialize_with = "nullable")]
    pub constantshadervalues: BTreeMap<String, Live>,
    /// Texture slots (`null` = keep the material's texture).
    #[serde(default, deserialize_with = "nullable")]
    pub textures: Vec<Option<String>>,
    /// Shader variant switches.
    #[serde(default, deserialize_with = "nullable")]
    pub combos: BTreeMap<String, i64>,
}

/// Puppet animation played on an image layer.
#[derive(Debug, Clone, Deserialize)]
pub struct AnimationLayer {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    /// Animation id inside the `.mdl`.
    pub animation: u32,
    #[serde(default)]
    pub additive: bool,
    /// Weight of the layer; may be bound to a user property (`{"user": …, "value": 0.3}`).
    #[serde(default)]
    pub blend: Option<Live>,
    /// Playback speed; may be bound to a user property.
    #[serde(default)]
    pub rate: Option<Live>,
    #[serde(default)]
    pub visible: Option<Live>,
}
