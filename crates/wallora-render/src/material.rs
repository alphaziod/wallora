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
                return Some(REQUIRE_LIGHTING_V1.to_string());
            }
            text(format!("shaders/{n}"))
        };
        let mut program = wallora_shaders::compile(&vs, &fs, &include, combos).map_err(|e| format!("{shader}: {e}"))?;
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
            program = wallora_shaders::compile(&vs, &fs, &include, &with_textures).map_err(|e| format!("{shader}: {e}"))?;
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

        let vertex_block = blocks(&program.vertex.module).into_iter().next();
        let fragment_block = blocks(&program.fragment.module).into_iter().next();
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
            primitive: Default::default(),
            depth_stencil: None,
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
    /// then engine values (by uniform name).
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

    #[test]
    fn mvp_heuristic_observes_translated_real_shaders() {
        let assets = std::env::var_os("WALLORA_ASSETS").map(std::path::PathBuf::from)
            .or_else(|| Some(std::env::home_dir()?.join(".local/share/wallora/assets")));
        let Some(root) = assets.filter(|path| path.join("shaders").is_dir()) else {
            eprintln!("skipping shader MVP test: Wallpaper Engine assets are unavailable");
            return;
        };
        let vertex = std::fs::read_to_string(root.join("shaders/passthrough.vert")).unwrap();
        let active = vertex.lines().find(|line| line.contains("gl_Position") && line.contains("g_ModelViewProjectionMatrix")).unwrap();
        assert!(vertex.contains("#ifdef TRANSFORM"), "the test needs the real shader's inactive branch");
        let commented = vertex.replacen(active, &format!("gl_Position = vec4(a_Position, 1.0); // {active}"), 1);
        let included = vertex.replacen(active, "#include \"wallora-test-transform.h\"", 1);
        let Ok(gpu) = crate::Gpu::new() else {
            eprintln!("skipping shader MVP test: no wgpu adapter");
            return;
        };
        let check = |source: &str, transform: bool| {
            let assets = Assets::test_files(&[
                ("shaders/passthrough.vert", source),
                ("shaders/wallora-test-transform.h", active),
            ], Some(root.clone()));
            let combos = if transform { BTreeMap::from([("TRANSFORM".into(), 1)]) } else { BTreeMap::new() };
            Material::new(gpu.device(), &assets, "passthrough", &combos, &[0], Blend::Normal, wgpu::TextureFormat::Rgba8Unorm, QUAD_LAYOUT)
                .unwrap().uses_mvp
        };
        assert!(!check(&vertex, false), "a dead #ifdef must not count as a use");
        assert!(check(&vertex, true), "the corresponding enabled #ifdef must count");
        assert!(!check(&commented, true), "a comment containing the real source line must not count");
        assert!(check(&included, true), "the real source line in an active #include must count");
        assert!(!check(&included, false), "an #include inside a disabled branch must not count");
    }
}
