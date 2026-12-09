//! A GPU pipeline built from one of the engine's shaders (translated by `wallora-shaders`).

use crate::assets::Assets;
use crate::layers::Blend;
use serde_json::Value as Json;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use wallora_shaders::translate::{locations, REQUIRE_LIGHTING_V1};
use wallora_scene::VertexAttribute;
use wallora_shaders::uniforms::{blocks, Block};

/// Vertex layout we feed to every material: position, texture coordinates, colour.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub texcoord: [f32; 2],
    pub color: [f32; 4],
}

/// The layout of `Vertex`, the vertices of every quad and sprite.
pub const QUAD_LAYOUT: &[VertexAttribute] = &[VertexAttribute::Position, VertexAttribute::Uv, VertexAttribute::Color];

/// Uniform blocks larger than this are refused. The size comes from the shader: naga compiles
/// constant arrays of any size (a 90-byte shader measured a 1.6 GB span), the bind group layout
/// does not check it (`min_binding_size: None`), and the block's bytes are allocated for every
/// drawn frame. Real wallpapers measured at most 288 bytes over 484 corpus shader files, so
/// 64 KiB leaves a 200× margin while cutting every abusive span.
pub const MAX_UNIFORM_BLOCK: u32 = 1 << 16;

/// How triangles are rasterised: depth buffer (3D scenes) and face culling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Raster {
    /// The pass has a depth buffer (every pipeline of a 3D pass must say so).
    pub depth: bool,
    pub depth_test: bool,
    pub depth_write: bool,
    /// 0 none, 1 back faces, 2 front faces.
    pub cull: u8,
}

/// Format of the depth buffer of 3D passes.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Engine-written lighting code (`#require LightingV1`) for the scene's lights, as the engine
/// generates it: `directional` without distance falloff, then point lights and spot lights with
/// the engine's `ComputePBRLightShadow` distance falloff. The per-light `radius`/`exponent`
/// travel in the uniforms' `w` (point: `g_LPoint_Origin.w`/`g_LPoint_Color.w`; spot:
/// `g_LSpot_Param.xy`), the spot cone cookie's cosines in `g_LSpot_Origin.w` (inner) and
/// `g_LSpot_Direction.w` (outer), as genericimage3's own point/spot code shows.
pub fn lighting_v1(directional: usize, point: usize, spot: usize, shadow: usize) -> String {
    let mut s = String::new();
    if shadow > 0 && shadow <= directional {
        // The shadow-casting directional light reads its map (slot 7, a linear-depth R16Float the
        // 3D pass renders first) through a 3×3 PCF. `g_ShadowMatrix` maps world → map [0..1]³.
        s += "uniform sampler2D g_Texture7;\nuniform mat4 g_ShadowMatrix;\n";
    }
    if directional > 0 {
        s += &format!("uniform vec4 g_LDirectional_Color[{directional}];\nuniform vec4 g_LDirectional_Direction[{directional}];\n");
    }
    if point > 0 {
        s += &format!("uniform vec4 g_LPoint_Color[{point}];\nuniform vec4 g_LPoint_Origin[{point}];\n");
    }
    if spot > 0 {
        s += &format!(
            "uniform vec4 g_LSpot_Color[{spot}];\nuniform vec4 g_LSpot_Origin[{spot}];\nuniform vec4 g_LSpot_Direction[{spot}];\nuniform vec4 g_LSpot_Param[{spot}];\n"
        );
    }
    s += "vec3 PerformLighting_V1(vec3 worldPos, vec3 color, vec3 normal, vec3 viewVector, vec3 specularTint, vec3 ambient, float roughness, float metallic)\n{\n\tvec3 light = CAST3(0.0);\n";
    for i in 0..directional {
        let factor = if shadow > 0 && i + 1 == shadow {
            format!("\t{{ vec4 sc = g_ShadowMatrix * vec4(worldPos, 1.0); float sh = 0.0; for (int x = -1; x <= 1; x++) {{ for (int y = -1; y <= 1; y++) {{ sh += step(sc.z - 0.0015, texSample2D(g_Texture7, sc.xy + vec2(float(x), float(y)) * 0.0009765625).r); }} }} light += ComputePBRLightShadowInfinite(normal, g_LDirectional_Direction[{i}].xyz, viewVector, color, g_LDirectional_Color[{i}].rgb, specularTint, ambient, roughness, metallic, sh / 9.0); }}\n")
        } else {
            format!("\tlight += ComputePBRLightShadowInfinite(normal, g_LDirectional_Direction[{i}].xyz, viewVector, color, g_LDirectional_Color[{i}].rgb, specularTint, ambient, roughness, metallic, 1.0);\n")
        };
        s += &factor;
    }
    for i in 0..point {
        s += &format!("\tlight += ComputePBRLightShadow(normal, g_LPoint_Origin[{i}].xyz - worldPos, viewVector, color, g_LPoint_Color[{i}].rgb, g_LPoint_Origin[{i}].w, g_LPoint_Color[{i}].w, specularTint, ambient, roughness, metallic, 1.0);\n");
    }
    for i in 0..spot {
        s += &format!(
            "\t{{ vec3 delta = g_LSpot_Origin[{i}].xyz - worldPos; float cookie = smoothstep(g_LSpot_Direction[{i}].w, g_LSpot_Origin[{i}].w, -dot(normalize(delta), g_LSpot_Direction[{i}].xyz)); \
light += ComputePBRLightShadow(normal, delta, viewVector, color, g_LSpot_Color[{i}].rgb * cookie, g_LSpot_Param[{i}].x, g_LSpot_Param[{i}].y, specularTint, ambient, roughness, metallic, 1.0); }}\n"
        );
    }
    s += "\treturn light;\n}\n";
    s
}

pub struct Material {
    pub pipeline: wgpu::RenderPipeline,
    pub group0: wgpu::BindGroupLayout,
    pub group1: wgpu::BindGroupLayout,
    pub vertex_block: Option<Block>,
    pub fragment_block: Option<Block>,
    /// Texture slots used (`g_TextureN` → N).
    pub slots: Vec<u32>,
    /// Uniform annotations: default values and the material names that set them.
    pub uniforms: HashMap<String, Json>,
    /// The vertex shader places its quad with `g_ModelViewProjectionMatrix` (not raw `a_Position`).
    pub uses_mvp: bool,
}

/// Parses an annotation default or a material value: number, bool or "x y z" string.
pub fn floats(v: &Json) -> Option<Vec<f32>> {
    match v {
        Json::Number(n) => Some(vec![n.as_f64()? as f32]),
        Json::Bool(b) => Some(vec![*b as u8 as f32]),
        Json::String(s) => s.split_whitespace().map(|x| x.parse().ok()).collect(),
        _ => None,
    }
}

/// Where translated shaders are kept: `WALLORA_SHADER_CACHE` (a folder, or `0` for none), else
/// `$XDG_CACHE_HOME/wallora/shaders`.
fn shader_cache() -> Option<std::path::PathBuf> {
    match std::env::var_os("WALLORA_SHADER_CACHE") {
        Some(v) if v == "0" => None,
        Some(v) if !v.is_empty() => Some(v.into()),
        _ => std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
            .map(|base| base.join("wallora").join("shaders")),
    }
}

impl Material {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        assets: &Assets,
        shader: &str,
        combos: &BTreeMap<String, i64>,
        bound: &[u32],
        blend: Blend,
        format: wgpu::TextureFormat,
        layout: &[VertexAttribute],
        raster: Raster,
    ) -> Result<Self, String> {
        let t0 = std::time::Instant::now();
        // Combo names are matched without case, as the engine does: a material's
        // `"version": 2` switches on the shader's `#if VERSION` (colour and alpha of solid layers).
        let combos: &BTreeMap<String, i64> = &combos.iter().map(|(k, v)| (k.to_ascii_uppercase(), *v)).collect();
        let text = |p: String| assets.get(&p).map(|b| String::from_utf8_lossy(&b).into_owned());
        let vs = text(format!("shaders/{shader}.vert")).ok_or_else(|| format!("shaders/{shader}.vert missing"))?;
        let fs = text(format!("shaders/{shader}.frag")).ok_or_else(|| format!("shaders/{shader}.frag missing"))?;
        let include = |n: &str| {
            if n == "<require>LightingV1" {
                // 3D passes say how many lights of each kind the scene has.
                let count = |k: &str| combos.get(k).copied().unwrap_or(0).max(0) as usize;
                return Some(match combos.get("WALLORA_DIRECTIONAL").or(combos.get("WALLORA_POINT")).or(combos.get("WALLORA_SPOT")) {
                    Some(_) => lighting_v1(count("WALLORA_DIRECTIONAL"), count("WALLORA_POINT"), count("WALLORA_SPOT"), count("WALLORA_SHADOW")),
                    None => REQUIRE_LIGHTING_V1.to_string(),
                });
            }
            text(format!("shaders/{n}"))
        };
        let cache = shader_cache();
        let mut program = wallora_shaders::cache::compile_cached(&vs, &fs, &include, combos, cache.as_deref()).map_err(|e| format!("{shader}: {e}"))?;
        // A texture slot annotated with a combo (`{"combo":"MASK"}`) switches it on when a texture is bound.
        // Annotations are read from the raw text: older shaders declare the slot inside its own
        // `#if MASK == 1`, so the texture is not in `program.textures` until the combo is on.
        let mut with_textures = combos.clone();
        for (name, a) in &program.annotations.uniforms {
            if let Some(slot) = name.strip_prefix("g_Texture").and_then(|n| n.parse::<u32>().ok())
                && let Some(c) = a.get("combo").and_then(Json::as_str)
                && bound.contains(&slot)
                && !combos.contains_key(c)
            {
                with_textures.insert(c.to_string(), 1);
            }
        }
        if &with_textures != combos {
            program = wallora_shaders::cache::compile_cached(&vs, &fs, &include, &with_textures, cache.as_deref()).map_err(|e| format!("{shader}: {e}"))?;
        }

        // Debugging: WALLORA_DUMP_SHADER=effects/name prints the GLSL given to the GPU.
        if std::env::var("WALLORA_DUMP_SHADER").is_ok_and(|n| n == shader) {
            eprintln!("==== {shader}.vert\n{}\n==== {shader}.frag\n{}", program.vertex.glsl, program.fragment.glsl);
        }
        let t_translate = t0.elapsed();
        // Declared once in the uniform block; a second mention is a use in the code.
        let uses_mvp = program.vertex.glsl.matches("g_ModelViewProjectionMatrix").count() > 1;
        // Vertex inputs: where each attribute the shader reads sits in the vertex layout.
        let mut offsets = HashMap::new();
        let mut stride = 0u64;
        for &a in layout {
            offsets.entry(a).or_insert(stride);
            stride += a.floats() as u64 * 4;
        }
        let mut attrs = Vec::new();
        let mut loc = 0;
        for a in &program.attributes {
            let wanted = match a.name.as_str() {
                "a_Position" => VertexAttribute::Position,
                "a_TexCoord" => VertexAttribute::Uv,
                "a_TexCoord1" | "a_TexCoord2" => VertexAttribute::Uv2,
                "a_Color" => VertexAttribute::Color,
                "a_Normal" => VertexAttribute::Normal,
                "a_Tangent4" | "a_Tangent" => VertexAttribute::Tangent,
                other => return Err(format!("{shader}: vertex input {other} not provided yet")),
            };
            let Some(&offset) = offsets.get(&wanted) else {
                return Err(format!("{shader}: vertex input {} missing from the model", a.name));
            };
            let format = match wanted.floats() {
                2 => wgpu::VertexFormat::Float32x2,
                3 => wgpu::VertexFormat::Float32x3,
                _ => wgpu::VertexFormat::Float32x4,
            };
            attrs.push(wgpu::VertexAttribute { format, offset, shader_location: loc });
            loc += locations(a);
        }

        // Every block of a stage is size-gated, not only the first one the layout binds: a
        // second, huge block used to pass here and reach the driver's compiler.
        let vertex_blocks = blocks(&program.vertex.module);
        let fragment_blocks = blocks(&program.fragment.module);
        for b in vertex_blocks.iter().chain(fragment_blocks.iter()) {
            if b.size > MAX_UNIFORM_BLOCK {
                return Err(format!("{shader}: uniform block of {} bytes, over the {}-byte limit", b.size, MAX_UNIFORM_BLOCK));
            }
        }
        let vertex_block = vertex_blocks.into_iter().next();
        let fragment_block = fragment_blocks.into_iter().next();
        let mut e0 = Vec::new();
        for (b, vis) in [(&vertex_block, wgpu::ShaderStages::VERTEX), (&fragment_block, wgpu::ShaderStages::FRAGMENT)] {
            if let Some(b) = b {
                e0.push(wgpu::BindGroupLayoutEntry {
                    binding: b.binding,
                    visibility: vis,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                });
            }
        }
        let mut e1 = Vec::new();
        let mut slots = Vec::new();
        for t in &program.textures {
            let dim = match t.kind.as_str() {
                "sampler2D" => wgpu::TextureViewDimension::D2,
                other => return Err(format!("{shader}: texture type {other} not supported yet")),
            };
            let vis = wgpu::ShaderStages::VERTEX_FRAGMENT;
            e1.push(wgpu::BindGroupLayoutEntry {
                binding: t.slot * 2,
                visibility: vis,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: dim,
                    multisampled: false,
                },
                count: None,
            });
            e1.push(wgpu::BindGroupLayoutEntry {
                binding: t.slot * 2 + 1,
                visibility: vis,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
            slots.push(t.slot);
        }
        let group0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &e0 });
        let group1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &e1 });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&group0), Some(&group1)],
            immediate_size: 0,
        });
        let module = |m: naga::Module| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(shader),
                source: wgpu::ShaderSource::Naga(Cow::Owned(m)),
            })
        };
        // A pipeline the device refuses becomes an error for this layer, not a crash.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vm = module(program.vertex.module);
        let fm = module(program.fragment.module);
        let blend = match blend {
            Blend::Normal | Blend::Refract | Blend::RefractAdditive => None,
            Blend::Translucent => Some(wgpu::BlendState::ALPHA_BLENDING),
            Blend::Additive => Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(shader),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vm,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: stride.max(4),
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: match raster.cull {
                    1 => Some(wgpu::Face::Back),
                    2 => Some(wgpu::Face::Front),
                    _ => None,
                },
                ..Default::default()
            },
            depth_stencil: raster.depth.then(|| wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(raster.depth_write),
                depth_compare: Some(if raster.depth_test { wgpu::CompareFunction::LessEqual } else { wgpu::CompareFunction::Always }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &fm,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        if std::env::var_os("WALLORA_PROFILE").is_some() {
            eprintln!("material {shader}: translate {:.3} s, GPU compile {:.3} s", t_translate.as_secs_f32(), (t0.elapsed() - t_translate).as_secs_f32());
        }
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(format!("{shader}: {}", e.to_string().lines().rfind(|l| !l.trim().is_empty()).unwrap_or("")));
        }
        Ok(Self {
            pipeline,
            group0,
            group1,
            vertex_block,
            fragment_block,
            slots,
            uniforms: program.annotations.uniforms,
            uses_mvp,
        })
    }

    /// Fills a uniform block: annotation defaults, then material values (by their material name, or label),
    /// then engine values (by uniform name). Blocks are size-gated by `Material::new`
    /// (`MAX_UNIFORM_BLOCK`): the size comes from the shader and drives the allocation here.
    pub fn fill(&self, block: &Block, material: &BTreeMap<String, Json>, engine: &HashMap<String, Vec<f32>>) -> Vec<u8> {
        let mut buf = vec![0u8; block.size.max(16) as usize];
        for m in &block.members {
            let ann = self.uniforms.get(&m.name);
            if let Some(v) = ann.and_then(|a| a.get("default")).and_then(floats) {
                block.write(&mut buf, &m.name, &v);
            }
            // Older wallpapers key their values by the uniform's label (`ui_editor_properties_speed`)
            // instead of its material name.
            let by = |key: &str| ann.and_then(|a| a.get(key)).and_then(Json::as_str).and_then(|k| material.get(k));
            if let Some(v) = by("material").or_else(|| by("label")).and_then(floats) {
                block.write(&mut buf, &m.name, &v);
            }
            if let Some(v) = engine.get(m.name.as_str()) {
                block.write(&mut buf, &m.name, v);
            }
        }
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared GPU guard (`crate::gpu_or_skip`): without a device these
    /// tests return `None` only when the skip is asked for explicitly
    /// (`WALLORA_ALLOW_GPU_SKIP=1`, as `tools/check-all.sh` does — it then
    /// prints the skip as its own `GPU-tests` line). Without the flag a
    /// missing adapter is a failure, so a green run can never hide an
    /// untested renderer.
    fn gpu() -> Option<crate::Gpu> {
        crate::gpu_or_skip()
    }

    #[test]
    fn mvp_heuristic_observes_translated_real_shaders() {
        let Some(root) = crate::we_assets_or_skip("shaders") else { return };
        let vertex = std::fs::read_to_string(root.join("shaders/passthrough.vert")).unwrap();
        let active = vertex.lines().find(|line| line.contains("gl_Position") && line.contains("g_ModelViewProjectionMatrix")).unwrap();
        assert!(vertex.contains("#ifdef TRANSFORM"), "the test needs the real shader's inactive branch");
        let commented = vertex.replacen(active, &format!("gl_Position = vec4(a_Position, 1.0); // {active}"), 1);
        let included = vertex.replacen(active, "#include \"wallora-test-transform.h\"", 1);
        let Some(gpu) = gpu() else {
            return;
        };
        let check = |source: &str, transform: bool| {
            let assets = Assets::test_files(&[
                ("shaders/passthrough.vert", source),
                ("shaders/wallora-test-transform.h", active),
            ], Some(root.clone()));
            let combos = if transform { BTreeMap::from([("TRANSFORM".into(), 1)]) } else { BTreeMap::new() };
            Material::new(gpu.device(), &assets, "passthrough", &combos, &[0], Blend::Normal, wgpu::TextureFormat::Rgba8Unorm, QUAD_LAYOUT, Raster::default())
                .unwrap().uses_mvp
        };
        assert!(!check(&vertex, false), "a dead #ifdef must not count as a use");
        assert!(check(&vertex, true), "the corresponding enabled #ifdef must count");
        assert!(!check(&commented, true), "a comment containing the real source line must not count");
        assert!(check(&included, true), "the real source line in an active #include must count");
        assert!(!check(&included, false), "an #include inside a disabled branch must not count");
    }

    /// A hostile shader's constant array drives the uniform block's size: naga compiles arrays of
    /// any size (a 90-byte shader measured a 1.6 GB span) and those bytes are allocated for every
    /// drawn frame. The material must refuse the block before anything is created. Real
    /// wallpapers measured at most 288 bytes over 484 corpus shader files.
    /// The size gate looks at every uniform block of a stage, not only at the first one the
    /// layout binds: a second, huge block used to pass it and reach the driver's compiler.
    #[test]
    fn a_second_huge_uniform_block_is_refused_too() {
        let Some(gpu) = gpu() else {
            return;
        };
        let assets = Assets::test_files(&[
            ("shaders/hostile2.vert", "void main() { gl_Position = vec4(0.0); }"),
            ("shaders/hostile2.frag", "layout(std140, binding = 0) uniform U { float small[4]; } u;
layout(std140, binding = 1) uniform V { float junk[262144]; } v;
void main() { gl_FragColor = vec4(u.small[0] + v.junk[0]); }"),
        ], None);
        let Err(err) = Material::new(gpu.device(), &assets, "hostile2", &Default::default(), &[],
            Blend::Normal, wgpu::TextureFormat::Rgba8Unorm, &[], Raster::default()) else {
            panic!("the second hostile uniform block was accepted");
        };
        assert!(err.contains("uniform block"), "{err}");
    }

    #[test]
    fn a_huge_uniform_block_is_refused_before_any_buffer_is_created() {
        let Some(gpu) = gpu() else {
            return;
        };
        let assets = Assets::test_files(&[
            ("shaders/hostile.vert", "void main() { gl_Position = vec4(0.0); }"),
            // 262144 floats × 16 bytes of std140 stride: a 4 MiB block declared by a 90-byte shader.
            ("shaders/hostile.frag", "layout(std140, binding = 0) uniform U { float junk[262144]; } u;\nvoid main() { gl_FragColor = vec4(u.junk[0]); }"),
        ], None);
        let Err(err) = Material::new(gpu.device(), &assets, "hostile", &Default::default(), &[],
            Blend::Normal, wgpu::TextureFormat::Rgba8Unorm, &[], Raster::default()) else {
            panic!("the hostile uniform block was accepted");
        };
        assert!(err.contains("uniform block"), "{err}");
    }
}
