//! Video frames converted from YUV to RGBA by the graphics card.
//!
//! ffmpeg hands most videos over as planar YUV 4:2:0 (`yuv420p`): converting that to RGBA on the
//! processor took 77 % of a core for a 4K video. The frame now goes to the card as it is (1.5
//! bytes a pixel instead of 4) and a small pass turns it into the RGBA texture every material
//! samples. The pass computes the exact BT.601/BT.709 formula; ffmpeg's own fast conversion is
//! itself an approximation of it, off by up to 3 steps out of 255 on some pixels (measured: 12 %
//! of them differ by 2, a few by 3): the frames are the same within that, invisible to the eye.

/// `Image::format` codes of a frame in planar YUV 4:2:0 (Y plane, then U, then V): the
/// matrix (BT.601 or BT.709) and the range (limited "tv" or full "pc").
pub const YUV_601_TV: u32 = 0x100;
pub const YUV_709_TV: u32 = 0x101;
pub const YUV_601_PC: u32 = 0x102;
pub const YUV_709_PC: u32 = 0x103;

pub fn is_yuv(format: u32) -> bool {
    (YUV_601_TV..=YUV_709_PC).contains(&format)
}

/// The code for a video's pixel format, colour matrix and range as ffprobe names them; None
/// when the frames are better converted by ffmpeg (10-bit, 4:4:4, packed formats…). Untagged
/// videos get BT.601, as ffmpeg's own conversion assumes.
pub fn code(pix_fmt: &str, color_space: Option<&str>, color_range: Option<&str>) -> Option<u32> {
    let full = match pix_fmt {
        "yuv420p" => color_range == Some("pc"),
        "yuvj420p" => true,
        _ => return None,
    };
    let bt709 = color_space == Some("bt709");
    Some(match (bt709, full) {
        (false, false) => YUV_601_TV,
        (true, false) => YUV_709_TV,
        (false, true) => YUV_601_PC,
        (true, true) => YUV_709_PC,
    })
}

/// Size in bytes of one planar 4:2:0 frame.
pub fn frame_bytes(width: u32, height: u32) -> usize {
    let (cw, ch) = chroma(width, height);
    width as usize * height as usize + 2 * cw as usize * ch as usize
}

fn chroma(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(2), height.div_ceil(2))
}

/// The affine map from (Y, U, V, 1) in 0..255 to R, G, B in 0..255, one row a channel.
fn matrix(format: u32) -> [[f32; 4]; 4] {
    let (kr, kb) = if matches!(format, YUV_709_TV | YUV_709_PC) { (0.2126f32, 0.0722f32) } else { (0.299, 0.114) };
    let kg = 1.0 - kr - kb;
    let (ys, cs, yoff) = if matches!(format, YUV_601_PC | YUV_709_PC) { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0) };
    // R = Y' + 2(1−Kr)·Cr ; G = Y' − 2Kb(1−Kb)/Kg·Cb − 2Kr(1−Kr)/Kg·Cr ; B = Y' + 2(1−Kb)·Cb.
    let rows = [[0.0, 2.0 * (1.0 - kr)], [-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg], [2.0 * (1.0 - kb), 0.0]];
    let mut m = [[0.0; 4]; 4];
    for (row, [u, v]) in m.iter_mut().zip(rows) {
        *row = [ys, u * cs, v * cs, -yoff * ys - 128.0 * cs * (u + v)];
    }
    m
}

const WGSL: &str = r#"
@group(0) @binding(0) var ty: texture_2d<f32>;
@group(0) @binding(1) var tu: texture_2d<f32>;
@group(0) @binding(2) var tv: texture_2d<f32>;
@group(0) @binding(3) var<uniform> m: array<vec4<f32>, 4>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let c = p / 2;
    let s = vec4<f32>(textureLoad(ty, p, 0).r * 255.0, textureLoad(tu, c, 0).r * 255.0, textureLoad(tv, c, 0).r * 255.0, 1.0);
    let rgb = vec3<f32>(dot(m[0], s), dot(m[1], s), dot(m[2], s)) / 255.0;
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// The conversion pass, built once per device.
pub(crate) struct Pipe {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The format of the textures it makes.
    format: wgpu::TextureFormat,
}

impl Pipe {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yuv"),
            entries: &[
                tex(0),
                tex(1),
                tex(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("yuv"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("yuv"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yuv"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout, format }
    }

    /// Converts one frame (`data`: Y, U, V planes) into a new texture of the frame's size.
    pub(crate) fn convert(&self, device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, data: &[u8], code: u32) -> wgpu::Texture {
        use wgpu::util::DeviceExt;
        let (cw, ch) = chroma(width, height);
        let (ys, cs) = (width as usize * height as usize, cw as usize * ch as usize);
        let plane = |w: u32, h: u32, bytes: &[u8]| {
            device
                .create_texture_with_data(
                    queue,
                    &wgpu::TextureDescriptor {
                        label: Some("yuv plane"),
                        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::R8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    bytes,
                )
                .create_view(&Default::default())
        };
        let y = plane(width, height, &data[..ys]);
        let u = plane(cw, ch, &data[ys..ys + cs]);
        let v = plane(cw, ch, &data[ys + cs..ys + 2 * cs]);
        let m: Vec<u8> = matrix(code).iter().flatten().flat_map(|f| f.to_ne_bytes()).collect();
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("yuv"), contents: &m, usage: wgpu::BufferUsages::UNIFORM });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yuv"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&y) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&u) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&v) },
                wgpu::BindGroupEntry { binding: 3, resource: uniform.as_entire_binding() },
            ],
        });
        let out = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("video frame"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = out.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("yuv"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([enc.finish()]);
        out
    }
}

/// The exact conversion on the processor (nearest chroma sample, rounded), for the tests.
#[cfg(test)]
pub(crate) fn reference(width: u32, height: u32, data: &[u8], format: u32) -> Vec<u8> {
    let (cw, ch) = chroma(width, height);
    let (ys, cs) = (width as usize * height as usize, cw as usize * ch as usize);
    let m = matrix(format);
    let mut out = Vec::with_capacity(ys * 4);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let c = (y / 2) * cw as usize + x / 2;
            let s = [data[y * width as usize + x] as f32, data[ys + c] as f32, data[ys + cs + c] as f32, 1.0];
            for row in &m[..3] {
                out.push((row.iter().zip(s).map(|(a, b)| a * b).sum::<f32>()).round().clamp(0.0, 255.0) as u8);
            }
            out.push(255);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_8_bit_4_2_0_goes_to_the_card() {
        assert_eq!(code("yuv420p", None, None), Some(YUV_601_TV));
        assert_eq!(code("yuv420p", Some("bt709"), Some("tv")), Some(YUV_709_TV));
        assert_eq!(code("yuvj420p", Some("bt709"), None), Some(YUV_709_PC));
        assert_eq!(code("yuv420p10le", None, None), None);
        assert_eq!(code("yuv444p", None, None), None);
        assert_eq!(frame_bytes(321, 241), 321 * 241 + 2 * 161 * 121);
    }

    #[test]
    fn the_matrix_maps_tv_black_and_white_to_full_black_and_white() {
        for f in [YUV_601_TV, YUV_709_TV] {
            let m = matrix(f);
            let px = |y: f32| [0, 1, 2].map(|c| m[c][0] * y + m[c][1] * 128.0 + m[c][2] * 128.0 + m[c][3]);
            assert!(px(16.0).iter().all(|c| c.abs() < 1e-3), "{:?}", px(16.0));
            assert!(px(235.0).iter().all(|c| (c - 255.0).abs() < 1e-3), "{:?}", px(235.0));
        }
    }
}
