//! Rewrites preprocessed engine shaders into Vulkan GLSL 450 and checks them with naga.
//!
//! Resource layout of a translated program:
//! - set 0, binding 0: uniform block of the vertex stage; binding 1: of the fragment stage;
//! - set 1, bindings 2N / 2N+1: texture / sampler of `g_TextureN` (other names from slot 16 up);
//! - vertex attributes at locations in declaration order; varyings matched by name.

use crate::preprocess::{Annotations, Preprocessor};
use regex::Regex;
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet, HashSet};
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
#define float2 vec2
#define float3 vec3
#define float4 vec4
#define float2x2 mat2
#define float3x3 mat3
#define float4x4 mat4
#define int2 ivec2
#define int3 ivec3
#define int4 ivec4
#define uint2 uvec2
#define uint3 uvec3
#define uint4 uvec4
#define bool2 bvec2
#define bool3 bvec3
#define bool4 bvec4
#define CAST2(x) vec2(x)
#define CAST3(x) vec3(x)
#define CAST4(x) vec4(x)
#define CAST2X2(x) mat2(x)
#define CAST3X3(x) mat3(x)
#define CAST4X4(x) mat4(x)
#define CASTF(x) float(x)
#define CASTI(x) int(x)
#define CASTU(x) uint(x)
#define texSample2D(t, uv) texture(sampler2D(t, t##_wls), wl_tr2(uv))
#define texSample2DLod(t, uv, l) textureLod(sampler2D(t, t##_wls), wl_tr2(uv), l)
#define texSample3D(t, uv) texture(sampler3D(t, t##_wls), uv)
#define texSample2DCompare(t, uv, r) texture(sampler2DShadow(t, t##_wls), vec3(uv, r))
#define texLoad2D(t, p, l) texelFetch(sampler2D(t, t##_wls), p, l)
#define texSample2DBackBuffer(t, uv) texture(sampler2D(t, t##_wls), wl_tr2(uv))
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
        // HLSL truncates (or splats a scalar) on assignment; `wl_trN` does the same (used on retry, see `compile`).
        let names = ["float", "vec2", "vec3", "vec4"];
        for (n, to) in names.iter().enumerate() {
            let tr = format!("wl_tr{}", n + 1);
            for (k, from) in names.iter().enumerate() {
                let body = if k == n {
                    "v".to_string()
                } else if k == 0 {
                    format!("{to}(v)")
                } else if n == 0 {
                    "v.x".to_string()
                } else if k > n {
                    format!("v.{}", &"xyzw"[..n + 1])
                } else {
                    continue;
                };
                h += &format!("{to} {tr}({from} v) {{ return {body}; }}\n");
            }
            h += &format!("{to} {tr}(int v) {{ return {to}(float(v)); }}\n");
        }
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
        // HLSL's lerp mixes sizes: vectors are truncated to the smallest one, scalars repeated.
        let ty = |k: usize| if k == 1 { "float".to_string() } else { format!("vec{k}") };
        for x in 1..=4 {
            for y in 1..=4 {
                for t in 1..=4 {
                    let k = [x, y, t].into_iter().filter(|&n| n > 1).min().unwrap_or(1);
                    let (r, (tx, ty_, tt)) = (ty(k), (ty(x), ty(y), ty(t)));
                    h += &format!("{r} wl_mix({tx} a, {ty_} b, {tt} t) {{ return mix(wl_tr{k}(a), wl_tr{k}(b), wl_tr{k}(t)); }}\n");
                }
            }
        }
        // HLSL defines clamp(x, a, b) as min(max(x, a), b), also when a > b (`clamp(0, 0.15, depth)`);
        // GLSL / SPIR-V leave that case undefined.
        for sc in ["float", "int", "uint"] {
            let v = match sc { "float" => "vec", "int" => "ivec", _ => "uvec" };
            h += &format!("{sc} wl_clamp({sc} x, {sc} a, {sc} b) {{ return min(max(x, a), b); }}\n");
            for n in 2..=4 {
                let t = format!("{v}{n}");
                h += &format!("{t} wl_clamp({t} x, {t} a, {t} b) {{ return min(max(x, a), b); }}\n");
                h += &format!("{t} wl_clamp({t} x, {sc} a, {sc} b) {{ return min(max(x, {t}(a)), {t}(b)); }}\n");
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Declaration {
    pub ty: String,
    pub name: String,
    /// Array size as written (after macro expansion), if any.
    pub array: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Texture {
    pub slot: u32,
    pub name: String,
    /// `sampler2D`, `sampler3D`, `sampler2DComparison`, …
    pub kind: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct StageOutput {
    pub glsl: String,
    pub module: naga::Module,
    pub info: naga::valid::ModuleInfo,
    pub uniforms: Vec<Declaration>,
}

#[derive(serde::Serialize, serde::Deserialize)]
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
        rx(r"(?m)^[ \t]*(uniform|attribute|varying)\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+(\w+)\s*(?:\[([^\]]*)\])?\s*;")
    })
}

fn word_re(w: &str) -> Regex {
    rx(&format!(r"\b{w}\b"))
}

/// A compiled regular expression, built once per pattern and kept: the translator runs the
/// same patterns over every shader, and compiling them each time cost most of its time.
fn rx(pattern: &str) -> Regex {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Regex>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = cache.get(pattern) {
        return r.clone();
    }
    let r = Regex::new(pattern).expect("valid pattern");
    cache.insert(pattern.to_string(), r.clone());
    r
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
    let written = |name: &str| rx(&format!(r"\b{}\b(\.\w+|\[[^\]]*\])?\s*([-+*/]?=[^=]|\+\+|--)", regex::escape(name))).is_match(&p.body);
    // HLSL lets a stage write to its inputs; GLSL does not: such inputs get a private copy
    // (vertex attributes `a_TexCoord *= f;`, pixel-stage varyings).
    let mut copies = Vec::new();
    if stage == Stage::Vertex {
        let mut loc = 0;
        for a in &p.attributes {
            if written(&a.name) && array(a).is_empty() {
                h += &format!("layout(location = {loc}) in {} wl_in_{};\n{} {};\n", a.ty, a.name, a.ty, a.name);
                copies.push(a.name.clone());
            } else {
                h += &format!("layout(location = {loc}) in {} {}{};\n", a.ty, a.name, array(a));
            }
            loc += locations(a);
        }
    }
    let dir = if stage == Stage::Vertex { "out" } else { "in" };
    // The vertex stage declares every varying, even those only the fragment stage reads (left at 0,
    // as the original renderer tolerates).
    let list: Vec<&Declaration> =
        if stage == Stage::Vertex { varyings.values().map(|(_, d)| d).collect() } else { p.varyings.iter().collect() };
    // Inputs read with another size than the vertex stage writes (`vec3 v_TexCoord` from a `vec2`):
    // Direct3D tolerates it. The input takes the written type; a private copy of the read type gets
    // the value, padded with 0 or truncated.
    let mut resized: Vec<String> = Vec::new();
    for v in list {
        let (loc, sent) = &varyings[&v.name];
        let flat = if is_integer(&v.ty) { "flat " } else { "" };
        if stage == Stage::Fragment
            && sent.ty != v.ty
            && array(v).is_empty()
            && array(sent).is_empty()
            && let (Some(to), Some(from)) = (vector_size(&v.ty), vector_size(&sent.ty))
        {
            {
                h += &format!("layout(location = {loc}) {flat}in {} wl_in_{};\n{} {};\n", sent.ty, v.name, v.ty, v.name);
                let value = if to < from {
                    format!("wl_tr{to}(wl_in_{})", v.name)
                } else {
                    let zeros = ", 0.0".repeat(to - from);
                    if to == 1 { format!("wl_in_{}", v.name) } else { format!("{}(wl_in_{}{zeros})", v.ty, v.name) }
                };
                resized.push(format!("{} = {value}; ", v.name));
                continue;
            }
        }
        if stage == Stage::Fragment && written(&v.name) && array(v).is_empty() {
            h += &format!("layout(location = {loc}) {flat}{dir} {} wl_in_{};\n{} {};\n", v.ty, v.name, v.ty, v.name);
            copies.push(v.name.clone());
        } else {
            h += &format!("layout(location = {loc}) {flat}{dir} {} {}{};\n", v.ty, v.name, array(v));
        }
    }
    h += helpers();
    let mut body = p.body.clone();
    if !copies.is_empty() || !resized.is_empty() {
        let init: String = copies.iter().map(|n| format!("{n} = wl_in_{n}; ")).chain(resized).collect();
        body = rx(r"\bvoid\s+main\s*\(\s*(void)?\s*\)\s*\{").replace(&body, |c: &regex::Captures| format!("{}{init}", &c[0])).into_owned();
    }
    if stage == Stage::Fragment {
        h += "layout(location = 0) out vec4 wl_FragColor;\n";
        body = word_re("gl_FragColor").replace_all(&body, "wl_FragColor").into_owned();
    }
    h + &body
}

/// Components of `float` / `vecN` (None for other types).
fn vector_size(ty: &str) -> Option<usize> {
    match ty {
        "float" => Some(1),
        "vec2" => Some(2),
        "vec3" => Some(3),
        "vec4" => Some(4),
        _ => None,
    }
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

/// A whole uniform array passed to a function (`f(g_AudioSpectrum16Left)`) has the uniform block's
/// 16-byte stride, which matches no parameter type: pass a copy built element by element instead.
pub fn copy_uniform_arrays(text: &str) -> String {
    let decl = rx(r"(?m)^\s*uniform\s+(float|int|vec[234])\s+([A-Za-z_]\w*)\s*\[\s*(\d+)\s*\]");
    let arrays: Vec<(String, String, usize)> =
        decl.captures_iter(text).filter_map(|c| Some((c[1].to_string(), c[2].to_string(), c[3].parse().ok()?))).collect();
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("uniform") {
            out.push_str(line);
            continue;
        }
        let mut l = line.to_string();
        for (ty, name, n) in &arrays {
            let re = word_re(name);
            let mut res = String::new();
            let mut last = 0;
            for m in re.find_iter(&l) {
                if l[m.end()..].trim_start().starts_with('[') {
                    continue;
                }
                let items: Vec<String> = (0..*n).map(|i| format!("{name}[{i}]")).collect();
                res.push_str(&l[last..m.start()]);
                res.push_str(&format!("{ty}[{n}]({})", items.join(", ")));
                last = m.end();
            }
            res.push_str(&l[last..]);
            l = res;
        }
        out.push_str(&l);
    }
    out
}

/// HLSL truncates a wider vector passed to a narrower parameter (`rotateVec2(v_TexCoord /* vec4 */, r)`);
/// GLSL refuses it. For every function of the source taking `vec2`/`vec3` parameters, adds overloads
/// taking wider vectors that truncate and forward.
pub fn widen_overloads(text: &str) -> String {
    let def = rx(r"(?m)^[ \t]*(void|float|int|uint|bool|vec[234]|ivec[234]|mat[234])\s+([A-Za-z_]\w*)\s*\(([^()]*)\)\s*\{",);
    let mut existing: HashSet<(String, Vec<String>)> = HashSet::new();
    let mut found = Vec::new();
    for c in def.captures_iter(text) {
        let name = c[2].to_string();
        if matches!(name.as_str(), "if" | "for" | "while" | "switch" | "return" | "main") || name.starts_with("wl_") {
            continue;
        }
        let params: Vec<String> = c[3].split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && p != "void").collect();
        let parsed: Option<Vec<(String, String)>> = params
            .iter()
            .map(|p| {
                let words: Vec<&str> = p.split_whitespace().filter(|w| !matches!(*w, "in" | "const" | "highp" | "mediump" | "lowp")).collect();
                if p.contains('[') || words.iter().any(|w| matches!(*w, "out" | "inout")) || words.len() != 2 {
                    return None;
                }
                Some((words[0].to_string(), words[1].to_string()))
            })
            .collect();
        let Some(parsed) = parsed else { continue };
        existing.insert((name.clone(), parsed.iter().map(|p| p.0.clone()).collect()));
        let end = body_end(text, c.get(0).unwrap().end());
        found.push((end, c[1].to_string(), name, parsed));
    }
    let mut inserts: Vec<(usize, String)> = Vec::new();
    for (end, ret, name, params) in found {
        let options: Vec<Vec<&str>> = params
            .iter()
            .map(|(ty, _)| match ty.as_str() {
                "vec2" => vec!["vec2", "vec3", "vec4"],
                "vec3" => vec!["vec3", "vec4"],
                t => vec![t],
            })
            .collect();
        if options.iter().all(|o| o.len() == 1) {
            continue;
        }
        let mut combos: Vec<Vec<&str>> = vec![vec![]];
        for o in &options {
            combos = combos.into_iter().flat_map(|c| o.iter().map(move |t| [c.clone(), vec![*t]].concat())).collect();
        }
        let mut code = String::new();
        for combo in combos.into_iter().take(27) {
            let types: Vec<String> = combo.iter().map(|t| t.to_string()).collect();
            if !existing.insert((name.clone(), types.clone())) {
                continue;
            }
            let decl: Vec<String> = types.iter().enumerate().map(|(i, t)| format!("{t} wl_a{i}")).collect();
            let args: Vec<String> = params
                .iter()
                .zip(&types)
                .enumerate()
                .map(|(i, ((orig, _), t))| match (orig.as_str(), t.as_str()) {
                    (o, t) if o == t => format!("wl_a{i}"),
                    ("vec2", _) => format!("wl_a{i}.xy"),
                    _ => format!("wl_a{i}.xyz"),
                })
                .collect();
            let call = format!("{name}({})", args.join(", "));
            let body = if ret == "void" { format!("{call};") } else { format!("return {call};") };
            code.push_str(&format!("\n{ret} {name}({}) {{ {body} }}", decl.join(", ")));
        }
        if !code.is_empty() {
            inserts.push((end, code));
        }
    }
    let mut out = text.to_string();
    inserts.sort_by_key(|i| std::cmp::Reverse(i.0));
    for (at, code) in inserts {
        out.insert_str(at, &code);
    }
    out
}

/// Position just after the `}` closing the block whose `{` ends at `open_end`.
fn body_end(text: &str, open_end: usize) -> usize {
    let mut depth = 1;
    for (i, c) in text[open_end..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return open_end + i + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// Translates and checks a vertex + fragment pair. `include` resolves `#include` names;
/// `combos` overrides the `// [COMBO]` defaults (other macros used in `#if` count as 0).
pub fn compile(
    vertex: &str,
    fragment: &str,
    include: &dyn Fn(&str) -> Option<String>,
    combos: &BTreeMap<String, i64>,
) -> Result<Program, String> {
    match compile_with(vertex, fragment, include, combos, false, false) {
        // A store of a wider vector (HLSL truncates): retry with explicit truncation.
        Err(e) if e.contains("InvalidStoreTypes") || e.contains("InvalidBinaryOperandTypes") || e.contains("InvalidReturnType") || e.contains("InvalidAccess") => compile_with(vertex, fragment, include, combos, true, false).map_err(|e2| format!("{e} (retried with truncation: {e2})")),
        // lerp of mixed sizes (`mix(v4, v3, t)`): retry with the HLSL overloads, then also truncating.
        Err(e) if e.contains("Unknown function 'mix'") => compile_with(vertex, fragment, include, combos, false, true)
            .or_else(|e2| compile_with(vertex, fragment, include, combos, true, true).map_err(|e3| format!("{e2}; then truncating: {e3}")))
            .map_err(|e2| format!("{e} (retried with HLSL lerp: {e2})")),
        r => r,
    }
}

/// HLSL takes integers as conditions: a combo expanded to a literal (`INVERT ? 1 - m : m` → `0 ? …`,
/// `if (0)`) becomes a comparison with 0.
pub fn int_conditions(text: &str) -> String {
    let t = rx(r"([=(,:?]\s*)(\d+)(\s*\?)").replace_all(text, "$1($2 != 0)$3").into_owned();
    rx(r"\b(if|while)(\s*\(\s*)(\d+)(\s*\))").replace_all(&t, "$1$2$3 != 0$4").into_owned()
}

/// HLSL takes floats as conditions (`vec4 c = outside ? a : b;`, `if (mask)` for a `float`):
/// becomes a comparison with 0.
pub fn float_conditions(text: &str) -> String {
    let floats = float_names(text);
    let t = rx(r"([=(,:?&|!]\s*)([A-Za-z_]\w*)(\s*\?)")
        .replace_all(text, |c: &regex::Captures| {
            if floats.contains(&c[2]) { format!("{}({} != 0.0){}", &c[1], &c[2], &c[3]) } else { c[0].to_string() }
        })
        .into_owned();
    rx(r"\b(if|while)(\s*\(\s*)(!?)\s*([A-Za-z_]\w*)(\s*\))")
        .replace_all(&t, |c: &regex::Captures| {
            if !floats.contains(&c[4]) {
                return c[0].to_string();
            }
            let op = if c[3].is_empty() { "!=" } else { "==" };
            format!("{}{}{} {op} 0.0{}", &c[1], &c[2], &c[4], &c[5])
        })
        .into_owned()
}

/// Names declared `float` and with no other type anywhere in the text.
fn float_names(text: &str) -> HashSet<String> {
    let mut floats = HashSet::new();
    for c in rx(r"\bfloat\s+([A-Za-z_]\w*)\s*[=;,)]").captures_iter(text) {
        floats.insert(c[1].to_string());
    }
    for c in rx(r"\b(?:vec[234]|int|uint|bool|mat[234]|ivec[234]|uvec[234]|bvec[234])\s+([A-Za-z_]\w*)\s*[=;,)\[]").captures_iter(text) {
        floats.remove(&c[1]);
    }
    floats
}

/// HLSL lets a `const` take a value known only at run time (`const float FEATHER = u_Feather * 0.5;`);
/// GLSL wants a constant expression. Inside a function the `const` is dropped; at file scope the
/// declaration goes and the name is replaced by its parenthesised value below it.
pub fn runtime_consts(text: &str) -> String {
    let uniforms: HashSet<String> =
        rx(r"(?m)^\s*uniform\s+\w+\s+([A-Za-z_]\w*)").captures_iter(text).map(|c| c[1].to_string()).collect();
    if uniforms.is_empty() {
        return text.to_string();
    }
    let runtime = |e: &str| rx(r"[A-Za-z_]\w*").find_iter(e).any(|w| uniforms.contains(w.as_str()));
    let decl = rx(r"\bconst\s+(\w+)\s+([A-Za-z_]\w*)\s*=\s*([^;]+);");
    let mut out = String::with_capacity(text.len());
    let mut globals: Vec<(String, String)> = Vec::new();
    let mut last = 0;
    for c in decl.captures_iter(text) {
        let m = c.get(0).unwrap();
        if !runtime(&c[3]) {
            continue;
        }
        let depth = text[..m.start()].matches('{').count() as i64 - text[..m.start()].matches('}').count() as i64;
        out.push_str(&text[last..m.start()]);
        if depth == 0 {
            globals.push((c[2].to_string(), format!("({})", c[3].trim())));
        } else {
            out.push_str(m.as_str()["const".len()..].trim_start());
        }
        last = m.end();
    }
    out.push_str(&text[last..]);
    for (name, value) in globals {
        out = word_re(&name).replace_all(&out, value.as_str()).into_owned();
    }
    out
}

/// Statements after a `return` in the same block (`return blend(…); return mix(A, B, o);` left by
/// the engine's `#if` chains) are unreachable; naga refuses the expressions it never visits. They go,
/// unless the block holds `case` labels or the `return` belongs to a braceless `if`/`else`.
pub fn dead_after_return(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in rx(r"\breturn\b[^;{}]*;").find_iter(text) {
        if m.start() < last {
            continue;
        }
        let before = text[..m.start()].trim_end();
        if !(before.is_empty() || before.ends_with([';', '{', '}'])) {
            continue;
        }
        let close = body_end(text, m.end()) - 1;
        let dead = &text[m.end()..close.max(m.end())];
        if dead.trim().is_empty() || dead.trim_start().starts_with("else") || rx(r"\b(case|default)\b").is_match(dead) {
            continue;
        }
        out.push_str(&text[last..m.end()]);
        out.push('\n');
        last = close;
    }
    out.push_str(&text[last..]);
    out
}

/// Wraps initialisers and assignments of `float`/`vecN` locals in `wl_trN(…)` (HLSL truncation).
/// HLSL converts floats to int implicitly: `for (int i = f; i < g; …)` with float bounds.
pub fn int_loops(text: &str) -> String {
    rx(r"for\s*\(\s*int\s+([A-Za-z_]\w*)\s*=\s*([^;]+);\s*([A-Za-z_]\w*)\s*(<=|>=|<|>|!=)\s*([^;]+);")
        .replace_all(text, |c: &regex::Captures| {
            if c[1] != c[3] {
                return c[0].to_string();
            }
            format!("for (int {} = int({}); {} {} int({});", &c[1], c[2].trim(), &c[3], &c[4], c[5].trim())
        })
        .into_owned()
}

/// HLSL uses comparisons as numbers (`depth *= (depth < limit) * 6.0;`): a parenthesised
/// comparison next to `*`, `/`, `+` or `-` becomes `float(…)`. Calls (`max(a < b)`) are left.
pub fn bool_arithmetic(text: &str) -> String {
    let cmp = r"\(([^()?:&|]*?[^<>=!](?:<=|>=|==|!=|<|>)[^=][^()?:&|]*?)\)";
    let after = rx(&format!(r"(^|[^\w\s]|[^\w]\s+){cmp}(\s*[*/+-])"));
    let t = after.replace_all(text, |c: &regex::Captures| format!("{}float({}){}", &c[1], &c[2], &c[3])).into_owned();
    let before = rx(&format!(r"([*/+-]\s*){cmp}"));
    let t = before.replace_all(&t, |c: &regex::Captures| format!("{}float({})", &c[1], &c[2])).into_owned();
    // A bare comparison as the value of a compound assignment (`x += a - b < 0.0;`,
    // `bar *= x > 0.0 && y < 1.0;`): HLSL adds it as 0 or 1.
    rx(r"([*/+-]=\s*)([^;?{}]*?(?:[^<>=!]<[^<=]|[^<>-]>[^>=]|<=|>=|==|!=|&&|\|\|)[^;?{}]*);")
        .replace_all(&t, |c: &regex::Captures| {
            // Shifts, and spans that leave their parentheses (`i += 2) x = a < b;` after a `for`), stay.
            let open = c[2].matches('(').count() as i64 - c[2].matches(')').count() as i64;
            // Only a comparison outside any parentheses (`float(a < b) * 6.0` is already a number).
            let mut depth = 0;
            let top: String = c[2].chars().map(|ch| {
                match ch {
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth -= 1,
                    _ => {}
                }
                if depth == 0 { ch } else { ' ' }
            }).collect();
            let compares = ["<", ">", "==", "!=", "&&", "||"].iter().any(|op| top.contains(op));
            if c[2].contains("<<") || c[2].contains(">>") || open != 0 || !compares { c[0].to_string() } else { format!("{}float({});", &c[1], c[2].trim()) }
        })
        .into_owned()
}

/// HLSL truncates the wider side of an operation between vectors of different sizes
/// (`v_TexCoord - CAST2(u_offset)` with a `vec3 v_TexCoord`); GLSL refuses it. A named `vecN`
/// next to a `vecM(…)` constructor (M < N) becomes `wl_trM(name)`.
pub fn narrow_mixed(text: &str) -> String {
    let mut sizes = std::collections::HashMap::new();
    for c in rx(r"\bvec([234])\s+([A-Za-z_]\w*)").captures_iter(text) {
        let n: usize = c[1].parse().unwrap();
        // A name declared with two sizes is ambiguous: left alone.
        sizes.entry(c[2].to_string()).and_modify(|v: &mut usize| if *v != n { *v = 0 }).or_insert(n);
    }
    for c in rx(r"\b(?:float|int|uint|bool|mat[234])\s+([A-Za-z_]\w*)").captures_iter(text) {
        sizes.insert(c[1].to_string(), 0);
    }
    let wider = |name: &str, m: &str| sizes.get(name).is_some_and(|&n| n > m.parse::<usize>().unwrap());
    let t = rx(r"(^|[^\w.])([A-Za-z_]\w*)(\s*[-+*/]\s*)vec([234])\(")
        .replace_all(text, |c: &regex::Captures| {
            if wider(&c[2], &c[4]) { format!("{}wl_tr{}({}){}vec{}(", &c[1], &c[4], &c[2], &c[3], &c[4]) } else { c[0].to_string() }
        })
        .into_owned();
    let t = rx(r"vec([234])\(([^()]*)\)(\s*[-+*/]\s*)([A-Za-z_]\w*)([^\w.\[(]|$)")
        .replace_all(&t, |c: &regex::Captures| {
            if wider(&c[4], &c[1]) { format!("vec{}({}){}wl_tr{}({}){}", &c[1], &c[2], &c[3], &c[1], &c[4], &c[5]) } else { c[0].to_string() }
        })
        .into_owned();
    // Same next to a 2- or 3-component swizzle (`offset4 * v_Mask.zw`, `v.rgb * c4`).
    let t = rx(r"(^|[^\w.])([A-Za-z_]\w*)(\s*[-+*/]\s*)([A-Za-z_]\w*\.)([xyzw]{2,3}|[rgba]{2,3})\b")
        .replace_all(&t, |c: &regex::Captures| {
            let k = c[5].len().to_string();
            if wider(&c[2], &k) { format!("{}wl_tr{k}({}){}{}{}", &c[1], &c[2], &c[3], &c[4], &c[5]) } else { c[0].to_string() }
        })
        .into_owned();
    rx(r"(\b[A-Za-z_]\w*\.)([xyzw]{2,3}|[rgba]{2,3})(\s*[-+*/]\s*)([A-Za-z_]\w*)([^\w.\[(]|$)")
        .replace_all(&t, |c: &regex::Captures| {
            let k = c[2].len().to_string();
            if wider(&c[4], &k) { format!("{}{}{}wl_tr{k}({}){}", &c[1], &c[2], &c[3], &c[4], &c[5]) } else { c[0].to_string() }
        })
        .into_owned()
}

/// `spectrum[i / 4][i % 4]` on a uniform `float` array: in HLSL each element fills a 16-byte
/// register, the second index picks a component of it and components 1–3 are padding (0).
/// Becomes `spectrum[int(i / 4)]` when the component is 0, else 0; `%` on floats is `mod`.
pub fn scalar_component_index(text: &str) -> String {
    let decl = rx(r"(?m)^\s*uniform\s+float\s+([A-Za-z_]\w*)\s*\[\s*\d+\s*\]");
    let names: Vec<String> = decl.captures_iter(text).map(|c| c[1].to_string()).collect();
    let mut t = text.to_string();
    for name in names {
        let re = rx(&format!(r"\b{name}\s*\[([^\[\]]+)\]\s*\[([^\[\]]+)\]"));
        t = re
            .replace_all(&t, |c: &regex::Captures| {
                let comp = match c[2].split_once('%') {
                    Some((a, b)) => format!("mod(float({}), float({}))", a.trim(), b.trim()),
                    None => format!("float({})", c[2].trim()),
                };
                format!("({name}[int({})] * float(int({comp}) == 0))", c[1].trim())
            })
            .into_owned();
    }
    t
}

/// HLSL indexes arrays with floats (`left[i]` for a float `i`); GLSL wants an integer.
pub fn float_indices(text: &str) -> String {
    let mut floats = std::collections::HashSet::new();
    for c in rx(r"\bfloat\s+([A-Za-z_]\w*)\s*[=;,)]").captures_iter(text) {
        floats.insert(c[1].to_string());
    }
    for c in rx(r"\b(?:vec[234]|int|uint|bool|mat[234])\s+([A-Za-z_]\w*)\s*[=;,)\[]").captures_iter(text) {
        floats.remove(&c[1]);
    }
    rx(r"\[\s*([A-Za-z_]\w*)\s*\]")
        .replace_all(text, |c: &regex::Captures| if floats.contains(&c[1]) { format!("[int({})]", &c[1]) } else { c[0].to_string() })
        .into_owned()
}

/// In an expression stored into a `vecN`, HLSL truncates wider vector operands
/// (`vec2 da = v4 * s2 * 0.001`, `vec2 uv = (v4 * 2.0 - c2) / s2`). Wraps the bare names of
/// wider vectors found outside any call or index in `wl_trN(…)`; grouping parentheses do not
/// count, but names inside calls are left (`dot(a4, b4)` must see all of them).
fn narrow_operands(expr: &str, n: usize, types: &std::collections::HashMap<String, usize>) -> String {
    let name = rx(r"[A-Za-z_]\w*");
    let mut out = String::with_capacity(expr.len());
    let (mut depth, mut last) = (0i32, 0usize);
    // Per open bracket: whether it is a call or an index (counts) or a grouping parenthesis (does not).
    let mut opened: Vec<bool> = Vec::new();
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' => {
                let before = expr[..i].trim_end();
                let call = bytes[i] == b'[' || before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
                opened.push(call);
                if call {
                    depth += 1;
                }
            }
            b')' | b']'
                if opened.pop().unwrap_or(true) => {
                    depth -= 1;
                }
            _ => {}
        }
        if depth == 0 && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'.')) {
            let m = name.find(&expr[i..]).unwrap();
            let end = i + m.end();
            let next = expr[end..].trim_start().chars().next();
            if types.get(m.as_str()).is_some_and(|&k| k > n) && next != Some('.') && next != Some('(') && next != Some('[') {
                out.push_str(&expr[last..i]);
                out.push_str(&format!("wl_tr{n}({})", m.as_str()));
                last = end;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&expr[last..]);
    out
}

/// Swizzles on scalars (`l.xxx` for a float `l`), valid in HLSL and recent GLSL but not in naga.
pub fn scalar_swizzles(text: &str) -> String {
    let mut floats = std::collections::HashSet::new();
    for c in rx(r"\bfloat\s+([A-Za-z_]\w*)\s*[=;,)]").captures_iter(text) {
        floats.insert(c[1].to_string());
    }
    // Names also declared with another type are ambiguous: leave them.
    for c in rx(r"\b(?:vec[234]|int|uint|bool|mat[234])\s+([A-Za-z_]\w*)\s*[=;,)\[]").captures_iter(text) {
        floats.remove(&c[1]);
    }
    rx(r"\b([A-Za-z_]\w*)\.([xr]{1,4})\b")
        .replace_all(text, |c: &regex::Captures| {
            if !floats.contains(&c[1]) || c[2].chars().any(|ch| ch != c[2].chars().next().unwrap()) {
                return c[0].to_string();
            }
            match c[2].len() {
                1 => c[1].to_string(),
                n => format!("vec{n}({})", &c[1]),
            }
        })
        .into_owned()
}

/// HLSL truncates the value returned by a `float`/`vecN` function (`vec3 f() { vec4 c; return c; }`):
/// `return name;` of a local declared wider is wrapped. Other returns are left alone (wrapping every
/// one upsets naga in the engine's `ApplyBlending`).
pub fn truncate_returns(text: &str) -> String {
    let def = rx(r"\b(float|vec[234])\s+[A-Za-z_]\w*\s*\([^()]*\)\s*\{");
    let ret = rx(r"\breturn\s+([A-Za-z_]\w*|-?\d+)\s*;");
    let local = rx(r"\b(float|vec[234])\s+([A-Za-z_]\w*)\s*[=;,]");
    let size = |ty: &str| if ty == "float" { 1 } else { ty[3..].parse().unwrap_or(1) };
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in def.find_iter(text) {
        if m.start() < last {
            continue;
        }
        let k: usize = size(text[m.start()..].split_whitespace().next().unwrap_or("float"));
        let end = body_end(text, m.end());
        let body = &text[m.end()..end];
        let locals: std::collections::HashMap<String, usize> = local.captures_iter(body).map(|c| (c[2].to_string(), size(&c[1]))).collect();
        out.push_str(&text[last..m.end()]);
        let ty = text[m.start()..].split_whitespace().next().unwrap_or("float");
        out.push_str(&ret.replace_all(body, |c: &regex::Captures| match locals.get(&c[1]) {
            Some(&n) if n > k => format!("return wl_tr{k}({});", &c[1]),
            // An integer literal (`return 0;` in a `float` function).
            _ if c[1].starts_with(|ch: char| ch == '-' || ch.is_ascii_digit()) => format!("return {ty}({});", &c[1]),
            _ => c[0].to_string(),
        }));
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

pub fn truncate_stores(text: &str) -> String {
    let text = &truncate_returns(text);
    let n = |ty: &str| match ty {
        "float" => 1,
        t => t[3..].parse::<usize>().unwrap_or(1),
    };
    // Constants keep their initialiser: a call is not a constant expression.
    let decl = rx(r"(\bconst\s+)?\b(float|vec[234])(\s+[A-Za-z_]\w*\s*)=([^;{}]+);");
    let declared = rx(r"\b(float|vec[234])\s+([A-Za-z_]\w*)\s*[=;,)]");
    let mut types = std::collections::HashMap::new();
    for c in declared.captures_iter(text) {
        types.insert(c[2].to_string(), n(&c[1]));
    }
    let top_comma = |e: &str| {
        let mut depth = 0i32;
        e.chars().any(|c| {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                ',' if depth == 0 => return true,
                _ => {}
            }
            false
        })
    };
    let t = decl
        .replace_all(text, |c: &regex::Captures| {
            if c.get(1).is_some() || top_comma(&c[4]) {
                return c[0].to_string();
            }
            let k = n(&c[2]);
            format!("{}{}= wl_tr{}({});", &c[2], &c[3], k, narrow_operands(c[4].trim(), k, &types))
        })
        .into_owned();
    // The size of an assigned name is the one of its nearest declaration above: a `vec4 col` in one
    // function and a `vec3 col` in another are two variables.
    let decls: Vec<(usize, String, usize)> = declared.captures_iter(&t).map(|c| (c.get(0).map_or(0, |m| m.start()), c[2].to_string(), n(&c[1]))).collect();
    let size_at = |name: &str, at: usize| decls.iter().rev().find(|(p, d, _)| *p < at && d == name).map(|(_, _, k)| *k);
    let t = rx(r"(?m)^(\s*)([A-Za-z_]\w*)(\s*)=([^=][^;]*);")
        .replace_all(&t, |c: &regex::Captures| match size_at(&c[2], c.get(0).map_or(0, |m| m.start())) {
            Some(k) if !top_comma(&c[4]) => format!("{}{}{}= wl_tr{}({});", &c[1], &c[2], &c[3], k, c[4].trim()),
            _ => c[0].to_string(),
        })
        .into_owned();
    // Stores into a swizzle (`albedo.rgb = greyscale(albedo.rgb);` with a `float` result).
    let t = rx(r"(?m)^(\s*[A-Za-z_]\w*\.)([xyzw]{1,4}|[rgba]{1,4})(\s*)=([^=][^;]*);")
        .replace_all(&t, |c: &regex::Captures| {
            if top_comma(&c[4]) {
                return c[0].to_string();
            }
            format!("{}{}{}= wl_tr{}({});", &c[1], &c[2], &c[3], c[2].len(), c[4].trim())
        })
        .into_owned();
    // HLSL converts to integers on store (`uint f = frequency % 64;`, `int b = step(x, y);`).
    let t = rx(r"\b(int|uint)(\s+[A-Za-z_]\w*\s*)=([^;{}]+);")
        .replace_all(&t, |c: &regex::Captures| {
            if top_comma(&c[3]) {
                return c[0].to_string();
            }
            format!("{}{}= {}({});", &c[1], &c[2], &c[1], c[3].trim())
        })
        .into_owned();
    // Booleans used as numbers (`x *= isLeft;`).
    let bools: std::collections::HashSet<String> =
        rx(r"\bbool\s+([A-Za-z_]\w*)\s*[=;,)]").captures_iter(&t).map(|c| c[1].to_string()).collect();
    let t = rx(r"([*+-]=\s*)([A-Za-z_]\w*)\s*;")
        .replace_all(&t, |c: &regex::Captures| if bools.contains(&c[2]) { format!("{}float({});", &c[1], &c[2]) } else { c[0].to_string() })
        .into_owned();
    // Compound assignments to integers with a float operand (`int b; b *= 1.0 - x;`): HLSL computes
    // in float and converts back.
    let ints: std::collections::HashMap<String, String> = rx(r"\b(int|uint)\s+([A-Za-z_]\w*)\s*[=;,)]")
        .captures_iter(&t)
        .map(|c| (c[2].to_string(), c[1].to_string()))
        .collect();
    // Statement starts are checked by hand: a `(^|;)` prefix would be taken by the match before
    // (`a *= x; b *= y;` on one line).
    rx(r"\b([A-Za-z_]\w*)\s*([*+/-])=\s*([^;]+);")
        .replace_all(&t, |c: &regex::Captures| {
            let start = c.get(0).map_or(0, |m| m.start());
            let before = t[..start].trim_end_matches([' ', '\t']);
            let statement = before.is_empty() || before.ends_with(['\n', ';', '{', '}']);
            match ints.get(&c[1]) {
                Some(ty) if statement => format!("{} = {}(float({}) {} ({}));", &c[1], ty, &c[1], &c[2], c[3].trim()),
                _ => c[0].to_string(),
            }
        })
        .into_owned()
}

fn compile_with(
    vertex: &str,
    fragment: &str,
    include: &dyn Fn(&str) -> Option<String>,
    combos: &BTreeMap<String, i64>,
    truncate: bool,
    hlsl_mix: bool,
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
        let mut t = rx(r"(?m)^[ \t]*(?:in|varying)\s+\w+\s+gl_\w+\s*;").replace_all(&text, "").into_owned();
        // The engine builds tangent space from rows, then multiplies the local normal
        // on the left. GLSL's mat3 constructor takes columns. Transpose only this basis,
        // never the model/view matrices (already transposed at upload).
        if t.contains("tangentSpace") {
            t = rx(r"\bmat3\s+tangentSpace\s*=\s*mat3\s*\(\s*v_Tangent\s*,\s*v_Bitangent\s*,\s*(v_(?:World)?Normal(?:\.xyz)?)\s*\)")
                .replace_all(&t, "mat3 tangentSpace = transpose(mat3(v_Tangent, v_Bitangent, $1))").into_owned();
        }
        for w in RESERVED {
            t = word_re(w).replace_all(&t, format!("wl_{w}")).into_owned();
        }
        for f in ["pow", "max", "min", "clamp"] {
            t = rx(&format!(r"\b{f}\s*\(")).replace_all(&t, format!("wl_{f}(")).into_owned();
        }
        // lerp with mixed sizes: only when the plain call was refused (see `compile`).
        if hlsl_mix {
            t = rx(r"\bmix\s*\(").replace_all(&t, "wl_mix(").into_owned();
        }
        // Array parameters `float x[16]` (HLSL/GLSL) → `float[16] x`, the form naga's frontend reads.
        let t = rx(r"\b(float|int|uint|vec[234])\s+([A-Za-z_]\w*)\s*\[\s*(\w+)\s*\]\s*([,)])")
            .replace_all(&t, "$1[$3] $2$4")
            .into_owned();
        let t = copy_uniform_arrays(&t);
        let t = int_loops(&t);
        let t = scalar_swizzles(&t);
        let t = scalar_component_index(&t);
        let t = float_indices(&t);
        let t = widen_overloads(&t);
        let t = bool_arithmetic(&t);
        let t = narrow_mixed(&t);
        let t = int_conditions(&t);
        let t = float_conditions(&t);
        let t = runtime_consts(&t);
        let t = dead_after_return(&t);
        if truncate { truncate_stores(&t) } else { t }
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
    // Debugging: WALLORA_SHADER_DEBUG=1 prints every translated pair, also those naga refuses.
    if std::env::var_os("WALLORA_SHADER_DEBUG").is_some() {
        eprintln!("==== vertex (truncate={truncate}, hlsl_mix={hlsl_mix})\n{vs}\n==== fragment\n{fs}");
    }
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

#[cfg(test)]
mod tests {
    #[test]
    fn comparisons_as_numbers() {
        assert_eq!(super::bool_arithmetic("depth *= (depth < blurPreciseLimit) * 6.0;"), "depth *= float(depth < blurPreciseLimit) * 6.0;");
        assert_eq!(super::bool_arithmetic("x = 2.0 * (a >= b);"), "x = 2.0 * float(a >= b);");
        assert_eq!(super::bool_arithmetic("if (a < b) x = 1.0;"), "if (a < b) x = 1.0;");
        assert_eq!(super::bool_arithmetic("y = max(a < b, c) * 2.0;"), "y = max(a < b, c) * 2.0;");
        assert_eq!(super::narrow_mixed("varying vec3 v_T; float s = length(abs(v_T - vec2(u)));"), "varying vec3 v_T; float s = length(abs(wl_tr2(v_T) - vec2(u)));");
        assert_eq!(super::narrow_mixed("vec4 c; vec2 d = vec2(1.0) * c;"), "vec4 c; vec2 d = vec2(1.0) * wl_tr2(c);");
        assert_eq!(super::narrow_mixed("vec2 a; vec2 b = a - vec2(1.0);"), "vec2 a; vec2 b = a - vec2(1.0);");
        assert_eq!(super::narrow_mixed("vec4 c; float x = c.x * vec2(1.0).y;"), "vec4 c; float x = c.x * vec2(1.0).y;");
        assert_eq!(super::bool_arithmetic("for (int i = -k; i <= k; i++) { o.y = float(i) * s; }"), "for (int i = -k; i <= k; i++) { o.y = float(i) * s; }");
        assert_eq!(super::bool_arithmetic("x.x += e - s < 0.0;"), "x.x += float(e - s < 0.0);");
        assert_eq!(super::bool_arithmetic("b *= x > 0.0 && y < 1.0;"), "b *= float(x > 0.0 && y < 1.0);");
        assert_eq!(super::bool_arithmetic("for (i = 0; i < n; i += 2) x = a < b;"), "for (i = 0; i < n; i += 2) x = a < b;");
        assert_eq!(
            super::scalar_component_index("uniform float a[64];\nx = a[i / 4][i % 4];"),
            "uniform float a[64];\nx = (a[int(i / 4)] * float(int(mod(float(i), float(4))) == 0));"
        );
        assert_eq!(
            super::truncate_returns("vec3 f(vec2 u) { vec4 c = vec4(0.); vec3 d; if (u.x > 0.) { return c; } return d; }"),
            "vec3 f(vec2 u) { vec4 c = vec4(0.); vec3 d; if (u.x > 0.) { return wl_tr3(c); } return d; }"
        );
        assert_eq!(super::int_conditions("m = 0 ? 1 - m : m; if (1) x = 2;"), "m = (0 != 0) ? 1 - m : m; if (1 != 0) x = 2;");
    }

    #[test]
    fn lot5_rules() {
        // frame_builder: a float as condition.
        assert_eq!(
            super::float_conditions("float o = 1.0; vec4 f = o ? a : b; if (o) x = 1.0; if (!o) x = 0.0;"),
            "float o = 1.0; vec4 f = (o != 0.0) ? a : b; if (o != 0.0) x = 1.0; if (o == 0.0) x = 0.0;"
        );
        assert_eq!(super::float_conditions("bool o; vec4 f = o ? a : b;"), "bool o; vec4 f = o ? a : b;");
        // phantomtransitionfx: const with a run-time value.
        assert_eq!(
            super::runtime_consts("uniform float u_F;\nconst float F = u_F * 0.5;\nvoid main() { const float k = u_F; x = F + k; }"),
            "uniform float u_F;\n\nvoid main() { float k = u_F; x = (u_F * 0.5) + k; }"
        );
        assert_eq!(super::runtime_consts("uniform float u;\nconst float F = 2.0;"), "uniform float u;\nconst float F = 2.0;");
        // periodic_shake: integer literal returned by a float function.
        assert_eq!(super::truncate_returns("float f(float t) { if (t > 0.) { return 1.0; } else { return 0; } }"), "float f(float t) { if (t > 0.) { return 1.0; } else { return float(0); } }");
        // psyhue: a wider vector next to a swizzle.
        assert_eq!(super::narrow_mixed("vec4 o; vec4 m; float k = t(o * m.zw + m.xy);"), "vec4 o; vec4 m; float k = t(wl_tr2(o) * m.zw + m.xy);");
        assert_eq!(super::narrow_mixed("vec4 c; vec3 d = v.rgb * c;"), "vec4 c; vec3 d = v.rgb * wl_tr3(c);");
        // color_grading: a float stored into a swizzle; Simple_Audio_Bars: two int compound stores on one line.
        assert_eq!(super::truncate_stores("vec4 a;\n  a.rgb = g(a.rgb);"), "vec4 a;\n  a.rgb = wl_tr3(g(a.rgb));");
        assert_eq!(
            super::truncate_stores("bool l; bool r; int a; int b;\n a *= l; b *= r;"),
            "bool l; bool r; int a; int b;\n a = int(float(a) * (float(l))); b = int(float(b) * (float(r)));"
        );
        // old_film: unreachable code after a return.
        assert_eq!(super::dead_after_return("vec3 f() {\n return a;\n return mix(a, b, c);\n}"), "vec3 f() {\n return a;\n}");
        assert_eq!(super::dead_after_return("void g() { if (x) return; y = 1; }"), "void g() { if (x) return; y = 1; }");
        assert_eq!(super::dead_after_return("void g() { switch (k) { case 0: return; case 1: y = 1; } }"), "void g() { switch (k) { case 0: return; case 1: y = 1; } }");
    }
}
