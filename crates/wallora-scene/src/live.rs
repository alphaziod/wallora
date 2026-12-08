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

impl Animation {
    /// Frame shown at `time` seconds, following the loop mode.
    fn frame(&self, time: f64) -> f64 {
        let len = self.options.length.max(1.0);
        let f = time * self.options.fps;
        match self.options.mode.as_str() {
            "single" => f.clamp(0.0, len),
            "mirror" => {
                let p = f.rem_euclid(2.0 * len);
                if p > len { 2.0 * len - p } else { p }
            }
            _ => f.rem_euclid(len),
        }
    }

    /// Value of every channel at `time` (Bézier curves between keys; handles in frames and value units).
    pub fn sample(&self, time: f64) -> Vec<Option<f64>> {
        let f = self.frame(time);
        self.channels.iter().map(|keys| sample_channel(keys, f)).collect()
    }
}

fn sample_channel(keys: &[Keyframe], f: f64) -> Option<f64> {
    let first = keys.first()?;
    if keys.len() == 1 || f <= first.frame {
        return Some(first.value);
    }
    let last = keys.last()?;
    if f >= last.frame {
        return Some(last.value);
    }
    let i = keys.windows(2).position(|w| f >= w[0].frame && f <= w[1].frame)?;
    let (a, b) = (&keys[i], &keys[i + 1]);
    let span = (b.frame - a.frame).max(1e-9);
    let handle = |h: &Option<Handle>, sign: f64| match h {
        Some(h) if h.enabled => (h.x.abs() * sign).clamp(-span, span),
        _ => sign * span / 3.0,
    };
    let p0 = (a.frame, a.value);
    let p1 = (a.frame + handle(&a.front, 1.0), a.value + a.front.as_ref().filter(|h| h.enabled).map_or(0.0, |h| h.y));
    let p2 = (b.frame + handle(&b.back, -1.0), b.value + b.back.as_ref().filter(|h| h.enabled).map_or(0.0, |h| h.y));
    let p3 = (b.frame, b.value);
    let bez = |t: f64, a: f64, b: f64, c: f64, d: f64| {
        let u = 1.0 - t;
        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
    };
    // Find t where the curve's frame is f (it increases with t), then read the value.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if bez(mid, p0.0, p1.0, p2.0, p3.0) < f {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(bez((lo + hi) / 2.0, p0.1, p1.1, p2.1, p3.1))
}

impl Live {
    /// Resolved value with the keyframe animation applied at `time` (scripts not evaluated).
    pub fn animated(&self, user: &UserValues, time: f64) -> Json {
        let base = self.resolve(user);
        let Some(anim) = &self.animation else { return base };
        let sampled = anim.sample(time);
        match &base {
            Json::String(s) if s.split_whitespace().count() > 1 => {
                let mut parts: Vec<f64> = s.split_whitespace().map(|x| x.parse().unwrap_or(0.0)).collect();
                for (i, v) in sampled.iter().enumerate() {
                    if let (Some(v), Some(p)) = (v, parts.get_mut(i)) {
                        *p = if anim.relative { *p + v } else { *v };
                    }
                }
                Json::String(parts.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" "))
            }
            Json::Bool(b) => match sampled.first().copied().flatten() {
                Some(v) => Json::Bool(if anim.relative { (*b as u8 as f64 + v) > 0.5 } else { v > 0.5 }),
                None => base.clone(),
            },
            other => match (as_f32(other), sampled.first().copied().flatten()) {
                (Some(b), Some(v)) => serde_json::json!(if anim.relative { b as f64 + v } else { v }),
                (None, Some(v)) => serde_json::json!(v),
                _ => base.clone(),
            },
        }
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
    let x = match v {
        Json::Number(n) => n.as_f64().map(|x| x as f32)?,
        Json::String(s) => s.trim().parse().ok()?,
        Json::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => return None,
    };
    // "NaN" and "inf" parse, and 1e300 overflows to infinity: a wallpaper's numbers have to
    // stay numbers, or every matrix they feed turns NaN and the layer is never drawn.
    x.is_finite().then_some(x)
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
    let out = match v {
        Json::String(s) => {
            let p: Vec<f32> = s.split_whitespace().map(|x| x.parse().ok()).collect::<Option<_>>()?;
            match p.as_slice() {
                [x] => [*x; 3],
                [x, y] => [*x, *y, 0.0],
                [x, y, z, ..] => [*x, *y, *z],
                _ => return None,
            }
        }
        other => as_f32(other).map(|x| [x; 3])?,
    };
    out.iter().all(|x| x.is_finite()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_that_is_not_a_number_is_not_a_value() {
        // "NaN" and "inf" parse as f32, and a JSON number too big for one overflows.
        assert_eq!(as_f32(&serde_json::json!("NaN")), None);
        assert_eq!(as_f32(&serde_json::json!("inf")), None);
        assert_eq!(as_f32(&serde_json::json!("-inf")), None);
        assert_eq!(as_f32(&serde_json::json!(1e300)), None);
        assert_eq!(as_vec3(&serde_json::json!("NaN 0 0")), None);
        assert_eq!(as_vec3(&serde_json::json!("1 2 inf")), None);
        // What a wallpaper really writes still comes through.
        assert_eq!(as_f32(&serde_json::json!("1.5")), Some(1.5));
        assert_eq!(as_f32(&serde_json::json!(2)), Some(2.0));
        assert_eq!(as_f32(&serde_json::json!(true)), Some(1.0));
        assert_eq!(as_vec3(&serde_json::json!("1 2 3")), Some([1.0, 2.0, 3.0]));
        assert_eq!(as_vec3(&serde_json::json!("4")), Some([4.0; 3]));
        assert_eq!(as_vec3(&serde_json::json!("1 2")), Some([1.0, 2.0, 0.0]));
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

#[cfg(test)]
mod animation_tests {
    use super::*;

    #[test]
    fn keyframes_interpolate_and_hold() {
        let l: Live = serde_json::from_str(
            r#"{"value": "10 20 0", "animation": {"relative": true, "options": {"fps": 10, "length": 100, "mode": "single"},
                "c0": [{"frame": 0, "value": 0}, {"frame": 10, "value": 100}]}}"#,
        )
        .unwrap();
        let u = UserValues::new();
        let x = |t: f64| as_vec3(&l.animated(&u, t)).unwrap()[0];
        assert!((x(0.0) - 10.0).abs() < 1e-3);
        assert!((x(0.5) - 60.0).abs() < 1.0, "{}", x(0.5));
        assert!((x(5.0) - 110.0).abs() < 1e-3, "holds the last key");
        assert_eq!(as_vec3(&l.animated(&u, 0.5)).unwrap()[1], 20.0);
    }
}
