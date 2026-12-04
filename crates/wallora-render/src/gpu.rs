//! Offscreen GPU drawing of `Layers` into an RGBA8 image (no window, no display server needed).

use crate::assets::Assets;
use crate::layers::{Blend, Layers};
use crate::material::{Material, Vertex as MatVertex};
use std::collections::HashMap;
use wgpu::util::DeviceExt;

/// What a render did: draws done with the engine's own shaders, draws that fell back to our simple
/// shader, and why.
#[derive(Debug, Default)]
pub struct Report {
    pub material_draws: usize,
    pub fallback_draws: usize,
    pub errors: Vec<String>,
}

const SHADER: &str = r#"
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) col: vec4<f32> };
@vertex fn vs(@location(0) p: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) c: vec4<f32>) -> VOut {
    var o: VOut; o.pos = vec4<f32>(p, 0.0, 1.0); o.uv = uv; o.col = c; return o;
}
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> { return textureSample(t, s, i.uv) * i.col; }
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub adapter_name: String,
    pub max_texture: u32,
}

impl Gpu {
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("wallora"),
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        Ok(Self { device, queue, adapter_name: adapter.get_info().name, max_texture: limits.max_texture_dimension_2d })
    }

    /// Draws the layers at `width`×`height` and returns tightly packed RGBA8 pixels (top row first).
    /// With `assets`, each layer is drawn with its material's own shader when it translates.
    pub fn render(&self, layers: &Layers, width: u32, height: u32, assets: Option<&Assets>) -> (Vec<u8>, Report) {
        let mut report = Report::default();
        let d = &self.device;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let target = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());

        let bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = |blend: Option<wgpu::BlendState>| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                    })],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipelines = [
            pipeline(None),
            pipeline(Some(wgpu::BlendState::ALPHA_BLENDING)),
            pipeline(Some(wgpu::BlendState { color: add, alpha: wgpu::BlendComponent::OVER })),
        ];

        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let upload = |w: u32, h: u32, rgba: &[u8]| {
            d.create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &rgba[..(w * h * 4) as usize],
            )
            .create_view(&Default::default())
        };
        let views: Vec<wgpu::TextureView> = layers.images.iter().map(|img| upload(img.width, img.height, &img.rgba)).collect();
        let white = upload(1, 1, &[255; 4]);
        let groups: Vec<wgpu::BindGroup> = views
            .iter()
            .map(|v| {
                d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(v) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                    ],
                })
            })
            .collect();

        // Draws with the engine's shaders (translated).
        let mut materials: HashMap<String, Result<Material, String>> = HashMap::new();
        let mut mat_draws: HashMap<usize, (String, wgpu::BindGroup, wgpu::BindGroup, wgpu::Buffer)> = HashMap::new();
        if let Some(assets) = assets {
            let (sw, sh) = (layers.width as f32, layers.height as f32);
            for (i, q) in layers.quads.iter().enumerate() {
                let key = format!("{}|{:?}|{:?}", q.shader, q.combos, q.blend);
                let m = materials
                    .entry(key.clone())
                    .or_insert_with(|| Material::new(d, assets, &q.shader, &q.combos, q.blend, format));
                let m = match m {
                    Ok(m) => m,
                    Err(e) => {
                        if !report.errors.contains(e) {
                            report.errors.push(e.clone());
                        }
                        continue;
                    }
                };
                // Model (column-major) and orthographic projection of the scene rectangle.
                let [a, b, c, dd, tx, ty] = q.transform;
                let model = [a, b, 0.0, 0.0, c, dd, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, tx, ty, 0.0, 1.0];
                let proj = [2.0 / sw, 0.0, 0.0, 0.0, 0.0, 2.0 / sh, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, -1.0, 0.0, 1.0];
                let mvp = mat_mul(&proj, &model);
                let img = &layers.images[q.image];
                let mut engine: HashMap<&str, Vec<f32>> = HashMap::new();
                // The shaders compute `mul(v, M)` = v * M: matrices are sent transposed (row-major order).
                engine.insert("g_ModelViewProjectionMatrix", transpose(&mvp).to_vec());
                engine.insert("g_ModelMatrix", transpose(&model).to_vec());
                engine.insert("g_ViewProjectionMatrix", transpose(&proj).to_vec());
                engine.insert("g_Color4", q.color.to_vec());
                engine.insert("g_Color", q.color[..3].to_vec());
                engine.insert("g_Alpha", vec![q.color[3]]);
                engine.insert(
                    "g_Texture0Resolution",
                    vec![img.width as f32, img.height as f32, img.width as f32 * img.uv[2], img.height as f32 * img.uv[3]],
                );
                engine.insert("g_Screen", vec![sw, sh, sw / sh]);
                engine.insert("g_Time", vec![0.0]);
                engine.insert("g_EyePosition", vec![sw / 2.0, sh / 2.0, 1.0]);
                let mut e0 = Vec::new();
                let mut bufs = Vec::new();
                for b in [&m.vertex_block, &m.fragment_block].into_iter().flatten() {
                    let data = m.fill(b, &q.constants, &engine);
                    bufs.push((b.binding, d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: &data,
                        usage: wgpu::BufferUsages::UNIFORM,
                    })));
                }
                for (binding, buf) in &bufs {
                    e0.push(wgpu::BindGroupEntry { binding: *binding, resource: buf.as_entire_binding() });
                }
                let g0 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &m.group0, entries: &e0 });
                let mut e1 = Vec::new();
                for &slot in &m.slots {
                    let view = if slot == 0 {
                        &views[q.image]
                    } else {
                        q.textures.iter().find(|(s, _)| *s == slot).map(|(_, i)| &views[*i]).unwrap_or(&white)
                    };
                    e1.push(wgpu::BindGroupEntry { binding: slot * 2, resource: wgpu::BindingResource::TextureView(view) });
                    e1.push(wgpu::BindGroupEntry { binding: slot * 2 + 1, resource: wgpu::BindingResource::Sampler(&sampler) });
                }
                let g1 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &m.group1, entries: &e1 });
                let (hw, hh) = (q.size[0] / 2.0, q.size[1] / 2.0);
                let [u0, v0, u1, v1] = q.uv;
                let corner = |x: f32, y: f32, u: f32, v: f32| MatVertex { position: [x, y, 0.0], texcoord: [u, v], color: [1.0; 4] };
                let quad = [
                    corner(-hw, -hh, u0, v1),
                    corner(hw, -hh, u1, v1),
                    corner(hw, hh, u1, v0),
                    corner(-hw, -hh, u0, v1),
                    corner(hw, hh, u1, v0),
                    corner(-hw, hh, u0, v0),
                ];
                let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&quad),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                mat_draws.insert(i, (key, g0, g1, vb));
            }
        }

        // Scene pixels (y up) → clip space.
        let (sw, sh) = (layers.width as f32, layers.height as f32);
        let mut vertices = Vec::with_capacity(layers.quads.len() * 6);
        for q in &layers.quads {
            let [u0, v0, u1, v1] = q.uv;
            // Texture row 0 is the top of the image.
            let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
            let v = |i: usize| Vertex {
                pos: [q.corners[i][0] / sw * 2.0 - 1.0, q.corners[i][1] / sh * 2.0 - 1.0],
                uv: uvs[i],
                color: q.color,
            };
            vertices.extend([v(0), v(1), v(2), v(0), v(2), v(3)]);
        }
        let vbuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: if vertices.is_empty() { &[0u8; 64][..] } else { bytemuck::cast_slice(&vertices) },
            usage: wgpu::BufferUsages::VERTEX,
        });

        let row = (width * 4).div_ceil(256) * 256;
        let readback = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let [r, g, b] = layers.clear.map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (i, q) in layers.quads.iter().enumerate() {
                if let Some((key, g0, g1, vb)) = mat_draws.get(&i)
                    && let Some(Ok(m)) = materials.get(key)
                {
                    pass.set_pipeline(&m.pipeline);
                    pass.set_bind_group(0, g0, &[]);
                    pass.set_bind_group(1, g1, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..6, 0..1);
                    report.material_draws += 1;
                    continue;
                }
                report.fallback_draws += 1;
                pass.set_vertex_buffer(0, vbuf.slice(..));
                let p = match q.blend {
                    Blend::Normal => 0,
                    Blend::Translucent => 1,
                    Blend::Additive => 2,
                };
                pass.set_pipeline(&pipelines[p]);
                pass.set_bind_group(0, &groups[q.image], &[]);
                let s = (i * 6) as u32;
                pass.draw(s..s + 6, 0..1);
            }
        }
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = d.poll(wgpu::PollType::wait_indefinitely());
        let data = readback.slice(..).get_mapped_range().expect("map readback");
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as usize {
            let start = y * row as usize;
            out.extend_from_slice(&data[start..start + width as usize * 4]);
        }
        (out, report)
    }
}

/// Product of two column-major 4×4 matrices.
fn mat_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut m = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            m[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    m
}

fn transpose(a: &[f32; 16]) -> [f32; 16] {
    let mut m = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            m[r * 4 + c] = a[c * 4 + r];
        }
    }
    m
}
