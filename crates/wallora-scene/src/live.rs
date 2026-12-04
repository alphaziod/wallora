//! "Live" values: almost any value of a scene can be plain, bound to a user property,
//! driven by a script or animated with keyframes.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;

/// Current values of the user properties (`project.json` → `general.properties`), by name.
pub type UserValues = BTreeMap<String, Json>;

#[derive(Debug, Clone, PartialEq)]
pub enum UserBinding {
    /// The value is the property's value.
    Property(String),
    /// The value is `true` when the property's value equals `condition`.
    Condition { name: String, condition: String },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Keyframe {
    pub frame: f64,
    pub value: f64,
    #[serde(default)]
    pub back: Option<Handle>,
    #[serde(default)]
    pub front: Option<Handle>,
    #[serde(default)]
    pub lockangle: bool,
    #[serde(default)]
    pub locklength: bool,
}

/// Bezier handle of a keyframe, relative to the key.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Handle {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub magic: bool,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AnimationOptions {
    pub fps: f64,
    /// Length in frames.
    pub length: f64,
    /// `single`, `loop`, …
    pub mode: String,
    #[serde(default)]
    pub wraploop: Option<bool>,
    #[serde(default)]
    pub smoothing: Option<f64>,
    #[serde(default)]
    pub stiffness: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub options: AnimationOptions,
    /// One channel per component (`c0` = x, `c1` = y, …).
    pub channels: Vec<Vec<Keyframe>>,
    pub relative: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// JavaScript module source (SceneScript).
    pub source: String,
    pub properties: Json,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// Value used when nothing else applies.
    pub value: Json,
    pub user: Option<UserBinding>,
    pub script: Option<Script>,
    pub animation: Option<Animation>,
}

impl Live {
    pub fn plain(value: Json) -> Self {
        Self { value, user: None, script: None, animation: None }
    }

    /// Value after applying the user property binding (scripts and animations not evaluated).
    pub fn resolve(&self, user: &UserValues) -> Json {
        match &self.user {
            Some(UserBinding::Property(name)) => user.get(name).cloned().unwrap_or_else(|| self.value.clone()),
            Some(UserBinding::Condition { name, condition }) => match user.get(name) {
                Some(v) => Json::Bool(json_text(v) == *condition),
                None => self.value.clone(),
            },
            None => self.value.clone(),
        }
    }

    pub fn f32(&self, user: &UserValues) -> Option<f32> {
        as_f32(&self.resolve(user))
    }

    pub fn bool(&self, user: &UserValues) -> Option<bool> {
        as_bool(&self.resolve(user))
    }

    /// `"x y z"` (or one number repeated).
    pub fn vec3(&self, user: &UserValues) -> Option<[f32; 3]> {
        as_vec3(&self.resolve(user))
    }
}

/// Text form used to compare property values with conditions (`true` → "1"… as written in files).
fn json_text(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        Json::Bool(b) => if *b { "1" } else { "0" }.into(),
        other => other.to_string(),
    }
}

pub fn as_f32(v: &Json) -> Option<f32> {
    match v {
        Json::Number(n) => n.as_f64().map(|x| x as f32),
        Json::String(s) => s.trim().parse().ok(),
        Json::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

pub fn as_bool(v: &Json) -> Option<bool> {
    match v {
        Json::Bool(b) => Some(*b),
        Json::Number(n) => n.as_f64().map(|x| x != 0.0),
        Json::String(s) => match s.trim() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub fn as_vec3(v: &Json) -> Option<[f32; 3]> {
    match v {
        Json::String(s) => {
            let p: Vec<f32> = s.split_whitespace().map(|x| x.parse().ok()).collect::<Option<_>>()?;
            match p.as_slice() {
                [x] => Some([*x; 3]),
                [x, y] => Some([*x, *y, 0.0]),
                [x, y, z, ..] => Some([*x, *y, *z]),
                _ => None,
            }
        }
        other => as_f32(other).map(|x| [x; 3]),
    }
}

impl<'de> Deserialize<'de> for Live {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Json::deserialize(d)?;
        let Json::Object(map) = &raw else { return Ok(Live::plain(raw)) };
        let structured = map.contains_key("value")
            && (map.contains_key("user") || map.contains_key("script") || map.contains_key("animation"));
        if !structured {
            return Ok(Live::plain(raw));
        }
        let value = map.get("value").cloned().unwrap_or(Json::Null);
        let user = match map.get("user") {
            Some(Json::String(s)) => Some(UserBinding::Property(s.clone())),
            Some(Json::Object(o)) => Some(UserBinding::Condition {
                name: o.get("name").and_then(Json::as_str).unwrap_or_default().to_string(),
                condition: o.get("condition").map(json_text).unwrap_or_default(),
            }),
            _ => None,
        };
        let script = map.get("script").and_then(Json::as_str).map(|s| Script {
            source: s.to_string(),
            properties: map.get("scriptproperties").cloned().unwrap_or(Json::Null),
        });
        let animation = match map.get("animation") {
            Some(Json::Object(a)) => Some(parse_animation(a).map_err(serde::de::Error::custom)?),
            _ => None,
        };
        Ok(Live { value, user, script, animation })
    }
}

fn parse_animation(a: &Map<String, Json>) -> Result<Animation, serde_json::Error> {
    let options: AnimationOptions = serde_json::from_value(a.get("options").cloned().unwrap_or(Json::Null))?;
    let mut channels = Vec::new();
    while let Some(c) = a.get(&format!("c{}", channels.len())) {
        channels.push(serde_json::from_value(c.clone())?);
    }
    let relative = a.get("relative").and_then(as_bool).unwrap_or(false);
    Ok(Animation { options, channels, relative })
}
