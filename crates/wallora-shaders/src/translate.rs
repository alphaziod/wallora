//! Rewrites preprocessed engine shaders into Vulkan GLSL 450 and checks them with naga.
//!
//! Resource layout of a translated program:
//! - set 0, binding 0: uniform block of the vertex stage; binding 1: of the fragment stage;
//! - set 1, bindings 2N / 2N+1: texture / sampler of `g_TextureN` (other names from slot 16 up);
//! - vertex attributes at locations in declaration order; varyings matched by name.

use crate::preprocess::{Annotations, Preprocessor};
use regex::Regex;
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Our definitions for the engine's helper words (the engine injects its own; none are in the files).
/// `HLSL` is defined: those branches flip the vertical axis for Direct3D's texture convention, which
/// is also wgpu's (row 0 at the top).
const PRELUDE: &str = r#"
#define HLSL 1
#define gl_InstanceID gl_InstanceIndex
#define gl_VertexID gl_VertexIndex
#define BONECOUNT 1
#define BLENDROWCOUNT 1
#define mul(a, b) ((a) * (b))
#define saturate(x) clamp((x), 0.0, 1.0)
#define frac fract
#define lerp mix
#define atan2 atan
#define ddx dFdx
#define ddy dFdy
#define rsqrt inversesqrt
#define fmod mod
#define CAST2(x) vec2(x)
#define CAST3(x) vec3(x)
#define CAST4(x) vec4(x)
#define CAST2X2(x) mat2(x)
#define CAST3X3(x) mat3(x)
#define CAST4X4(x) mat4(x)
#define CASTF(x) float(x)
#define CASTI(x) int(x)
#define CASTU(x) uint(x)
#define texSample2D(t, uv) texture(sampler2D(t, t##_wls), uv)
#define texSample2DLod(t, uv, l) textureLod(sampler2D(t, t##_wls), uv, l)
#define texSample3D(t, uv) texture(sampler3D(t, t##_wls), uv)
#define texSample2DCompare(t, uv, r) texture(sampler2DShadow(t, t##_wls), vec3(uv, r))
#define texLoad2D(t, p, l) texelFetch(sampler2D(t, t##_wls), p, l)
#define texSample2DBackBuffer(t, uv) texture(sampler2D(t, t##_wls), uv)
#define DECLARE_SAMPLER2D_PARAMETER(t) texture2D t, sampler t##_wls
#define MAKE_SAMPLER2D_ARGUMENT(t) t, t##_wls
#define DECLARE_SAMPLER2D_COMPARE_PARAMETER(t) texture2D t, samplerShadow t##_wls
#define MAKE_SAMPLER2D_COMPARE_ARGUMENT(t) t, t##_wls
"#;

/// HLSL lets `pow`, `max`, `min` mix scalars and vectors; GLSL does not. Calls are renamed to these overloads.
fn helpers() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| {
        let mut h = String::new();
        for (f, scalars) in [("pow", &["float"][..]), ("max", &["float", "int", "uint"]), ("min", &["float", "int", "uint"])] {
            for &sc in scalars {
                let v = match sc { "float" => "vec", "int" => "ivec", _ => "uvec" };
                h += &format!("{sc} wl_{f}({sc} a, {sc} b) {{ return {f}(a, b); }}\n");
                for n in 2..=4 {
                    let t = format!("{v}{n}");
                    h += &format!("{t} wl_{f}({t} a, {t} b) {{ return {f}(a, b); }}\n");
                    h += &format!("{t} wl_{f}({t} a, {sc} b) {{ return {f}(a, {t}(b)); }}\n");
                    h += &format!("{t} wl_{f}({sc} a, {t} b) {{ return {f}({t}(a), b); }}\n");
                }
            }
        }
        h
    })
}

/// Lighting function the engine injects for `#require LightingV1`. Our own, simplified: ambient only
/// for now (scene lights are not implemented yet).
pub const REQUIRE_LIGHTING_V1: &str = r#"
vec3 PerformLighting_V1(vec3 worldPos, vec3 albedo, vec3 normal, vec3 viewVector, vec3 specularTint, vec3 f0, float roughness, float metallic)
{
    return albedo;
}
"#;

/// GLSL 450 reserved words that the engine's shaders use as plain names.
const RESERVED: [&str; 8] = ["sample", "input", "output", "filter", "buffer", "shared", "common", "partition"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub ty: String,
    pub name: String,
    /// Array size as written (after macro expansion), if any.
    pub array: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Texture {
    pub slot: u32,
    pub name: String,
    /// `sampler2D`, `sampler3D`, `sampler2DComparison`, …
    pub kind: String,
}

pub struct StageOutput {
    pub glsl: String,
    pub module: naga::Module,
    pub info: naga::valid::ModuleInfo,
    pub uniforms: Vec<Declaration>,
}

pub struct Program {
    pub vertex: StageOutput,
    pub fragment: StageOutput,
    /// Vertex inputs by location.
    pub attributes: Vec<Declaration>,
    pub textures: Vec<Texture>,
    pub annotations: Annotations,
    /// Macro values used for this variant.
    pub defines: BTreeMap<String, String>,
}

fn decl_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^[ \t]*(uniform|attribute|varying)\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+(\w+)\s*(?:\[([^\]]*)\])?\s*;")
            .unwrap()
    })
}

fn word_re(w: &str) -> Regex {
    Regex::new(&format!(r"\b{w}\b")).unwrap()
}

/// Default combo values declared with `// [COMBO]` lines.
pub fn combo_defaults(sources: &[&str]) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for src in sources {
        for line in src.lines() {
            let Some(json) = line.trim().strip_prefix("//").map(str::trim).and_then(|c| c.strip_prefix("[COMBO]")) else {
                continue;
            };
            if let Ok(v) = serde_json::from_str::<Json>(json.trim())
                && let Some(name) = v.get("combo").and_then(Json::as_str)
            {
                out.insert(name.to_string(), v.get("default").and_then(Json::as_i64).unwrap_or(0));
            }
        }
    }
    out
}

struct Parsed {
    body: String,
    uniforms: Vec<Declaration>,
    samplers: Vec<Declaration>,
    attributes: Vec<Declaration>,
    varyings: Vec<Declaration>,
}

fn parse(text: &str) -> Parsed {
    let mut p = Parsed { body: String::new(), uniforms: vec![], samplers: vec![], attributes: vec![], varyings: vec![] };
    let mut seen = BTreeSet::new();
    p.body = decl_re()
        .replace_all(text, |c: &regex::Captures| {
            let d = Declaration { ty: c[2].to_string(), name: c[3].to_string(), array: c.get(4).map(|m| m.as_str().trim().to_string()) };
            if seen.insert((c[1].to_string(), d.name.clone())) {
                match &c[1] {
                    "uniform" if d.ty.starts_with("sampler") => p.samplers.push(d),
                    "uniform" => p.uniforms.push(d),
                    "attribute" => p.attributes.push(d),
                    _ => p.varyings.push(d),
                }
            }
            String::new()
        })
        .into_owned();
    p
}

fn texture_slot(name: &str, extra: &mut u32, assigned: &mut BTreeMap<String, u32>) -> u32 {
    if let Some(&s) = assigned.get(name) {
        return s;
    }
    let s = name
        .strip_prefix("g_Texture")
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|&n| n < 16)
        .unwrap_or_else(|| {
            *extra += 1;
            15 + *extra
        });
    assigned.insert(name.to_string(), s);
    s
}

fn array(d: &Declaration) -> String {
    d.array.as_ref().map(|a| format!("[{a}]")).unwrap_or_default()
}

/// Number of interface locations taken by a declaration.
pub fn locations(d: &Declaration) -> u32 {
    let per = match d.ty.as_str() {
        "mat2" | "mat2x2" | "mat2x3" | "mat2x4" => 2,
        "mat3" | "mat3x3" | "mat3x2" | "mat3x4" => 3,
        "mat4" | "mat4x4" | "mat4x2" | "mat4x3" => 4,
        _ => 1,
    };
    per * d.array.as_ref().and_then(|a| a.trim().parse::<u32>().ok()).unwrap_or(1)
}

fn is_integer(ty: &str) -> bool {
    matches!(ty, "int" | "uint" | "bool") || ty.starts_with("ivec") || ty.starts_with("uvec")
}

fn emit(stage: Stage, p: &Parsed, textures: &[Texture], varyings: &BTreeMap<String, (u32, Declaration)>) -> String {
    let mut h = String::from("#version 450\n");
    if !p.uniforms.is_empty() {
        let binding = if stage == Stage::Vertex { 0 } else { 1 };
        h += &format!("layout(set = 0, binding = {binding}, std140) uniform WlUniforms{binding} {{\n");
        for u in &p.uniforms {
            h += &format!("    {} {}{};\n", u.ty, u.name, array(u));
        }
        h += "};\n";
    }
    for s in &p.samplers {
        let Some(t) = textures.iter().find(|t| t.name == s.name) else { continue };
        let (tex, smp) = match s.ty.as_str() {
            "sampler3D" => ("texture3D", "sampler"),
            "samplerCube" => ("textureCube", "sampler"),
            "sampler2DComparison" | "sampler2DShadow" => ("texture2D", "samplerShadow"),
            _ => ("texture2D", "sampler"),
        };
        h += &format!(
            "layout(set = 1, binding = {}) uniform {tex} {};\nlayout(set = 1, binding = {}) uniform {smp} {}_wls;\n",
            t.slot * 2,
            s.name,
            t.slot * 2 + 1,
            s.name
        );
    }
    if stage == Stage::Vertex {
        let mut loc = 0;
        for a in &p.attributes {
            h += &format!("layout(location = {loc}) in {} {}{};\n", a.ty, a.name, array(a));
            loc += locations(a);
        }
    }
    let dir = if stage == Stage::Vertex { "out" } else { "in" };
    // The vertex stage declares every varying, even those only the fragment stage reads (left at 0,
    // as the original renderer tolerates).
    let list: Vec<&Declaration> =
        if stage == Stage::Vertex { varyings.values().map(|(_, d)| d).collect() } else { p.varyings.iter().collect() };
    for v in list {
        let (loc, _) = &varyings[&v.name];
        let flat = if is_integer(&v.ty) { "flat " } else { "" };
        h += &format!("layout(location = {loc}) {flat}{dir} {} {}{};\n", v.ty, v.name, array(v));
    }
    h += helpers();
    let mut body = p.body.clone();
    if stage == Stage::Fragment {
        h += "layout(location = 0) out vec4 wl_FragColor;\n";
        body = word_re("gl_FragColor").replace_all(&body, "wl_FragColor").into_owned();
    }
    h + &body
}

fn check(stage: Stage, glsl: &str) -> Result<(naga::Module, naga::valid::ModuleInfo), String> {
    let st = match stage {
        Stage::Vertex => naga::ShaderStage::Vertex,
        Stage::Fragment => naga::ShaderStage::Fragment,
    };
    let module = naga::front::glsl::Frontend::default()
        .parse(&naga::front::glsl::Options::from(st), glsl)
        .map_err(|e| e.emit_to_string(glsl))?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .map_err(|e| format!("{:?}", e.into_inner()))?;
    Ok((module, info))
}

/// Translates and checks a vertex + fragment pair. `include` resolves `#include` names;
/// `combos` overrides the `// [COMBO]` defaults (other macros used in `#if` count as 0).
pub fn compile(
    vertex: &str,
    fragment: &str,
    include: &dyn Fn(&str) -> Option<String>,
    combos: &BTreeMap<String, i64>,
) -> Result<Program, String> {
    let mut defines: BTreeMap<String, String> =
        combo_defaults(&[vertex, fragment]).into_iter().map(|(k, v)| (k, v.to_string())).collect();
    defines.extend(combos.iter().map(|(k, v)| (k.clone(), v.to_string())));

    let mut annotations = Annotations::default();
    let mut run = |src: &str| -> Result<String, String> {
        let mut pp = Preprocessor::new(include);
        pp.define_all(PRELUDE)?;
        for (k, v) in &defines {
            pp.define(k, v);
        }
        let out = pp.run(src)?;
        annotations.uniforms.extend(pp.annotations.uniforms);
        annotations.combos.extend(pp.annotations.combos);
        Ok(out)
    };
    let fix = |text: String| {
        // Built-in inputs re-declared by the engine's sources (`in uint gl_InstanceID;`) are implicit in GLSL 450.
        let mut t = Regex::new(r"(?m)^[ \t]*(?:in|varying)\s+\w+\s+gl_\w+\s*;").unwrap().replace_all(&text, "").into_owned();
        for w in RESERVED {
            t = word_re(w).replace_all(&t, format!("wl_{w}")).into_owned();
        }
        for f in ["pow", "max", "min"] {
            t = Regex::new(&format!(r"\b{f}\s*\(")).unwrap().replace_all(&t, format!("wl_{f}(")).into_owned();
        }
        t
    };
    let pv = parse(&fix(run(vertex).map_err(|e| format!("vertex: {e}"))?));
    let pf = parse(&fix(run(fragment).map_err(|e| format!("fragment: {e}"))?));

    let (mut extra, mut assigned) = (0, BTreeMap::new());
    let mut textures: Vec<Texture> = Vec::new();
    for s in pv.samplers.iter().chain(&pf.samplers) {
        if !textures.iter().any(|t| t.name == s.name) {
            let slot = texture_slot(&s.name, &mut extra, &mut assigned);
            textures.push(Texture { slot, name: s.name.clone(), kind: s.ty.clone() });
        }
    }
    let names: BTreeSet<&String> = pv.varyings.iter().chain(&pf.varyings).map(|v| &v.name).collect();
    let mut varyings: BTreeMap<String, (u32, Declaration)> = BTreeMap::new();
    let mut loc = 0;
    for n in names {
        let d = pv.varyings.iter().chain(&pf.varyings).find(|v| &v.name == n).unwrap();
        varyings.insert(n.clone(), (loc, d.clone()));
        loc += locations(d);
    }

    let vs = emit(Stage::Vertex, &pv, &textures, &varyings);
    let fs = emit(Stage::Fragment, &pf, &textures, &varyings);
    let (vm, vi) = check(Stage::Vertex, &vs).map_err(|e| format!("vertex: {e}"))?;
    let (fm, fi) = check(Stage::Fragment, &fs).map_err(|e| format!("fragment: {e}"))?;
    Ok(Program {
        vertex: StageOutput { glsl: vs, module: vm, info: vi, uniforms: pv.uniforms },
        fragment: StageOutput { glsl: fs, module: fm, info: fi, uniforms: pf.uniforms },
        attributes: pv.attributes,
        textures,
        annotations,
        defines,
    })
}
