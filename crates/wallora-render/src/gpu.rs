//! Offscreen GPU drawing of `Layers` into an RGBA8 image (no window, no display server needed).
//!
//! Each layer is drawn with its material's shader (translated from the engine's dialect). A layer
//! with effects is first copied into a buffer of its own size; every effect pass then draws from
//! `previous` (and other bound textures) into the other buffer of a ping-pong pair or into a named
//! render target; the result replaces the layer's texture when it is placed in the scene.

use crate::assets::{Assets, Meter, VRAM_BUDGET};
use crate::layers::{decode_texture, Blend, EffectPass, Layers, MeshDraw, Quad};
use crate::material::{Material, Raster, Vertex as MatVertex, DEPTH_FORMAT, QUAD_LAYOUT};
use wallora_scene::VertexAttribute;
use serde_json::Value as Json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use wgpu::util::DeviceExt;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Floating point scenes (HDR 3D scenes, before bloom).
const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FLOAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Our own small shader: copies a texture region onto clip-space corners (fallback and buffer copies).
const SHADER: &str = r#"
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) col: vec4<f32> };
@vertex fn vs(@location(0) p: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) c: vec4<f32>) -> VOut {
    var o: VOut; o.pos = vec4<f32>(p, 0.0, 1.0); o.uv = uv; o.col = c; return o;
}
// 3D particle billboard, already projected to clip space on the CPU (depth-tested against the meshes).
@vertex fn vs3d(@location(0) p: vec4<f32>, @location(1) uv: vec2<f32>, @location(2) c: vec4<f32>) -> VOut {
    var o: VOut; o.pos = p; o.uv = uv; o.col = c; return o;
}
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> { return textureSample(t, s, i.uv) * i.col; }
// A picture drawn with its alpha already applied to its colour, given back as a plain picture
// (a puppet drawn flat, see `layer_image`).
@fragment fn fs_unpremultiply(i: VOut) -> @location(0) vec4<f32> {
    let c = textureSample(t, s, i.uv);
    if c.a <= 0.0 { return vec4<f32>(0.0); }
    return vec4<f32>(c.rgb / c.a, c.a);
}
// Refracting particle: multiplies what is under it by its colour, weighted by its alpha.
@fragment fn fs_refract(i: VOut) -> @location(0) vec4<f32> {
    let c = textureSample(t, s, i.uv) * i.col;
    return vec4<f32>(vec3<f32>(1.0 - c.a) + c.a * c.rgb, 1.0);
}
// Refracting particle of an additive material (2370927443 rain splashes): adds colour × background.
@fragment fn fs_refract_add(i: VOut) -> @location(0) vec4<f32> {
    let c = textureSample(t, s, i.uv) * i.col;
    return vec4<f32>(vec3<f32>(1.0) + c.a * c.rgb, 1.0);
}
"#;

/// One corner of a 3D particle billboard: clip-space position, texture coordinates, colour.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Sprite3dVertex {
    clip: [f32; 4],
    uv: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

/// What a render did.
#[derive(Debug, Default, Clone)]
pub struct Report {
    /// Layers drawn with the engine's own shader.
    pub material_draws: usize,
    /// Layers drawn with our simple shader (material not usable yet).
    pub fallback_draws: usize,
    pub effect_passes: usize,
    pub effect_passes_skipped: usize,
    pub particle_sprites: usize,
    /// Layers left out because their picture did not fit in the GPU budget.
    pub refused_layers: usize,
    pub errors: Vec<String>,
    pub shader_refusals: std::collections::BTreeSet<(String, String)>,
    pub skipped_effects: std::collections::BTreeSet<(i64, String, usize, &'static str)>,
    /// With `Renderer::profile`: milliseconds spent on each layer (CPU work + GPU wait).
    /// (layer, CPU ms, CPU + GPU ms)
    pub layer_ms: Vec<(String, f64, f64)>,
}

impl Report {
    fn error(&mut self, e: String) {
        if !self.errors.contains(&e) {
            self.errors.push(e);
        }
    }
}

pub struct Gpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The command buffers of the frame being drawn, sent together (one submit per frame: a
    /// submit per layer and pass cost 6 ms of CPU a frame on a wallpaper of 8 layers).
    batch: std::sync::Mutex<Vec<wgpu::CommandBuffer>>,
    pub adapter_name: String,
    /// The device is the processor (llvmpipe, lavapipe…): no graphics driver for the card.
    pub software: bool,
    pub max_texture: u32,
    /// Compiled materials, shared by every renderer on this device (one per screen): a
    /// shader is translated and compiled once, not once per screen.
    materials: std::sync::Mutex<HashMap<String, Arc<Result<Material, String>>>>,
    /// The YUV → RGBA pass of video frames, built the first time one is shown.
    yuv: std::sync::OnceLock<crate::yuv::Pipe>,
}

/// WALLORA_CPU_PROFILE: CPU time of the draw path by section, printed when the renderer goes.
mod cpu_profile {
    use std::cell::RefCell;
    pub const NAMES: [&str; 9] = ["material key+lookup", "default textures", "uniforms+buffers", "bind groups", "encode draw", "submit", "begin (uploads)", "sprites", "effects setup"];
    thread_local!(static SUMS: RefCell<[f64; 9]> = const { RefCell::new([0.0; 9]) });
    pub fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("WALLORA_CPU_PROFILE").is_some())
    }
    pub fn add(i: usize, t: std::time::Instant) {
        if on() {
            SUMS.with(|s| s.borrow_mut()[i] += t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    pub fn print(frames: u64) {
        if on() && frames > 0 {
            SUMS.with(|s| {
                let s = s.borrow();
                let line: Vec<String> = NAMES.iter().zip(s.iter()).map(|(n, v)| format!("{n} {:.2}", v / frames as f64)).collect();
                eprintln!("cpu profile per frame (ms): {}", line.join(", "));
            });
        }
    }
}

/// A render target that can also be sampled.
#[derive(Clone)]
struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    keep_contents: bool,
    /// The size the shaders are told (`g_Texture*Resolution`, pixel-space passes): an effect
    /// buffer made smaller than its layer (see `Frame::effect_scale`) still looks like the
    /// layer's own size to them, so offsets in texels cover the same part of the picture.
    nominal: Option<(u32, u32)>,
    /// The GPU budget this target is charged to. Shared by its clones (the texture is shared
    /// too): the bytes go back once, when the last of them is freed.
    charge: Option<Arc<Charge>>,
}

/// Bytes charged to a GPU budget, given back when dropped.
struct Charge {
    meter: Arc<Meter>,
    bytes: u64,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.meter.give_back(self.bytes);
    }
}

impl Target {
    /// The bytes this target takes on the GPU.
    fn bytes(&self) -> u64 {
        let bpp = match self.format {
            wgpu::TextureFormat::Rgba16Float => 8,
            _ => 4,
        };
        self.size.0 as u64 * self.size.1 as u64 * bpp
    }
}

/// A texture to bind (views are reference-counted handles, cheap to clone).
#[derive(Clone)]
struct Bound {
    view: wgpu::TextureView,
    /// Texture size in pixels.
    size: (u32, u32),
    /// Useful image area inside it (textures are often padded to a power of two).
    image: (u32, u32),
    /// Sampled with clamped edges: the texture's `ClampUVs` flag, and always for render targets.
    clamp: bool,
    /// The size the shaders are told, when it is not `size` (see `Target::nominal`).
    nominal: Option<(u32, u32)>,
}

impl Target {
    fn bound(&self) -> Bound {
        Bound { view: self.view.clone(), size: self.size, image: self.size, clamp: true, nominal: self.nominal }
    }

    /// The size the shaders are told.
    fn shown_size(&self) -> (u32, u32) {
        self.nominal.unwrap_or(self.size)
    }
}

/// A device whose work the GPU runs after everyone else's (Vulkan global priority LOW): a
/// wallpaper must never make a game wait (osu! showed 999 frames a second with the wallpaper
/// frozen, 947 with it drawing at 30 fps on the other screen). None when the driver does not
/// offer it, or with WALLORA_NORMAL_PRIORITY: the usual device is made then.
fn low_priority_device(adapter: &wgpu::Adapter, desc: &wgpu::DeviceDescriptor<'_>) -> Option<(wgpu::Device, wgpu::Queue)> {
    if std::env::var_os("WALLORA_NORMAL_PRIORITY").is_some() {
        return None;
    }
    let open = {
        // SAFETY: the guard keeps the adapter alive; it is let go before the device is made.
        let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let instance = hal.shared_instance().raw_instance();
        // SAFETY: the physical device belongs to this instance.
        let extensions = unsafe { instance.enumerate_device_extension_properties(hal.raw_physical_device()) }.ok()?;
        let has = |name: &std::ffi::CStr| extensions.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        let name: &'static std::ffi::CStr = if has(ash::khr::global_priority::NAME) {
            ash::khr::global_priority::NAME
        } else if has(ash::ext::global_priority::NAME) {
            ash::ext::global_priority::NAME
        } else {
            return None;
        };
        let mut priority = ash::vk::DeviceQueueGlobalPriorityCreateInfoKHR::default().global_priority(ash::vk::QueueGlobalPriorityKHR::LOW);
        let priority = &mut priority;
        // SAFETY: an extension the device offers is added and nothing is removed; the priority
        // struct outlives the call.
        unsafe {
            hal.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
                    args.extensions.push(name);
                    if let Some(queue) = args.queue_create_infos.first_mut() {
                        *queue = queue.push_next(priority);
                    }
                })),
            )
        }
        .ok()?
    };
    // SAFETY: the device was opened from this adapter with the descriptor's features and limits.
    let pair = unsafe { adapter.create_device_from_hal(open, desc) }.ok()?;
    println!("GPU priority: low (games go first)");
    Some(pair)
}

/// The start of [`Gpu::with_instance`]'s error when no graphics device was found at all.
pub const NO_ADAPTER: &str = "no graphics adapter";

impl Gpu {
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        Self::with_instance(&instance, None)
    }

    /// A device from `instance`, able to present to `surface` when given.
    pub fn with_instance(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Self, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            ..Default::default()
        }))
        .map_err(|e| format!("{NO_ADAPTER}: {e}"))?;
        let limits = adapter.limits();
        let desc = wgpu::DeviceDescriptor {
            label: Some("wallora"),
            required_limits: limits.clone(),
            required_features: adapter.features() & crate::timing::FEATURES,
            ..Default::default()
        };
        let (device, queue) = match low_priority_device(&adapter, &desc) {
            Some(pair) => pair,
            None => pollster::block_on(adapter.request_device(&desc)).map_err(|e| e.to_string())?,
        };
        let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        Ok(Self { adapter_name: adapter.get_info().name, software, adapter, device, queue, max_texture: limits.max_texture_dimension_2d, materials: Default::default(), yuv: Default::default(), batch: Default::default() })
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    pub fn vulkan_version(&self) -> Option<[u32; 3]> {
        // The wgpu adapter keeps the physical device and instance alive for this borrowed guard.
        let adapter = unsafe { self.adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let instance = adapter.shared_instance().raw_instance();
        let properties = unsafe { instance.get_physical_device_properties(adapter.raw_physical_device()) };
        let version = properties.api_version;
        Some([(version >> 22) & 0x7f, (version >> 12) & 0x3ff, version & 0xfff])
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Sends the commands waiting in the frame's batch.
    fn flush(&self) {
        let batch = std::mem::take(&mut *self.batch.lock().unwrap_or_else(|e| e.into_inner()));
        if !batch.is_empty() {
            self.queue.submit(batch);
        }
    }

    fn target_as(&self, w: u32, h: u32, format: wgpu::TextureFormat) -> Target {
        let (w, h) = (w.clamp(1, self.max_texture), h.clamp(1, self.max_texture));
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Target { texture, view, size: (w, h), format, keep_contents: false, nominal: None, charge: None }
    }

    /// A video frame in planar YUV 4:2:0 (`code`: `yuv::YUV_*`), converted to RGBA by the card.
    fn yuv_frame(&self, w: u32, h: u32, data: &[u8], code: u32) -> wgpu::Texture {
        let pipe = self.yuv.get_or_init(|| crate::yuv::Pipe::new(&self.device, FORMAT));
        pipe.convert(&self.device, &self.queue, w, h, data, code)
    }

    fn upload(&self, w: u32, h: u32, rgba: &[u8]) -> wgpu::TextureView {
        self.device
            .create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &rgba[..(w * h * 4) as usize],
            )
            .create_view(&Default::default())
    }

    /// Draws the layers at `width`×`height` at time `time` (seconds) and returns tightly packed RGBA8
    /// pixels (top row first). With `assets`, layers use their material shaders and effects.
    pub fn render(&self, layers: &Layers, width: u32, height: u32, assets: Option<&Assets>, time: f32) -> (Vec<u8>, Report) {
        let mut f = Frame::new(self, assets);
        f.begin(layers, time);
        let target = f.needed_target(width, height, FORMAT);
        let [r, g, b] = layers.clear.map(f64::from);
        let mut enc = self.device.create_command_encoder(&Default::default());
        drop(pass(&mut enc, &target.view, Some(wgpu::Color { r, g, b, a: 1.0 })));
        self.flush();
        self.queue.submit([enc.finish()]);
        for q in &layers.quads {
            f.draw_layer(q, &target);
        }
        self.flush();
        (self.read(&target), f.report)
    }

    pub fn read_target(&self, r: &Renderer) -> Vec<u8> {
        self.read(r.target.as_ref().expect("nothing rendered yet"))
    }

    fn read(&self, t: &Target) -> Vec<u8> {
        let (width, height) = t.size;
        // Bytes per pixel of the target's format (the usual targets are RGBA8; the shadow map is
        // RGBA16 float and returns 8-byte pixels).
        let bpp = match t.format {
            wgpu::TextureFormat::Rgba16Float => 8u32,
            _ => 4,
        };
        let row = (width * bpp).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &t.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.flush();
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let data = buf.slice(..).get_mapped_range().expect("map readback");
        let mut out = Vec::with_capacity((width * height * bpp) as usize);
        for y in 0..height as usize {
            let start = y * row as usize;
            out.extend_from_slice(&data[start..start + (width * bpp) as usize]);
        }
        out
    }
}

fn pass<'e>(enc: &'e mut wgpu::CommandEncoder, view: &'e wgpu::TextureView, clear: Option<wgpu::Color>) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// How a layer is placed in the scene. An opaque puppet (`blending: normal`) is drawn by the
/// engine as its mesh only, the outline of the part; here the posed mesh is first drawn flat
/// into a picture the size of the layer, transparent around it (`layer_image`): placed opaque,
/// that transparent part would hide what is under the layer with a black rectangle (an eye of
/// 3764725758, seen on 2026-12-13). It is placed with its transparency instead.
fn placed_blend(q: &Quad) -> Blend {
    if q.puppet.is_some() && q.blend == Blend::Normal { Blend::Translucent } else { q.blend }
}

fn blend_state(b: Blend) -> Option<wgpu::BlendState> {
    match b {
        Blend::Normal => None,
        Blend::Translucent => Some(wgpu::BlendState::ALPHA_BLENDING),
        Blend::Additive => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        Blend::Refract | Blend::RefractAdditive => Some(wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        }),
    }
}

/// Column-major 4×4 product.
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

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
const FULL: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

/// Full-target quad in clip space, texture row 0 at the top.
/// What a material draws: the layer's quad, or a script model's triangles.
enum Geometry<'g> {
    Quad(&'g [MatVertex; 6]),
    /// `depth`: the pass's depth buffer (3D scenes), cleared beforehand.
    Mesh { vertices: &'g Arc<Vec<f32>>, count: usize, indices: &'g Arc<Vec<u16>>, layout: &'g [VertexAttribute], raster: Raster, depth: Option<&'g wgpu::TextureView> },
}

/// Orthographic projection of a `w`×`h` target, scene pixels y up; `centred`: origin in the
/// middle (a layer's own space) instead of the bottom-left corner (the scene).
fn ortho(w: f32, h: f32, centred: bool) -> [f32; 16] {
    let (tx, ty) = if centred { (0.0, 0.0) } else { (-1.0, -1.0) };
    [2.0 / w.max(1.0), 0.0, 0.0, 0.0, 0.0, 2.0 / h.max(1.0), 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, tx, ty, 0.0, 1.0]
}

fn fullscreen() -> [MatVertex; 6] {
    let v = |x: f32, y: f32| MatVertex { position: [x, y, 0.0], texcoord: [(x + 1.0) / 2.0, (1.0 - y) / 2.0], color: [1.0; 4] };
    [v(-1.0, -1.0), v(1.0, -1.0), v(1.0, 1.0), v(-1.0, -1.0), v(1.0, 1.0), v(-1.0, 1.0)]
}

/// The bytes an image takes once on the GPU: a YUV video frame becomes an RGBA texture there.
fn gpu_bytes(i: &crate::layers::Image) -> u64 {
    if crate::yuv::is_yuv(i.format) { i.width as u64 * i.height as u64 * 4 } else { i.rgba.len() as u64 }
}

/// The picture of an image, uploaded to the GPU (None when it does not fit in the budget).
fn bound_image(vram: &Meter, gpu: &Gpu, i: &crate::layers::Image) -> Option<Bound> {
    if !vram.take(gpu_bytes(i)) {
        return None;
    }
    let image = ((i.width as f32 * i.uv[2]).round() as u32, (i.height as f32 * i.uv[3]).round() as u32);
    let view = if crate::yuv::is_yuv(i.format) {
        gpu.yuv_frame(i.width, i.height, &i.rgba, i.format).create_view(&Default::default())
    } else {
        gpu.upload(i.width, i.height, &i.rgba)
    };
    Some(Bound { view, size: (i.width, i.height), image, clamp: i.clamp, nominal: None })
}

/// Layer id in `_rt_imageLayerComposite_<id>_a` / `_b`.
fn composite_id(name: &str) -> Option<i64> {
    let rest = name.strip_prefix("_rt_imageLayerComposite_")?;
    let (id, ab) = rest.rsplit_once('_')?;
    matches!(ab, "a" | "b").then(|| id.parse().ok()).flatten()
}

/// An effect's render target by the name a pass or the scene uses: with or without `_rt_`, and with
/// the numeric suffixes scenes append to unique targets (`_rt_KoiOffset_1672_941_2`, `_rt_KoiPainting_12`),
/// also after `_fullscreen` on fullscreen layers (`_rt_FullCompoBuffer1_fullscreen_90`, 1444077782).
fn fbo<'t>(fbos: &'t HashMap<String, Target>, name: &str) -> Option<&'t Target> {
    let mut n = name;
    loop {
        for candidate in [n.to_string(), format!("_rt_{n}"), n.trim_start_matches("_rt_").to_string()] {
            if let Some(t) = fbos.get(&candidate) {
                return Some(t);
            }
        }
        match n.rsplit_once('_') {
            Some((head, tail)) if (!tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())) || tail == "fullscreen" => n = head,
            _ => return None,
        }
    }
}

/// A mesh on the GPU: its shared vertices and indices, their buffers, the last frame it was drawn.
type MeshBuffers = (Arc<Vec<f32>>, Arc<Vec<u16>>, wgpu::Buffer, wgpu::Buffer, u64);

struct Frame<'a> {
    gpu: &'a Gpu,
    /// A shader drawn so far reads the cursor (`g_PointerPosition`): the player then draws
    /// at the screen's rate while the cursor moves, so the effect keeps up with it.
    reads_pointer: std::cell::Cell<bool>,
    /// This frame drew a shader that reads the time (`g_Time`), or an effect that keeps a
    /// picture for the next frame (a `copy` history, a unique target): drawn again with the
    /// same layers, it may still give another picture.
    moves: std::cell::Cell<bool>,
    /// This frame drew a shader that reads the sound (`g_AudioSpectrum…`).
    reads_audio: std::cell::Cell<bool>,
    /// Scene size in pixels (the layers' coordinate space).
    width: u32,
    height: u32,
    /// Pictures already on the GPU, by address of the shared picture, with the last frame used.
    uploads: HashMap<usize, (Arc<crate::layers::Image>, Option<Bound>, u64)>,
    /// Audio spectrum uniforms (`g_AudioSpectrum16Left` …) of this frame; silent when empty.
    audio: Vec<(String, Vec<f32>)>,
    /// Pointer, 0..1 with y up, this frame and the last.
    pointer: [f32; 2],
    pointer_last: [f32; 2],
    frame_no: u64,
    assets: Option<&'a Assets>,
    time: f32,
    sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,
    white: Bound,
    /// Transparent black (a texture slot that must add nothing).
    black: Bound,
    images: Vec<Bound>,
    named: HashMap<String, Option<Bound>>,
    /// Unique effect targets belong to one layer and effect for the life of this renderer.
    effect_targets: HashMap<(i64, usize, String), Target>,
    /// Render targets kept from frame to frame, with the last frame they were taken: a target
    /// no one holds any more is taken again instead of making a new texture (making them every
    /// frame cost milliseconds of CPU and hundreds of MB of fresh memory for big layers).
    pool: std::cell::RefCell<Vec<(Target, u64)>>,
    /// Clears of targets taken again from the pool (a new texture starts empty, a reused one
    /// must too), sent before the next commands.
    clears: std::cell::RefCell<Option<wgpu::CommandEncoder>>,
    /// Results of layers other layers read (`_rt_imageLayerComposite_<id>_a`).
    /// Results of layers other layers read (`_rt_imageLayerComposite_<id>_a`). The targets
    /// are kept until the next frame: they are still on the GPU until then.
    composites: HashMap<i64, Target>,
    /// Posed puppets drawn flat, by layer id.
    puppets: HashMap<i64, Target>,
    referenced: HashSet<i64>,
    /// Model and script meshes on the GPU, by address of their shared vertices, with the last frame used.
    mesh_buffers: HashMap<usize, MeshBuffers>,
    /// The shadow map (depth in an RGBA16 float's .r, readable back) and its depth buffer.
    shadow: Option<(Target, wgpu::TextureView)>,
    /// Shadow pipelines by vertex stride in bytes (mesh layouts vary).
    shadow_pipelines: HashMap<u64, (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
    simple_layout: wgpu::BindGroupLayout,
    simple_pipeline_layout: wgpu::PipelineLayout,
    simple: [wgpu::RenderPipeline; 5],
    /// Gives a picture drawn with its alpha applied to its colour back as a plain one.
    unpremultiply: wgpu::RenderPipeline,
    /// 3D particle billboards (clip-space vertices), by target format (HDR scenes float).
    sprite3d: HashMap<wgpu::TextureFormat, [wgpu::RenderPipeline; 3]>,
    report: Report,
    timing: Option<crate::timing::GpuTiming>,
    /// The bytes this renderer may keep on the GPU (its pictures and its render targets).
    /// Each screen has its own copy of the wallpaper's textures, so the budget is the
    /// renderer's: a wallpaper shown on several screens takes one budget per screen.
    vram: Arc<Meter>,
    /// The wallpaper this renderer draws (its number, `Assets::id`): another wallpaper frees
    /// the textures of the first one and the budget starts again.
    wallpaper: Option<u64>,
    /// The pictures that did not fit in the budget: the layers that show them are left out.
    refused: HashSet<usize>,
}

impl<'a> Frame<'a> {
    fn new(gpu: &'a Gpu, assets: Option<&'a Assets>) -> Self {
        let d = &gpu.device;
        let simple_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
        let layout =
            d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&simple_layout)], immediate_size: 0 });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("simple"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipeline_with = |blend: Blend, entry: &str| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("simple"),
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
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: blend_state(blend), write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = |blend: Blend| {
            pipeline_with(
                blend,
                match blend {
                    Blend::Refract => "fs_refract",
                    Blend::RefractAdditive => "fs_refract_add",
                    _ => "fs",
                },
            )
        };
        Self {
            gpu,
            assets,
            time: 0.0,
            sampler: d.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                ..Default::default()
            }),
            clamp_sampler: d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
            white: Bound { view: gpu.upload(1, 1, &[255; 4]), size: (1, 1), image: (1, 1), clamp: false, nominal: None },
            black: Bound { view: gpu.upload(1, 1, &[0; 4]), size: (1, 1), image: (1, 1), clamp: false, nominal: None },
            images: Vec::new(),
            uploads: HashMap::new(),
            pointer: [0.5, 0.5],
            pointer_last: [0.5, 0.5],
            reads_pointer: std::cell::Cell::new(false),
            moves: std::cell::Cell::new(false),
            reads_audio: std::cell::Cell::new(false),
            audio: [16, 32, 64].iter().flat_map(|n| ["Left", "Right"].map(|c| (format!("g_AudioSpectrum{n}{c}"), vec![0.0; *n]))).collect(),
            frame_no: 0,
            width: 1,
            height: 1,
            named: HashMap::new(),
            effect_targets: HashMap::new(),
            pool: Default::default(),
            clears: Default::default(),
            composites: HashMap::new(),
            puppets: HashMap::new(),
            referenced: HashSet::new(),
            mesh_buffers: HashMap::new(),
            simple: [
                pipeline(Blend::Normal),
                pipeline(Blend::Translucent),
                pipeline(Blend::Additive),
                pipeline(Blend::Refract),
                pipeline(Blend::RefractAdditive),
            ],
            unpremultiply: pipeline_with(Blend::Normal, "fs_unpremultiply"),
            sprite3d: HashMap::new(),
            shadow: None,
            shadow_pipelines: HashMap::new(),
            simple_layout,
            simple_pipeline_layout: layout,
            report: Report::default(),
            timing: None,
            vram: Arc::new(Meter::new(VRAM_BUDGET)),
            wallpaper: None,
            refused: HashSet::new(),
        }
    }

    /// A render target, charged to the GPU budget (None when it does not fit in it).
    fn target(&self, w: u32, h: u32, format: wgpu::TextureFormat) -> Option<Target> {
        let (w, h) = (w.clamp(1, self.gpu.max_texture), h.clamp(1, self.gpu.max_texture));
        let mut pool = self.pool.borrow_mut();
        // Free: only the pool still holds it (every clone holds the charge).
        let free = |t: &Target| t.size == (w, h) && t.format == format && t.charge.as_ref().is_some_and(|c| Arc::strong_count(c) == 1);
        if let Some(entry) = pool.iter_mut().find(|(t, _)| free(t)) {
            entry.1 = self.frame_no;
            let t = entry.0.clone();
            let mut clears = self.clears.borrow_mut();
            let enc = clears.get_or_insert_with(|| self.gpu.device.create_command_encoder(&Default::default()));
            drop(pass(enc, &t.view, Some(wgpu::Color::TRANSPARENT)));
            return Some(t);
        }
        let mut t = self.gpu.target_as(w, h, format);
        let bytes = t.bytes();
        if !self.vram.take(bytes) {
            return None;
        }
        t.charge = Some(Arc::new(Charge { meter: self.vram.clone(), bytes }));
        pool.push((t.clone(), self.frame_no));
        Some(t)
    }

    /// Targets no one took for two frames go back to the budget.
    fn trim_pool(&self) {
        let now = self.frame_no;
        self.pool.borrow_mut().retain(|(t, used)| now - *used <= 2 || t.charge.as_ref().is_some_and(|c| Arc::strong_count(c) > 1));
    }

    /// How much smaller than its layer an effect buffer can be: the layer is shown at that
    /// size on the screen, so the pixels beyond it are never seen (a 6000×4000 layer drawn at
    /// 2560 px wide ran six passes at 24 Mpx each). Steps of 1/8 so a moving layer keeps its
    /// buffers; 1 when the layer shows at its own size or bigger.
    fn effect_scale(&self, q: &Quad, main: &Target) -> f32 {
        // WALLORA_FULL_EFFECTS: effects at their layer's own size, to compare.
        static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *FULL.get_or_init(|| std::env::var_os("WALLORA_FULL_EFFECTS").is_some()) {
            return 1.0;
        }
        let [a, b, c, d, ..] = q.transform;
        let model = (a * a + b * b).sqrt().max((c * c + d * d).sqrt());
        let k = model * main.size.0 as f32 / self.width.max(1) as f32;
        if !k.is_finite() || k >= 1.0 {
            return 1.0;
        }
        ((k * 8.0).ceil() / 8.0).max(0.125)
    }

    /// A render target the frame cannot do without (the screen's own buffers): it is charged
    /// to the budget but always made.
    fn needed_target(&self, w: u32, h: u32, format: wgpu::TextureFormat) -> Target {
        let mut t = self.gpu.target_as(w, h, format);
        let bytes = t.bytes();
        self.vram.force(bytes);
        t.charge = Some(Arc::new(Charge { meter: self.vram.clone(), bytes }));
        t
    }

    /// Frees every picture and target: another wallpaper starts the budget again.
    fn forget(&mut self) {
        self.uploads.clear();
        self.named.clear();
        self.effect_targets.clear();
        self.pool.borrow_mut().clear();
        self.puppets.clear();
        self.shadow = None;
        self.vram.reset();
    }

    /// Prepares a frame of `layers` at `time`: uploads new pictures, forgets those no longer used.
    fn begin(&mut self, layers: &Layers, time: f32) {
        let t = std::time::Instant::now();
        let _done = Defer(move || cpu_profile::add(6, t));
        self.frame_no += 1;
        self.time = time;
        self.moves.set(false);
        self.reads_audio.set(false);
        self.trim_pool();
        self.width = layers.width;
        self.height = layers.height;
        self.composites.clear();
        self.puppets.clear();
        self.report = Report::default();
        self.refused.clear();
        // Another wallpaper: the textures of the first one are freed and the budget starts again.
        if let Some(assets) = self.assets
            && self.wallpaper != Some(assets.id())
        {
            self.forget();
        }
        self.wallpaper = self.assets.map(|assets| assets.id());
        self.referenced = layers
            .quads
            .iter()
            .flat_map(|q| q.effects.iter())
            .flat_map(|c| c.passes.iter())
            .flat_map(|p| p.textures.values())
            .filter_map(|n| composite_id(n))
            .collect();
        let n = self.frame_no;
        let gpu = self.gpu;
        let vram = self.vram.clone();
        self.images = layers
            .images
            .iter()
            .enumerate()
            .map(|(index, img)| {
                let key = Arc::as_ptr(img) as usize;
                let e = self.uploads.entry(key).or_insert_with(|| (img.clone(), bound_image(&vram, gpu, img), n));
                e.2 = n;
                match &e.1 {
                    Some(b) => b.clone(),
                    None => {
                        // The picture does not fit in the GPU budget: the layer that shows it is
                        // left out, as an unreadable texture would be.
                        self.refused.insert(index);
                        self.black.clone()
                    }
                }
            })
            .collect();
        // The pictures that are not used any more leave the GPU: their bytes go back.
        self.uploads.retain(|_, e| {
            if e.2 == n {
                return true;
            }
            if e.1.is_some() {
                vram.give_back(gpu_bytes(&e.0));
            }
            false
        });
        // Meshes unused for a few frames leave the GPU.
        self.mesh_buffers.retain(|_, e| e.4 + 2 >= n);
    }

    /// A render target a model's material names: another layer's result
    /// (`_rt_imageLayerComposite_<id>_a`), else a texture by name.
    fn target_texture(&mut self, name: &str) -> Option<Bound> {
        match composite_id(name) {
            Some(id) => self.composites.get(&id).map(|t| t.bound()),
            None => self.named(name),
        }
    }

    /// A texture by name (`materials/<name>.tex`), loaded once.
    fn named(&mut self, name: &str) -> Option<Bound> {
        if !self.named.contains_key(name) {
            let loaded = match self.assets {
                Some(assets) => assets.get(&format!("materials/{name}.tex")).and_then(|bytes| {
                    let image = decode_texture(&bytes, self.time)
                        .map_err(|_| assets.issue("texture", name, "texture could not be decoded"))
                        .ok()?;
                    // The decoded picture is charged to the wallpaper's memory budget while it is
                    // decoded, and given back once it is on the GPU.
                    let ram = assets.ram();
                    let size = image.rgba.len() as u64;
                    if !ram.take(size) {
                        assets.budget_full("texture", name);
                        return None;
                    }
                    let bound = bound_image(&self.vram, self.gpu, &image);
                    ram.give_back(size);
                    bound
                }),
                None => None,
            };
            self.named.insert(name.to_string(), loaded);
        }
        self.named[name].clone()
    }

    fn encoder(&mut self) -> (wgpu::CommandEncoder, Option<u32>) {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let query = self.timing.as_mut().and_then(|timing| timing.before_commands(&mut encoder));
        (encoder, query)
    }

    fn submit(&self, mut encoder: wgpu::CommandEncoder, query: Option<u32>) {
        let t = std::time::Instant::now();
        let _done = Defer(move || cpu_profile::add(5, t));
        let mut batch = self.gpu.batch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(clears) = self.clears.borrow_mut().take() {
            batch.push(clears.finish());
        }
        if let (Some(timing), Some(query)) = (&self.timing, query) {
            timing.after_commands(&mut encoder, query);
        }
        batch.push(encoder.finish());
    }

    fn engine(&self) -> HashMap<String, Vec<f32>> {
        let (sw, sh) = (self.width as f32, self.height as f32);
        let mut e = HashMap::new();
        e.insert("g_Time".into(), vec![self.time]);
        e.insert("g_Frametime".into(), vec![1.0 / 60.0]);
        e.insert("g_Screen".into(), vec![sw, sh, sw / sh]);
        // 0..1 from the top left (see `set_pointer`).
        e.insert("g_PointerPosition".into(), self.pointer.to_vec());
        e.insert("g_PointerPositionLast".into(), self.pointer_last.to_vec());
        // Depth parallax: where the view leans (0..1, centre 0.5), and the effect's texture
        // projection (identity for an unrotated layer). Left at 0 they made depthparallax divide
        // by zero and paint the whole layer one colour.
        // Kept y up, as it was before the pointer was turned the right way: depthparallax has not
        // been checked against the engine for the sense of its vertical lean.
        e.insert("g_ParallaxPosition".into(), vec![self.pointer[0], 1.0 - self.pointer[1]]);
        let identity = vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        for m in ["g_EffectTextureProjectionMatrix", "g_EffectTextureProjectionMatrixInverse", "g_EffectModelViewProjectionMatrixInverse"] {
            e.insert(m.into(), identity.clone());
        }
        e.insert("g_EyePosition".into(), vec![sw / 2.0, sh / 2.0, 1.0]);
        for (name, v) in &self.audio {
            e.insert(name.clone(), v.clone());
        }
        e
    }

    /// Clamped edges for textures that ask for them, repeated otherwise.
    fn sampler_for(&self, b: &Bound) -> &wgpu::Sampler {
        if b.clamp { &self.clamp_sampler } else { &self.sampler }
    }

    /// Our simple shader: copies `src` (region `uv`) onto `dst` at the clip-space corners.
    #[allow(clippy::too_many_arguments)]
    fn simple(&self, enc: &mut wgpu::CommandEncoder, src: &wgpu::TextureView, uv: [f32; 4], dst: &wgpu::TextureView, corners: [[f32; 2]; 4], color: [f32; 4], blend: Blend, clear: bool) {
        let d = &self.gpu.device;
        let [u0, v0, u1, v1] = uv;
        let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        let v = |i: usize| Vertex { pos: corners[i], uv: uvs[i], color };
        let verts = [v(0), v(1), v(2), v(0), v(2), v(3)];
        let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.simple_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                // Always a region copied whole: sampling past its edge must not bring the other edge in.
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.clamp_sampler) },
            ],
        });
        let mut p = pass(enc, dst, clear.then_some(wgpu::Color::TRANSPARENT));
        p.set_pipeline(&self.simple[blend as usize]);
        p.set_bind_group(0, &bg, &[]);
        p.set_vertex_buffer(0, vb.slice(..));
        p.draw(0..6, 0..1);
    }

    /// Draws with an engine material; `textures`: slot → texture. Returns false if the material is not usable.
    #[allow(clippy::too_many_arguments)]
    fn material(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        clear: bool,
        shader: &str,
        combos: &BTreeMap<String, i64>,
        blend: Blend,
        constants: &BTreeMap<String, Json>,
        textures: &BTreeMap<u32, Bound>,
        engine: HashMap<String, Vec<f32>>,
        verts: &[MatVertex; 6],
        format: wgpu::TextureFormat,
        effect_px: Option<(f32, f32)>,
    ) -> bool {
        self.material_geometry(enc, dst, clear, shader, combos, blend, constants, textures, engine, Geometry::Quad(verts), format, effect_px)
    }

    /// Same, for any geometry: the quad, or a script model's indexed triangles.
    #[allow(clippy::too_many_arguments)]
    fn material_geometry(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        clear: bool,
        shader: &str,
        combos: &BTreeMap<String, i64>,
        blend: Blend,
        constants: &BTreeMap<String, Json>,
        textures: &BTreeMap<u32, Bound>,
        mut engine: HashMap<String, Vec<f32>>,
        geometry: Geometry<'_>,
        format: wgpu::TextureFormat,
        effect_px: Option<(f32, f32)>,
    ) -> bool {
        let Some(assets) = self.assets else { return false };
        let t_key = std::time::Instant::now();
        let bound: Vec<u32> = textures.keys().copied().collect();
        let (layout, raster) = match &geometry {
            Geometry::Quad(_) => (QUAD_LAYOUT, Raster::default()),
            Geometry::Mesh { layout, raster, .. } => (*layout, *raster),
        };
        let key = format!("{shader}|{combos:?}|{blend:?}|{bound:?}|{format:?}|{layout:?}|{raster:?}");
        let material = {
            let mut shared = self.gpu.materials.lock().unwrap_or_else(|e| e.into_inner());
            shared.entry(key).or_insert_with(|| Arc::new(Material::new(&self.gpu.device, assets, shader, combos, &bound, blend, format, layout, raster))).clone()
        };
        cpu_profile::add(0, t_key);
        let t_defaults = std::time::Instant::now();
        // Unbound slots: the texture named by the shader annotation, else white.
        let defaults: Vec<(u32, Option<String>)> = match &*material {
            Err(e) => {
                if assets.diagnostics_enabled() {
                    self.report.shader_refusals.insert((shader.into(), e.lines().next().unwrap_or("").into()));
                }
                self.report.error(e.clone());
                return false;
            }
            Ok(m) => m
                .slots
                .iter()
                .filter(|s| !textures.contains_key(s))
                .map(|&s| {
                    let def = m.uniforms.get(&format!("g_Texture{s}")).and_then(|a| a.get("default")).and_then(Json::as_str);
                    (s, def.filter(|n| !n.starts_with('_')).map(str::to_string))
                })
                .collect(),
        };
        let mut all = textures.clone();
        for (s, def) in defaults {
            let b = def.and_then(|n| self.named(&n)).unwrap_or_else(|| self.white.clone());
            all.insert(s, b);
        }
        let Ok(m) = &*material else { return false };
        cpu_profile::add(1, t_defaults);
        let t_uniforms = std::time::Instant::now();
        // Effect passes that go through the matrix get the quad in pixels of the target, centred,
        // y up, as in WE: shaders reading `a_Position` themselves (raymarchers) see pixels.
        // Passes writing raw `a_Position` keep the clip-space quad.
        let (verts, mesh) = match geometry {
            Geometry::Quad(v) => (v, None),
            Geometry::Mesh { vertices, count, indices, depth, .. } => (&fullscreen(), Some((vertices, count, indices, depth))),
        };
        let mut px_verts = *verts;
        if let Some((w, h)) = effect_px.filter(|_| m.uses_mvp && mesh.is_none()) {
            for v in &mut px_verts {
                v.position[0] *= w / 2.0;
                v.position[1] *= h / 2.0;
            }
            let mut mvp = IDENTITY;
            mvp[0] = 2.0 / w;
            mvp[5] = 2.0 / h;
            engine.insert("g_ModelViewProjectionMatrix".into(), mvp.to_vec());
        }
        let verts = &px_verts;
        let d = &self.gpu.device;
        let names: Vec<(String, String)> = all.keys().map(|s| (format!("g_Texture{s}Resolution"), format!("g_Texture{s}Texel"))).collect();
        let mut owned: HashMap<String, Vec<f32>> = HashMap::new();
        for ((res, texel), b) in names.iter().zip(all.values()) {
            let ((w, h), image) = match b.nominal {
                Some((nw, nh)) => ((nw as f32, nh as f32), (nw as f32, nh as f32)),
                None => ((b.size.0 as f32, b.size.1 as f32), (b.image.0 as f32, b.image.1 as f32)),
            };
            owned.insert(res.clone(), vec![w, h, image.0, image.1]);
            owned.insert(texel.clone(), vec![1.0 / w, 1.0 / h]);
        }
        // g_TexelSize: size of one texel of the input texture (bloom downsampling, sharpen effects).
        if let Some(t) = owned.get("g_Texture0Texel").cloned() {
            owned.insert("g_TexelSize".into(), t);
        }
        for (k, v) in owned {
            engine.entry(k).or_insert(v);
        }
        let mut bufs = Vec::new();
        for b in [&m.vertex_block, &m.fragment_block].into_iter().flatten() {
            if !self.reads_pointer.get() && b.members.iter().any(|m| m.name.starts_with("g_PointerPosition")) {
                self.reads_pointer.set(true);
            }
            if !self.moves.get() && b.members.iter().any(|m| m.name == "g_Time") {
                self.moves.set(true);
            }
            if !self.reads_audio.get() && b.members.iter().any(|m| m.name.starts_with("g_AudioSpectrum")) {
                self.reads_audio.set(true);
            }
            let data = m.fill(b, constants, &engine);
            bufs.push((b.binding, d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &data, usage: wgpu::BufferUsages::UNIFORM })));
        }
        cpu_profile::add(2, t_uniforms);
        let t_groups = std::time::Instant::now();
        let e0: Vec<_> = bufs.iter().map(|(b, buf)| wgpu::BindGroupEntry { binding: *b, resource: buf.as_entire_binding() }).collect();
        let g0 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &m.group0, entries: &e0 });
        let mut e1 = Vec::new();
        for &slot in &m.slots {
            let b = all.get(&slot).unwrap_or(&self.white);
            e1.push(wgpu::BindGroupEntry { binding: slot * 2, resource: wgpu::BindingResource::TextureView(&b.view) });
            e1.push(wgpu::BindGroupEntry { binding: slot * 2 + 1, resource: wgpu::BindingResource::Sampler(self.sampler_for(b)) });
        }
        let g1 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &m.group1, entries: &e1 });
        cpu_profile::add(3, t_groups);
        let _encode = Encode(std::time::Instant::now());
        if let Some((vertices, count, indices, depth)) = mesh {
            // Uploaded once while the same buffers are drawn (models, unchanged script meshes).
            let key = Arc::as_ptr(vertices) as usize;
            let fresh = self.mesh_buffers.get(&key).is_none_or(|e| !Arc::ptr_eq(&e.0, vertices) || !Arc::ptr_eq(&e.1, indices));
            if fresh {
                // Index buffers are padded to 4 bytes (a copy requirement); the padding is never drawn.
                let mut idx = indices.to_vec();
                if idx.len() % 2 == 1 {
                    idx.push(0);
                }
                let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&vertices[..count]), usage: wgpu::BufferUsages::VERTEX });
                let ib = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&idx), usage: wgpu::BufferUsages::INDEX });
                self.mesh_buffers.insert(key, (vertices.clone(), indices.clone(), vb, ib, self.frame_no));
            }
            let e = self.mesh_buffers.get_mut(&key).expect("mesh buffers");
            e.4 = self.frame_no;
            let mut p = match depth {
                Some(depth) => enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: dst,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                }),
                None => pass(enc, dst, clear.then_some(wgpu::Color::TRANSPARENT)),
            };
            p.set_pipeline(&m.pipeline);
            p.set_bind_group(0, &g0, &[]);
            p.set_bind_group(1, &g1, &[]);
            p.set_vertex_buffer(0, e.2.slice(..));
            p.set_index_buffer(e.3.slice(..), wgpu::IndexFormat::Uint16);
            p.draw_indexed(0..indices.len() as u32, 0, 0..1);
            return true;
        }
        let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(verts), usage: wgpu::BufferUsages::VERTEX });
        let mut p = pass(enc, dst, clear.then_some(wgpu::Color::TRANSPARENT));
        p.set_pipeline(&m.pipeline);
        p.set_bind_group(0, &g0, &[]);
        p.set_bind_group(1, &g1, &[]);
        p.set_vertex_buffer(0, vb.slice(..));
        p.draw(0..6, 0..1);
        true
    }

    /// Draws a script model's triangles into `dst`; `view`: projection of the target (column-major).
    fn draw_mesh(&mut self, mesh: &MeshDraw, dst: &wgpu::TextureView, view: &[f32; 16]) {
        let stride: usize = mesh.format.iter().map(|a| a.floats()).sum();
        let count = mesh.vertices.len().checked_div(stride).unwrap_or(0);
        // Indices past the vertices the model has would read outside the buffer.
        if count == 0 || mesh.indices.iter().any(|&i| i as usize >= count) {
            self.report.error(format!("{}: script model indices out of range", mesh.name));
            return;
        }
        let mut engine = self.engine();
        engine.insert("g_ModelViewProjectionMatrix".into(), transpose(&mat_mul(view, &mesh.model)).to_vec());
        engine.insert("g_ModelMatrix".into(), transpose(&mesh.model).to_vec());
        engine.insert("g_ViewProjectionMatrix".into(), transpose(view).to_vec());
        engine.insert("g_Color4".into(), mesh.color.to_vec());
        engine.insert("g_Color".into(), mesh.color[..3].to_vec());
        engine.insert("g_Alpha".into(), vec![mesh.color[3]]);
        let mut textures = BTreeMap::new();
        for &(slot, i) in &mesh.textures {
            textures.insert(slot, self.images[i].clone());
        }
        for (slot, name) in &mesh.targets {
        if let Some(b) = self.target_texture(name) {
            textures.insert(*slot, b);
        }
    }
        let (mut enc, query) = self.encoder();
        let geometry = Geometry::Mesh { vertices: &mesh.vertices, count: count * stride, indices: &mesh.indices, layout: &mesh.format, raster: mesh.raster, depth: None };
        if self.material_geometry(&mut enc, dst, false, &mesh.shader, &mesh.combos, mesh.blend, &mesh.constants, &textures, engine, geometry, FORMAT, None) {
            self.report.material_draws += 1;
        }
        self.submit(enc, query);
    }

    /// HDR scenes: bloom of `scene` (floating point) through `levels` (half size, quarter…),
    /// then the result brought to the screen's range into `target`, as the engine's
    /// `hdr_downsample` / `hdr_upsample` / `combine_hdr` passes do.
    fn bloom_and_combine(&mut self, s: &crate::scene3d::Scene3d, scene: &Target, levels: &[Target], target: &Target) {
        let quad = fullscreen();
        let (mut enc, query) = self.encoder();
        let texel = |t: &Target| [1.0 / t.size.0 as f32, 1.0 / t.size.1 as f32];
        let mut bloomed = false;
        if let (Some(b), false) = (s.bloom, levels.is_empty()) {
            let knee = (b.threshold * b.feather).max(1e-4);
            let mut consts = BTreeMap::new();
            // Each level adds the smaller ones (× scatter): the sum is brought back to one level's weight.
            let levels_weight: f32 = (0..levels.len()).map(|k| b.scatter.powi(k as i32)).sum();
            let strength = b.strength / levels_weight.max(1.0) * std::env::var("WALLORA_BLOOM_SUM").map_or(1.0, |_| levels_weight.max(1.0));
            consts.insert("bloomstrength".to_string(), Json::from(strength));
            consts.insert("blend".to_string(), Json::from(format!("{} {} {} {}", b.threshold, b.threshold - knee, 2.0 * knee, 0.25 / knee)));
            consts.insert("bloomtint".to_string(), Json::from(format!("{} {} {}", b.tint[0], b.tint[1], b.tint[2])));
            consts.insert("scatter".to_string(), Json::from(b.scatter));
            // Down: the first pass keeps what is brighter than the threshold.
            let mut src = scene;
            for (i, dst) in levels.iter().enumerate() {
                let [tx, ty] = texel(src);
                let mut engine = self.engine();
                engine.insert("g_RenderVar0".into(), vec![-tx, -ty, tx, ty]);
                let combos = if i == 0 { BTreeMap::from([("BLOOM".to_string(), 1)]) } else { BTreeMap::new() };
                let textures = BTreeMap::from([(0, src.bound())]);
                self.material(&mut enc, &dst.view, true, "hdr_downsample", &combos, Blend::Normal, &consts, &textures, engine, &quad, dst.format, None);
                src = dst;
            }
            // Up: each level adds the smaller one, spread by `scatter`.
            for i in (0..levels.len() - 1).rev() {
                let [tx, ty] = texel(&levels[i + 1]);
                let mut engine = self.engine();
                engine.insert("g_RenderVar0".into(), vec![-0.5 * tx, -0.5 * ty, 0.5 * tx, 0.5 * ty]);
                let combos = BTreeMap::from([("UPSAMPLE".to_string(), 1)]);
                let textures = BTreeMap::from([(0, levels[i + 1].bound())]);
                self.material(&mut enc, &levels[i].view, false, "hdr_downsample", &combos, Blend::Additive, &consts, &textures, engine, &quad, levels[i].format, None);
            }
            bloomed = true;
        }
        let mut textures = BTreeMap::from([(0, scene.bound())]);
        let mut engine = self.engine();
        if bloomed {
            textures.insert(1, levels[0].bound());
            engine.insert("g_TexelSize".into(), texel(&levels[0]).to_vec());
        } else {
            // No bloom: a black second texture adds nothing.
            textures.insert(1, self.black.clone());
        }
        engine.insert("g_RenderVar0".into(), vec![1.0, 0.0, 0.0, 0.0]);
        // Written as is (the target is not sRGB), clamped to the screen's range.
        let combos = BTreeMap::from([("LINEAR".to_string(), 1)]);
        if !self.material(&mut enc, &target.view, true, "combine_hdr", &combos, Blend::Normal, &BTreeMap::new(), &textures, engine, &quad, target.format, None) {
            self.report.error("combine_hdr: HDR scene not brought back to the screen".into());
        }
        self.submit(enc, query);
    }

    /// The shadow pipeline for a vertex stride in bytes (mesh layouts vary) and its bind group
    /// layout.
    fn shadow_pipeline(&mut self, stride: u64) -> &(wgpu::RenderPipeline, wgpu::BindGroupLayout) {
        const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
        let gpu = self.gpu;
        self.shadow_pipelines.entry(stride).or_insert_with(|| {
            let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shadow"), source: wgpu::ShaderSource::Wgsl(SHADOW_WGSL.into()) });
            let bind = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                }],
            });
            let pl = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bind)], immediate_size: 0 });
            let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow"),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x3] })],
                },
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: SHADOW_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            });
            (pipeline, bind)
        })
    }

    /// Renders the scene's opaque meshes into the shadow map of the shadow-casting directional
    /// light (linear depth, seen through the light's clip matrix), and returns the bound to sample.
    fn render_shadow(&mut self, s: &crate::scene3d::Scene3d, matrix: &crate::scene3d::Mat4) -> Bound {
        const SHADOW_SIZE: u32 = 1024;
        const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
        let gpu = self.gpu;
        let target = self.shadow.as_ref().filter(|(t, _)| t.size == (SHADOW_SIZE, SHADOW_SIZE));
        let target = match target {
            Some((t, _)) => t.clone(),
            None => {
                let texture = self.needed_target(SHADOW_SIZE, SHADOW_SIZE, SHADOW_FORMAT);
                let depth = gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("shadow depth"),
                    size: wgpu::Extent3d { width: SHADOW_SIZE, height: SHADOW_SIZE, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                let depth_view = depth.create_view(&Default::default());
                self.shadow = Some((texture.clone(), depth_view));
                texture
            }
        };
        let (depth, _) = self.shadow.as_ref().map(|(_, d)| (d.clone(), ())).expect("shadow target");
        // The shadow WGSL multiplies `mx.light * mx.model * v`: column-major as written, no
        // transpose (unlike the engine shaders' row-vector `mul(v, M)`).
        let (mut enc, query) = self.encoder();
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for mesh in &s.meshes {
                if mesh.blend != crate::layers::Blend::Normal || !mesh.raster.depth_write {
                    continue;
                }
                let floats: usize = mesh.format.iter().map(|a| a.floats()).sum();
                let count = mesh.vertices.len().checked_div(floats).unwrap_or(0);
                if count == 0 || mesh.indices.iter().any(|&i| i as usize >= count) {
                    continue;
                }
                // One pipeline per vertex stride: a mesh drawn with another one's layout reads its
                // neighbours' floats as positions — silently, with no wgpu error, and the map is
                // then wrong.
                let (pipeline, layout) = self.shadow_pipeline((floats * 4) as u64);
                p.set_pipeline(pipeline);
                // The light matrix is shared, the model matrix per mesh: one small buffer per draw.
                let mut both = matrix.to_vec();
                both.extend_from_slice(&mesh.model);
                let buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&both),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
                });
                p.set_bind_group(0, &bind, &[]);
                p.set_vertex_buffer(0, gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&mesh.vertices[..]),
                    usage: wgpu::BufferUsages::VERTEX,
                }).slice(..));
                let mut idx = mesh.indices.to_vec();
                if idx.len() % 2 == 1 {
                    idx.push(0);
                }
                p.set_index_buffer(gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&idx),
                    usage: wgpu::BufferUsages::INDEX,
                }).slice(..), wgpu::IndexFormat::Uint16);
                p.draw_indexed(0..mesh.indices.len() as u32, 0, 0..1);
            }
        }
        self.submit(enc, query);
        Bound { view: target.view.clone(), size: target.size, image: target.size, clamp: true, nominal: None }
    }

    /// The 3D pass: models with depth, lit by the scene's directional lights. An orthogonal scene
    /// with `perspective: true` layers keeps what the flat pass painted (`no_clear`).
    fn draw_scene3d(&mut self, s: &crate::scene3d::Scene3d, meshes: &[crate::layers::MeshDraw], target: &Target, depth: &wgpu::TextureView, clear_depth: bool) {
        {
            let (mut enc, query) = self.encoder();
            let load = if s.no_clear { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color { r: s.clear[0] as f64, g: s.clear[1] as f64, b: s.clear[2] as f64, a: 1.0 }) };
            drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    // The slices of an orthogonal scene's perspective layers share one depth
                    // buffer, cleared once per frame: clearing it at each slice let a far layer
                    // drawn later cover a near one drawn before it.
                    depth_ops: Some(wgpu::Operations { load: if clear_depth { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            }));
            self.submit(enc, query);
        }
        let mut base = self.engine();
        base.insert("g_ViewProjectionMatrix".into(), transpose(&s.view_projection).to_vec());
        base.insert("g_EyePosition".into(), s.eye.to_vec());
        base.insert("g_LightAmbientColor".into(), s.ambient.to_vec());
        base.insert("g_LightSkylightColor".into(), s.skylight.to_vec());
        base.insert("g_LDirectional_Color".into(), s.lights.iter().flat_map(|(_, c)| [c[0], c[1], c[2], 1.0]).collect());
        base.insert("g_LDirectional_Direction".into(), s.lights.iter().flat_map(|(d, _)| [d[0], d[1], d[2], 0.0]).collect());
        // Point lights: colour rgb + exponent in w, origin xyz + radius in w (see lighting_v1).
        base.insert("g_LPoint_Color".into(), s.point.iter().flat_map(|(_, c, _, e)| [c[0], c[1], c[2], *e]).collect());
        base.insert("g_LPoint_Origin".into(), s.point.iter().flat_map(|(o, _, r, _)| [o[0], o[1], o[2], *r]).collect());
        // Spot lights: colour rgb + radius in w, origin xyz + inner cone cosine in w, direction
        // xyz + outer cone cosine in w, then (radius, exponent) again in their own array.
        base.insert("g_LSpot_Color".into(), s.spot.iter().flat_map(|l| [l.color[0], l.color[1], l.color[2], l.radius]).collect());
        base.insert("g_LSpot_Origin".into(), s.spot.iter().flat_map(|l| [l.origin[0], l.origin[1], l.origin[2], l.inner]).collect());
        base.insert("g_LSpot_Direction".into(), s.spot.iter().flat_map(|l| [l.direction[0], l.direction[1], l.direction[2], l.outer]).collect());
        base.insert("g_LSpot_Param".into(), s.spot.iter().flat_map(|l| [l.radius, l.exponent, 0.0, 0.0]).collect());
        let shadow_bound = s.shadow.as_ref().map(|(_, clip, lookup)| {
            base.insert("g_ShadowMatrix".into(), lookup.to_vec());
            self.render_shadow(s, clip)
        });
        let (mut enc, query) = self.encoder();
        for mesh in meshes {
            let stride: usize = mesh.format.iter().map(|a| a.floats()).sum();
            let count = mesh.vertices.len().checked_div(stride).unwrap_or(0);
            if count == 0 || mesh.indices.iter().any(|&i| i as usize >= count) {
                self.report.error(format!("{}: model indices out of range", mesh.name));
                continue;
            }
            let mut engine = base.clone();
            engine.insert("g_ModelMatrix".into(), transpose(&mesh.model).to_vec());
            engine.insert("g_ModelViewProjectionMatrix".into(), transpose(&mat_mul(&s.view_projection, &mesh.model)).to_vec());
            // The layer's tint, as the flat pass gives it: the engine's image shaders multiply
            // their texture by `g_Color4` (the vertex colour is theirs only with VERTEXCOLOR),
            // and without it an image layer of a 3D scene drew nothing at all.
            engine.insert("g_Color4".into(), mesh.color.to_vec());
            engine.insert("g_Color".into(), mesh.color[..3].to_vec());
            engine.insert("g_Alpha".into(), vec![mesh.color[3]]);
            // Row-vector shaders: the normal matrix transposed.
            let n = crate::scene3d::normal_matrix(&mesh.model);
            engine.insert("g_NormalModelMatrix".into(), vec![n[0], n[3], n[6], n[1], n[4], n[7], n[2], n[5], n[8]]);
            let mut textures = BTreeMap::new();
            for &(slot, i) in &mesh.textures {
                textures.insert(slot, self.images[i].clone());
            }
            for (slot, name) in &mesh.targets {
                if let Some(b) = self.target_texture(name) {
                    textures.insert(*slot, b);
                }
            }
            let mut combos = mesh.combos.clone();
            combos.insert("WALLORA_DIRECTIONAL".into(), s.lights.len() as i64);
            combos.insert("WALLORA_POINT".into(), s.point.len() as i64);
            combos.insert("WALLORA_SPOT".into(), s.spot.len() as i64);
            combos.insert("WALLORA_SHADOW".into(), s.shadow.as_ref().map_or(0, |(i, _, _)| *i as i64 + 1));
            if let Some(b) = &shadow_bound {
                textures.insert(7, b.clone());
            }
            let geometry = Geometry::Mesh { vertices: &mesh.vertices, count: count * stride, indices: &mesh.indices, layout: &mesh.format, raster: mesh.raster, depth: Some(depth) };
            if self.material_geometry(&mut enc, &target.view, false, &mesh.shader, &combos, mesh.blend, &mesh.constants, &textures, engine, geometry, target.format, None) {
                self.report.material_draws += 1;
            }
        }
        self.submit(enc, query);
        for batch in &s.sprites {
            self.draw_sprites3d(batch, target, depth);
        }
    }

    /// Draws the 3D particle billboards after the meshes: depth-tested, not written (translucent
    /// particles never punch holes in each other or in the models behind them).
    fn draw_sprites3d(&mut self, batch: &crate::scene3d::SpriteBatch, target: &Target, depth: &wgpu::TextureView) {
        if batch.sprites.is_empty() {
            return;
        }
        let index = match batch.blend {
            Blend::Normal => 0,
            Blend::Additive => 2,
            _ => 1,
        };
        let pipeline = {
            let list = self.sprite3d.entry(target.format).or_insert_with(|| {
                let d = &self.gpu.device;
                let layout = self.simple_pipeline_layout.clone();
                let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("sprite3d"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
                let pipeline = |blend: Blend| {
                    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some("sprite3d"),
                        layout: Some(&layout),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("vs3d"),
                            compilation_options: Default::default(),
                            buffers: &[Some(wgpu::VertexBufferLayout {
                                array_stride: std::mem::size_of::<Sprite3dVertex>() as u64,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4],
                            })],
                        },
                        primitive: Default::default(),
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: DEPTH_FORMAT,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(wgpu::CompareFunction::LessEqual),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: Default::default(),
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some("fs"),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState { format: target.format, blend: blend_state(blend), write_mask: wgpu::ColorWrites::ALL })],
                        }),
                        multiview_mask: None,
                        cache: None,
                    })
                };
                [pipeline(Blend::Normal), pipeline(Blend::Translucent), pipeline(Blend::Additive)]
            });
            list[index].clone()
        };
        let mut verts = Vec::with_capacity(batch.sprites.len() * 6);
        for sp in &batch.sprites {
            let [u0, v0, u1, v1] = sp.uv;
            let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
            let v = |i: usize| Sprite3dVertex { clip: sp.corners[i], uv: uvs[i], color: sp.color };
            verts.extend_from_slice(&[v(0), v(1), v(2), v(0), v(2), v(3)]);
        }
        let d = &self.gpu.device;
        let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let bound = &self.images[batch.image];
        let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.simple_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&bound.view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(self.sampler_for(bound)) },
            ],
        });
        let (mut enc, query) = self.encoder();
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            p.set_pipeline(&pipeline);
            p.set_bind_group(0, &bg, &[]);
            p.set_vertex_buffer(0, vb.slice(..));
            p.draw(0..verts.len() as u32, 0..1);
        }
        self.submit(enc, query);
        self.report.particle_sprites += batch.sprites.len();
    }

    /// One effect pass, with the reason if it could not be drawn.
    #[allow(clippy::too_many_arguments)]
    fn effect_pass(&mut self, p: &EffectPass, fbos: &HashMap<String, Target>, input: &Target, output: &Target, layer: i64, scene: &Bound) -> Result<(), &'static str> {
        let dst = match &p.target {
            Some(n) => match fbo(fbos, n) {
                Some(t) => t,
                None => return Err("render target missing"),
            },
            None => output,
        };
        if let Some(src) = &p.copy_from {
            // `"command": "copy"`: keeps a history buffer for the next frame (motionblur).
            self.moves.set(true);
            let Some(src) = (if src == "previous" { Some(input) } else { fbo(fbos, src) }) else { return Err("copy source missing") };
            if std::ptr::eq(src, dst) || src.size != dst.size || src.format != dst.format {
                return Err("incompatible copy source and target");
            }
            let (mut enc, query) = self.encoder();
            let size = wgpu::Extent3d { width: src.size.0, height: src.size.1, depth_or_array_layers: 1 };
            enc.copy_texture_to_texture(src.texture.as_image_copy(), dst.texture.as_image_copy(), size);
            self.submit(enc, query);
            return Ok(());
        }
        let mut textures = BTreeMap::new();
        for (&slot, name) in &p.textures {
            let b = if name == "previous" {
                Some(input.bound())
            } else if name == "_rt_FullFrameBuffer" {
                Some(scene.clone())
            } else if let Some(id) = composite_id(name) {
                if id == layer { Some(input.bound()) } else { self.composites.get(&id).map(|t| t.bound()) }
            } else if let Some(t) = fbo(fbos, name) {
                (!std::ptr::eq(t, dst)).then(|| t.bound())
            } else if name.starts_with("_rt_") {
                None
            } else {
                self.named(name)
            };
            if let Some(b) = b {
                textures.insert(slot, b);
            }
        }
        let mut engine = self.engine();
        engine.insert("g_ModelViewProjectionMatrix".into(), IDENTITY.to_vec());
        let (mut enc, query) = self.encoder();
        let ok = self.material(
            &mut enc,
            &dst.view,
            p.blend == Blend::Normal && !dst.keep_contents,
            &p.shader,
            &p.combos,
            p.blend,
            &p.constants,
            &textures,
            engine,
            &fullscreen(),
            dst.format,
            Some((dst.shown_size().0 as f32, dst.shown_size().1 as f32)),
        );
        self.submit(enc, query);
        ok.then_some(()).ok_or("shader refused")
    }

    /// Runs a layer's effects; returns the buffer holding the result (None when the GPU
    /// budget does not hold the buffers: the layer is then drawn without its effects).
    fn run_effects(&mut self, q: &Quad, main: &Target) -> Option<Target> {
        let g = self.gpu;
        // The layer's own size (what the shaders are told), and the buffers' real size.
        let (w, h) = (q.size[0].abs().round().max(1.0) as u32, q.size[1].abs().round().max(1.0) as u32);
        let k = self.effect_scale(q, main);
        let scaled = |n: u32| ((n as f32 * k).round() as u32).max(1);
        let nominal = (k < 1.0).then_some((w, h));
        let (bw, bh) = (scaled(w), scaled(h));
        let mut first = self.target(bw, bh, FORMAT)?;
        let mut second = self.target(bw, bh, FORMAT)?;
        first.nominal = nominal;
        second.nominal = nominal;
        let buffers = [first, second];
        let mut current = 0;
        let (mut enc, mut query) = self.encoder();
        // The scene drawn so far, for composition layers and `_rt_FullFrameBuffer`.
        let scene = self.target(main.size.0, main.size.1, FORMAT)?;
        let extent = wgpu::Extent3d { width: main.size.0, height: main.size.1, depth_or_array_layers: 1 };
        enc.copy_texture_to_texture(main.texture.as_image_copy(), scene.texture.as_image_copy(), extent);
        if q.passthrough && !q.copy_background {
            drop(pass(&mut enc, &buffers[0].view, Some(wgpu::Color::TRANSPARENT)));
            if !q.children.is_empty() {
                // What scripts draw into it is the layer's picture, in its own (centred) space.
                self.submit(enc, query);
                let view = ortho(w as f32, h as f32, true);
                for child in &q.children {
                    self.draw_mesh(child, &buffers[0].view, &view);
                }
                let (e, qq) = self.encoder();
                enc = e;
                query = qq;
            }
        } else if q.passthrough {
            // The part of the scene under the layer (axis-aligned bounds), y down in texture space.
            let (sw, sh) = (self.width as f32, self.height as f32);
            let xs = q.corners.map(|c| c[0]);
            let ys = q.corners.map(|c| c[1]);
            let (x0, x1) = (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max));
            let (y0, y1) = (ys.iter().copied().fold(f32::MAX, f32::min), ys.iter().copied().fold(f32::MIN, f32::max));
            let uv = [x0 / sw, 1.0 - y1 / sh, x1 / sw, 1.0 - y0 / sh];
            self.simple(&mut enc, &scene.view, uv, &buffers[0].view, FULL, [1.0; 4], Blend::Normal, true);
        } else {
            let (src, uv) = self.layer_image(q);
            // A solid layer (shader `flat`) starts the chain from its colour, as the engine draws it.
            let color = if q.shader == "flat" { q.color } else { [1.0; 4] };
            self.simple(&mut enc, &src.view, uv, &buffers[0].view, FULL, color, Blend::Normal, true);
        }
        self.submit(enc, query);
        // The copy is held to the end: a target no one holds goes back to the pool, and the
        // passes below still read it.
        let scene_held = scene;
        let scene = scene_held.bound();
        for chain in &q.effects {
            let mut fbos: HashMap<String, Target> = HashMap::new();
            for f in &chain.fbos {
                let s = f.scale.max(1.0);
                let format = if f.float { FLOAT } else { FORMAT };
                let size = [(bw as f32 / s).round() as u32, (bh as f32 / s).round() as u32]
                    .map(|n| n.clamp(1, g.max_texture));
                let shown = nominal.map(|_| [(w as f32 / s).round() as u32, (h as f32 / s).round() as u32].map(|n| n.max(1)));
                if f.unique {
                    // A unique target belongs to one layer and effect for the life of the renderer.
                    // What it keeps is read by the next frame.
                    self.moves.set(true);
                    let key = (q.id, chain.index, f.name.clone());
                    let stale = self.effect_targets.get(&key).is_none_or(|t| t.size != (size[0], size[1]) || t.format != format);
                    if stale {
                        let target = self.target(size[0], size[1], format);
                        match target {
                            Some(t) => { self.effect_targets.insert(key.clone(), t); }
                            // No room on the GPU: the pass finds no target and is skipped.
                            None => continue,
                        }
                    }
                    if let Some(target) = self.effect_targets.get_mut(&key) {
                        target.keep_contents = true;
                        target.nominal = shown.map(|[x, y]| (x, y));
                        fbos.insert(f.name.clone(), target.clone());
                    }
                } else if let Some(mut target) = self.target(size[0], size[1], format) {
                    target.nominal = shown.map(|[x, y]| (x, y));
                    fbos.insert(f.name.clone(), target);
                }
            }
            for (index, p) in chain.passes.iter().enumerate() {
                let (input, output) = (&buffers[current], &buffers[1 - current]);
                match self.effect_pass(p, &fbos, input, output, q.id, &scene) {
                    Ok(()) => {
                        self.report.effect_passes += 1;
                        if p.target.is_none() {
                            current = 1 - current;
                        }
                    }
                    Err(reason) => {
                        self.report.effect_passes_skipped += 1;
                        if self.assets.is_some_and(Assets::diagnostics_enabled) {
                            self.report.skipped_effects.insert((q.id, chain.file.clone(), index, reason));
                        }
                    }
                }
            }
        }
        drop(scene_held);
        let [a, b] = buffers;
        Some(if current == 0 { a } else { b })
    }

    /// Draws a particle layer: all its sprites in one call, with our textured-quad shader.
    fn draw_sprites(&mut self, q: &Quad, sprites: &[crate::particles::Sprite], target: &Target) {
        let t = std::time::Instant::now();
        let _done = Defer(move || cpu_profile::add(7, t));
        if sprites.is_empty() {
            return;
        }
        let (sw, sh) = (self.width as f32, self.height as f32);
        let mut verts = Vec::with_capacity(sprites.len() * 6);
        for sp in sprites {
            let [u0, v0, u1, v1] = sp.uv;
            let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
            let v = |i: usize| Vertex { pos: [sp.corners[i][0] / sw * 2.0 - 1.0, sp.corners[i][1] / sh * 2.0 - 1.0], uv: uvs[i], color: sp.color };
            verts.extend_from_slice(&[v(0), v(1), v(2), v(0), v(2), v(3)]);
        }
        let d = &self.gpu.device;
        let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.simple_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.images[q.image].view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(self.sampler_for(&self.images[q.image])) },
            ],
        });
        let (mut enc, query) = self.encoder();
        {
            let mut p = pass(&mut enc, &target.view, None);
            p.set_pipeline(&self.simple[q.blend as usize]);
            p.set_bind_group(0, &bg, &[]);
            p.set_vertex_buffer(0, vb.slice(..));
            p.draw(0..verts.len() as u32, 0..1);
        }
        self.submit(enc, query);
        self.report.particle_sprites += sprites.len();
    }

    /// The picture a layer shows before effects: its texture, or its posed puppet drawn flat.
    fn layer_image(&mut self, q: &Quad) -> (Bound, [f32; 4]) {
        let Some(mesh) = &q.puppet else { return (self.images[q.image].clone(), q.uv) };
        if let Some(t) = self.puppets.get(&q.id) {
            return (t.bound(), [0.0, 0.0, 1.0, 1.0]);
        }
        let (w, h) = (q.size[0].max(1.0), q.size[1].max(1.0));
        let k = (4096.0 / w.max(h)).min(1.0);
        let (tw, th) = ((w * k).round().max(1.0) as u32, (h * k).round().max(1.0) as u32);
        let (Some(target), Some(flat)) = (self.target(tw, th, FORMAT), self.target(tw, th, FORMAT)) else {
            // No room on the GPU for the puppet: the layer's own picture is drawn.
            return (self.images[q.image].clone(), q.uv);
        };
        let verts: Vec<Vertex> = mesh
            .indices
            .iter()
            .filter_map(|&i| {
                let p = mesh.positions.get(i as usize)?;
                Some(Vertex { pos: [p[0] / (w / 2.0), p[1] / (h / 2.0)], uv: mesh.uvs[i as usize], color: [1.0; 4] })
            })
            .collect();
        if !verts.is_empty() {
            let d = &self.gpu.device;
            let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
            let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.simple_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.images[q.image].view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(self.sampler_for(&self.images[q.image])) },
                ],
            });
            let (mut enc, query) = self.encoder();
            {
                // The parts are laid one over the other with their transparency: the colour comes
                // out multiplied by the alpha. Placed as it is, the layer would apply its alpha a
                // second time and darken every soft edge (a dark line along an elbow of
                // 3764725758, 2026-12-13): it is divided back out below.
                let mut p = pass(&mut enc, &flat.view, Some(wgpu::Color::TRANSPARENT));
                p.set_pipeline(&self.simple[Blend::Translucent as usize]);
                p.set_bind_group(0, &bg, &[]);
                p.set_vertex_buffer(0, vb.slice(..));
                p.draw(0..verts.len() as u32, 0..1);
            }
            {
                let full = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
                let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
                let v = |i: usize| Vertex { pos: full[i], uv: uvs[i], color: [1.0; 4] };
                let quad = [v(0), v(1), v(2), v(0), v(2), v(3)];
                let vb = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&quad), usage: wgpu::BufferUsages::VERTEX });
                let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.simple_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&flat.view) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.clamp_sampler) },
                    ],
                });
                let mut p = pass(&mut enc, &target.view, Some(wgpu::Color::TRANSPARENT));
                p.set_pipeline(&self.unpremultiply);
                p.set_bind_group(0, &bg, &[]);
                p.set_vertex_buffer(0, vb.slice(..));
                p.draw(0..6, 0..1);
            }
            self.submit(enc, query);
        }
        let b = target.bound();
        // The target is kept: it is still on the GPU until the next frame.
        self.puppets.insert(q.id, target);
        (b, [0.0, 0.0, 1.0, 1.0])
    }

    /// Places a layer in the scene.
    fn draw_layer(&mut self, q: &Quad, target: &Target) {
        if q.meshes.is_empty() && self.refused.contains(&q.image) {
            // The picture does not fit in the GPU budget: the layer is left out, as a layer
            // with an unreadable texture is.
            self.report.refused_layers += 1;
            return;
        }
        if !q.meshes.is_empty() {
            let view = ortho(self.width as f32, self.height as f32, false);
            for mesh in &q.meshes {
                self.draw_mesh(mesh, &target.view, &view);
            }
            return;
        }
        if let Some(sprites) = &q.sprites {
            self.draw_sprites(q, sprites, target);
            return;
        }
        let buffered = self.assets.is_some() && (!q.effects.is_empty() || q.passthrough || q.offscreen || self.referenced.contains(&q.id));
        if q.passthrough && !buffered {
            return;
        }
        let effected = if buffered { self.run_effects(q, target) } else { None };
        if let Some(t) = &effected {
            // The target is kept: it is still on the GPU until the next frame.
            self.composites.insert(q.id, t.clone());
        }
        if q.offscreen {
            return;
        }
        if q.passthrough {
            // Put the processed copy back where it was taken.
            let (sw, sh) = (self.width as f32, self.height as f32);
            let clip = q.corners.map(|[x, y]| [x / sw * 2.0 - 1.0, y / sh * 2.0 - 1.0]);
            let t = effected.as_ref().expect("buffered");
            let (mut enc, query) = self.encoder();
            // The engine's `passthrough` and `composelayer` shaders never read `g_Color`: the layer's
            // colour changes nothing (2370927443: two grey separators darkened the whole scene by half).
            let color = [1.0, 1.0, 1.0, q.color[3]];
            self.simple(&mut enc, &t.view, [0.0, 0.0, 1.0, 1.0], &target.view, clip, color, placed_blend(q), false);
            self.submit(enc, query);
            self.report.material_draws += 1;
            return;
        }
        let (src, uv) = match &effected {
            Some(t) => (t.bound(), [0.0, 0.0, 1.0, 1.0]),
            None => self.layer_image(q),
        };
        let (sw, sh) = (self.width as f32, self.height as f32);
        let [a, b, c, d, tx, ty] = q.transform;
        let model = [a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, tx, ty, 0.0, 1.0];
        let proj = [2.0 / sw, 0.0, 0.0, 0.0, 0.0, 2.0 / sh, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, -1.0, 0.0, 1.0];
        // `flat` ignores its texture: once effects have run on a solid layer, the result (already
        // coloured, see `run_effects`) is drawn as a plain image.
        let flat_effected = effected.is_some() && q.shader == "flat";
        let (shader, color) = if flat_effected { ("genericimage4", [1.0; 4]) } else { (q.shader.as_str(), q.color) };
        let mut engine = self.engine();
        // The shaders compute `mul(v, M)` = v * M: matrices are sent transposed (row-major order).
        engine.insert("g_ModelViewProjectionMatrix".into(), transpose(&mat_mul(&proj, &model)).to_vec());
        engine.insert("g_ModelMatrix".into(), transpose(&model).to_vec());
        engine.insert("g_ViewProjectionMatrix".into(), transpose(&proj).to_vec());
        engine.insert("g_Color4".into(), color.to_vec());
        engine.insert("g_Color".into(), color[..3].to_vec());
        engine.insert("g_Alpha".into(), vec![color[3]]);
        let (hw, hh) = (q.size[0] / 2.0, q.size[1] / 2.0);
        // Sprite-sheet shaders (combo SPRITESHEET) place the frame themselves from these uniforms,
        // with texture coordinates over the whole quad.
        // After effects the source is the effect buffer holding the current frame alone (uv
        // 0..1): the frame placement becomes the identity, else the shader would read one texel
        // (1444077782 rain: light rectangles over the road).
        let sprite = q.combos.iter().any(|(k, &v)| k.eq_ignore_ascii_case("spritesheet") && v != 0);
        let [u0, v0, u1, v1] = if sprite {
            engine.insert("g_Texture0Translation".into(), vec![uv[0], uv[1]]);
            engine.insert("g_Texture0Rotation".into(), vec![uv[2] - uv[0], 0.0, 0.0, uv[3] - uv[1]]);
            [0.0, 0.0, 1.0, 1.0]
        } else {
            uv
        };
        let corner = |x: f32, y: f32, u: f32, v: f32| MatVertex { position: [x, y, 0.0], texcoord: [u, v], color: [1.0; 4] };
        let verts = [corner(-hw, -hh, u0, v1), corner(hw, -hh, u1, v1), corner(hw, hh, u1, v0), corner(-hw, -hh, u0, v1), corner(hw, hh, u1, v0), corner(-hw, hh, u0, v0)];
        let mut textures = BTreeMap::new();
        textures.insert(0, src.clone());
        for &(slot, i) in &q.textures {
            textures.insert(slot, self.images[i].clone());
        }
        let (mut enc, query) = self.encoder();
        // Blend modes read the scene drawn so far (`_rt_FullFrameBuffer`): give them a copy of it.
        let _scene_copy;
        if q.combos.get("BLENDMODE").is_some_and(|&m| m != 0) {
            // The copy of the scene is always made: the blend mode reads it.
            let copy = self.needed_target(target.size.0, target.size.1, FORMAT);
            let size = wgpu::Extent3d { width: target.size.0, height: target.size.1, depth_or_array_layers: 1 };
            enc.copy_texture_to_texture(target.texture.as_image_copy(), copy.texture.as_image_copy(), size);
            textures.insert(4, copy.bound());
            _scene_copy = copy;
        }
        let blend = placed_blend(q);
        if self.material(&mut enc, &target.view, false, shader, &q.combos, blend, &q.constants, &textures, engine, &verts, FORMAT, None) {
            self.report.material_draws += 1;
        } else {
            let clip = q.corners.map(|[x, y]| [x / sw * 2.0 - 1.0, y / sh * 2.0 - 1.0]);
            self.simple(&mut enc, &src.view, uv, &target.view, clip, color, blend, false);
            self.report.fallback_draws += 1;
        }
        self.submit(enc, query);
    }
}


/// Renders frame after frame, keeping pipelines, compiled materials and uploaded pictures.
pub struct Renderer<'a> {
    /// Times each layer (slower: waits for the GPU after every layer).
    pub profile: bool,
    frame: Frame<'a>,
    target: Option<Target>,
    /// Depth buffer of 3D scenes, the size of the target.
    depth: Option<(wgpu::TextureView, (u32, u32))>,
    /// HDR 3D scenes: the floating point scene and its bloom levels (half size, quarter…).
    hdr: Option<(Target, Vec<Target>)>,
    blits: HashMap<wgpu::TextureFormat, (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
    /// The part of the picture the screen shows (moved and zoomed by the user); the centred
    /// largest rectangle until it is set.
    framing: wallora_scene::framing::Frame,
    layout: wallora_scene::framing::Layout,
    source_size: (u32, u32),
}

/// The shadow pass: world-space positions through the light's matrix, linear depth (0..1) written
/// to the RGBA16-float map the lighting code PCF-samples (slot 7).
const SHADOW_WGSL: &str = r"
struct Matrices { light: mat4x4<f32>, model: mat4x4<f32> };
@group(0) @binding(0) var<uniform> mx: Matrices;
struct SOut { @builtin(position) pos: vec4<f32>, @location(0) d: f32 };
@vertex fn vs(@location(0) p: vec3<f32>) -> SOut {
    var o: SOut;
    o.pos = mx.light * mx.model * vec4<f32>(p, 1.0);
    o.d = o.pos.z / o.pos.w;
    return o;
}
@fragment fn fs(i: SOut) -> @location(0) vec4<f32> { return vec4<f32>(i.d, i.d, i.d, 1.0); }
";

const BLIT_WGSL: &str = r"
struct Crop { rect: vec4<f32>, ambient: vec4<f32>, color: vec4<f32> };
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> crop: Crop;
struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = crop.rect.xy + vec2<f32>(p.x, 1.0 - p.y) * crop.rect.zw;
    return o;
}
@fragment fn fs(i: Out) -> @location(0) vec4<f32> {
    if (all(i.uv >= vec2<f32>(0.0)) && all(i.uv <= vec2<f32>(1.0))) {
        return vec4<f32>(textureSampleLevel(tex, samp, i.uv, 0.0).rgb, 1.0);
    }
    if (crop.color.a > 0.0) {
        return crop.color;
    }
    // Sample a centered cover copy only in the bands. A weighted 5x5 kernel
    // uses the same radius in screen pixels on both axes.
    let screen = (i.uv - crop.rect.xy) / crop.rect.zw;
    let uv = crop.ambient.xy + screen * crop.ambient.zw;
    let dims = vec2<f32>(textureDimensions(tex));
    let step = 0.035 * min(dims.x, dims.y) / dims;
    var sum = vec3<f32>(0.0);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let weight = f32((3 - abs(x)) * (3 - abs(y)));
            sum += weight * textureSampleLevel(tex, samp, uv + vec2<f32>(f32(x), f32(y)) * step, 0.0).rgb;
        }
    }
    return vec4<f32>(sum / 81.0, 1.0);
}
";

impl<'a> Renderer<'a> {
    pub fn new(gpu: &'a Gpu, assets: Option<&'a Assets>) -> Self {
        Self { profile: false, frame: Frame::new(gpu, assets), target: None, depth: None, hdr: None, blits: HashMap::new(), framing: wallora_scene::framing::Frame::CENTRED, layout: Default::default(), source_size: (1, 1) }
    }

    pub fn enable_timing(&mut self) {
        self.frame.timing = crate::timing::GpuTiming::new(self.frame.gpu.device());
    }

    /// WALLORA_CPU_PROFILE: prints the CPU time of the draw path by section, per frame drawn.
    pub fn print_cpu_profile(&self) {
        cpu_profile::print(self.frame.frame_no);
    }

    /// A shader of the wallpaper reads the cursor (seen once drawn).
    pub fn reads_pointer(&self) -> bool {
        self.frame.reads_pointer.get()
    }

    /// The last frame drawn reads the time or keeps a picture for the next one: drawn
    /// again from the same layers, it may give another picture.
    pub fn moves_by_itself(&self) -> bool {
        self.frame.moves.get()
    }

    /// The last frame drawn reads the sound spectrum.
    pub fn reads_audio(&self) -> bool {
        self.frame.reads_audio.get()
    }

    /// Everything the picture of `layers` drawn at `size` and shown at `shown` depends on, as
    /// one number; `None` when it changes by itself (time, history, particles…). Two frames
    /// with the same key give the same pixels: the second needs not be drawn nor presented.
    /// Read after `set_pointer` and `set_audio`, with the flags of the frame drawn last.
    pub fn still_key(&self, layers: &Layers, size: (u32, u32), shown: (u32, u32)) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        if self.moves_by_itself() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        crate::still::layers_key(layers)?.hash(&mut h);
        (size, shown).hash(&mut h);
        format!("{:?}{:?}", self.framing, self.layout).hash(&mut h);
        // Always: besides `g_PointerPosition`, the pointer reaches the shaders as
        // `g_ParallaxPosition`. A still picture is drawn again only while the pointer moves.
        self.frame.pointer.iter().chain(&self.frame.pointer_last).for_each(|v| v.to_bits().hash(&mut h));
        if self.reads_audio() {
            for (name, values) in &self.frame.audio {
                name.hash(&mut h);
                values.iter().for_each(|v| v.to_bits().hash(&mut h));
            }
        }
        Some(h.finish())
    }

    pub fn take_gpu_ms(&mut self) -> Option<f64> {
        self.frame.timing.as_mut()?.take_ms(self.frame.gpu.device(), self.frame.gpu.queue())
    }

    /// The cover transform used by both the screen blit and the report.
    pub fn cover(&self, surface: (u32, u32)) -> Option<crate::diagnostics::Cover> {
        let target = self.target.as_ref()?;
        let size = if self.layout.mode == wallora_scene::framing::Mode::Center { self.source_size } else { target.size };
        Some(crate::diagnostics::Cover::placed(size, surface, self.framing, self.layout.mode))
    }

    pub fn layout(&self) -> wallora_scene::framing::Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: wallora_scene::framing::Layout) {
        self.layout = layout;
    }

    /// The GNOME fallback still must include the same margins as the live view.
    pub fn presented_snapshot(&mut self, size: (u32, u32)) -> Option<(Vec<u8>, u32, u32)> {
        self.target.as_ref()?;
        let gpu = self.frame.gpu;
        if size.0 == 0 || size.1 == 0 || size.0.max(size.1) > gpu.max_texture {
            return None;
        }
        let output = gpu.target_as(size.0, size.1, FORMAT);
        self.present(&output.view, FORMAT, size);
        Some((gpu.read(&output), size.0, size.1))
    }

    /// Chooses the part of the picture the screen shows (see `wallora_scene::framing`).
    pub fn set_framing(&mut self, frame: wallora_scene::framing::Frame) {
        self.framing = frame.usable();
    }

    /// The framing the screen shows the picture with.
    pub fn framing(&self) -> wallora_scene::framing::Frame {
        self.framing
    }

    /// Pointer for the next frame, 0..1 from the top left (None: centre).
    pub fn set_pointer(&mut self, p: Option<[f32; 2]>) {
        self.frame.pointer_last = self.frame.pointer;
        // As Wallpaper Engine gives it: 0..1 from the top left. The engine's own shaders turn it
        // into clip space with `g_PointerPosition * vec2(2, -2) - vec2(1, -1)` (pointertrack, in
        // BMO 1339930969): y grows downwards. It used to be given y up, which put the X-ray
        // spot, the cursor ripples and the eyes that follow the cursor upside down.
        self.frame.pointer = p.unwrap_or([0.5, 0.5]);
    }

    /// Audio spectrum for the next frames: `(uniform name, values)` pairs.
    pub fn set_audio(&mut self, uniforms: Vec<(String, Vec<f32>)>) {
        self.frame.audio = uniforms;
    }

    /// Copies the last rendered picture to the surface using its output layout.
    pub fn present(&mut self, view: &wgpu::TextureView, format: wgpu::TextureFormat, size: (u32, u32)) {
        let gpu = self.frame.gpu;
        let Some(target) = self.target.as_ref() else { return };
        let Some(cover) = self.cover(size) else { return };
        let d = &gpu.device;
        let (pipeline, layout) = self.blits.entry(format).or_insert_with(|| {
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("blit"), source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()) });
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                        count: None,
                    },
                ],
            });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("blit"),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            (pipeline, layout)
        });
        let ambient = crate::diagnostics::Cover::new(target.size, size).uv;
        let color = match (self.layout.mode, self.layout.color) {
            (wallora_scene::framing::Mode::Fit, None) => [0.0; 4],
            (wallora_scene::framing::Mode::Fit, Some([r, g, b])) => [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0],
            _ => [0.0, 0.0, 0.0, 1.0],
        };
        let rect = [cover.uv, ambient, color];
        let buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&rect), usage: wgpu::BufferUsages::UNIFORM });
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&target.view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: buf.as_entire_binding() },
            ],
        });
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut p = pass(&mut enc, view, Some(wgpu::Color::BLACK));
            p.set_pipeline(pipeline);
            p.set_bind_group(0, &bind, &[]);
            p.draw(0..3, 0..1);
        }
        gpu.flush();
        gpu.queue.submit([enc.finish()]);
    }

    /// Draws `layers` at `time` into an RGBA8 picture of `width` × `height`; returns its view.
    /// The last rendered picture (RGBA, before `present` crops and stretches it), and its size.
    pub fn snapshot(&self) -> Option<(Vec<u8>, u32, u32)> {
        let t = self.target.as_ref()?;
        Some((self.frame.gpu.read(t), t.size.0, t.size.1))
    }

    pub fn render(&mut self, layers: &Layers, width: u32, height: u32, time: f32) -> (&wgpu::TextureView, &Report) {
        let gpu = self.frame.gpu;
        self.source_size = (layers.width, layers.height);
        if self.target.as_ref().is_none_or(|t| t.size != (width, height)) {
            // The screen's own picture is always made: nothing could be drawn without it.
            self.target = Some(self.frame.needed_target(width, height, FORMAT));
        }
        let target = self.target.as_ref().expect("target");
        self.frame.begin(layers, time);
        let [r, g, b] = layers.clear.map(f64::from);
        let (mut enc, query) = self.frame.encoder();
        drop(pass(&mut enc, &target.view, Some(wgpu::Color { r, g, b, a: 1.0 })));
        self.frame.submit(enc, query);
        // `perspective: true` layers of a flat scene stand among its flat layers: each is drawn
        // right before the first flat layer the scene lists after it.
        let among = layers.scene3d.as_ref().filter(|s| s.no_clear);
        let mut pending = among.map_or(&[][..], |s| s.meshes.as_slice());
        // The depth buffer is cleared by the first perspective slice of the frame, and read back
        // by the next ones (the flat layers in between do not touch it).
        let mut depth_cleared = false;
        for q in &layers.quads {
            let split = pending.partition_point(|m| m.order < q.object_index);
            if split > 0 {
                let (now, rest) = pending.split_at(split);
                pending = rest;
                let depth = Self::depth_view(&mut self.depth, gpu, target.size, &self.frame.vram);
                self.frame.draw_scene3d(among.expect("a flat scene's perspective layers"), now, target, &depth, !depth_cleared);
                depth_cleared = true;
            }
            let t = std::time::Instant::now();
            self.frame.draw_layer(q, target);
            // A layer with effects is sent at once: the GPU runs the work of other programs
            // (a game) between two of ours, instead of waiting for a whole frame of ours.
            if !q.effects.is_empty() {
                gpu.flush();
            }
            if self.profile {
                let cpu = t.elapsed().as_secs_f64() * 1000.0;
                gpu.flush();
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
                self.frame.report.layer_ms.push((q.name.clone(), cpu, t.elapsed().as_secs_f64() * 1000.0));
            }
        }
        if !pending.is_empty() {
            let depth = Self::depth_view(&mut self.depth, gpu, target.size, &self.frame.vram);
            self.frame.draw_scene3d(among.expect("a flat scene's perspective layers"), pending, target, &depth, !depth_cleared);
        }
        if let Some(s) = layers.scene3d.as_ref().filter(|s| !s.no_clear) {
            let size = target.size;
            let depth = Self::depth_view(&mut self.depth, gpu, size, &self.frame.vram);
            if s.hdr {
                let levels = s.bloom.map_or(0, |b| b.iterations) as usize;
                if self.hdr.as_ref().is_none_or(|(t, l)| t.size != size || l.len() != levels) {
                    let scene = self.frame.needed_target(size.0, size.1, HDR_FORMAT);
                    let mut list = Vec::new();
                    let (mut w, mut h) = size;
                    for _ in 0..levels {
                        (w, h) = ((w / 2).max(1), (h / 2).max(1));
                        list.push(self.frame.needed_target(w, h, HDR_FORMAT));
                    }
                    self.hdr = Some((scene, list));
                }
                let (scene, levels) = self.hdr.as_ref().expect("hdr targets");
                self.frame.draw_scene3d(s, &s.meshes, scene, &depth, true);
                self.frame.bloom_and_combine(s, scene, levels, target);
            } else {
                self.frame.draw_scene3d(s, &s.meshes, target, &depth, true);
            }
        }
        gpu.flush();
        if let Some(timing) = &mut self.frame.timing {
            timing.finish_frame(gpu.device(), gpu.queue());
        }
        (&target.view, &self.frame.report)
    }

    /// The depth buffer of the 3D passes, the size of the target (made again when it changes).
    fn depth_view(depth: &mut Option<(wgpu::TextureView, (u32, u32))>, gpu: &Gpu, size: (u32, u32), vram: &Meter) -> wgpu::TextureView {
        if depth.as_ref().is_none_or(|d| d.1 != size) {
            // The depth buffer is always made: the 3D passes cannot do without it.
            if let Some((_, old)) = depth.as_ref() {
                vram.give_back(old.0 as u64 * old.1 as u64 * 4);
            }
            vram.force(size.0 as u64 * size.1 as u64 * 4);
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            *depth = Some((texture.create_view(&Default::default()), size));
        }
        depth.as_ref().expect("depth").0.clone()
    }
}

/// The one guard every GPU-backed test goes through (unit tests in this
/// crate, integration tests under `tests/`): a missing adapter is only
/// tolerated when the skip is asked for explicitly (`WALLORA_ALLOW_GPU_SKIP=1`,
/// as `tools/check-all.sh` sets — it then enumerates every test target that
/// calls this function by grepping the sources, so a new GPU test file
/// inherits the dedicated `GPU-tests` line without touching the script).
/// Without the flag a missing adapter panics, so a green run can never hide
/// an untested renderer.
#[doc(hidden)]
pub fn gpu_or_skip() -> Option<Gpu> {
    match Gpu::new() {
        Ok(gpu) => Some(gpu),
        Err(_) if std::env::var_os("WALLORA_ALLOW_GPU_SKIP").as_deref() == Some(std::ffi::OsStr::new("1")) => {
            println!("GPU tests skipped (no adapter)");
            None
        }
        Err(err) => panic!("no wgpu adapter ({err}): this GPU test would pass without proving anything; set WALLORA_ALLOW_GPU_SKIP=1 to skip it explicitly"),
    }
}

/// The guard every test that needs Wallpaper Engine's own shaders goes through: the assets
/// folder (`WALLORA_ASSETS`, or `~/.local/share/wallora/assets`) must hold `need`, or the skip
/// must be asked for explicitly (`WALLORA_ALLOW_ASSET_SKIP=1`, as `tools/check-all.sh` sets — its
/// `GPU-tests` step then reports the skip as its own line). Without the flag a missing assets
/// folder panics, so a green run can never hide an untested engine-material path.
#[doc(hidden)]
pub fn we_assets_or_skip(need: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("WALLORA_ASSETS").map(std::path::PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".local/share/wallora/assets")));
    match path.filter(|p| p.join(need).exists()) {
        Some(p) => Some(p),
        None if std::env::var_os("WALLORA_ALLOW_ASSET_SKIP").as_deref() == Some(std::ffi::OsStr::new("1")) => {
            println!("Wallpaper Engine assets tests skipped (no assets)");
            None
        }
        None => panic!("no Wallpaper Engine assets ({need} missing): this test would pass without proving anything; set WALLORA_ALLOW_ASSET_SKIP=1 to skip it explicitly"),
    }
}

/// Runs a closure when dropped (profiling of functions with several returns).
struct Defer<F: FnMut()>(F);
impl<F: FnMut()> Drop for Defer<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Times the end of a material draw (encoding), when dropped.
struct Encode(std::time::Instant);
impl Drop for Encode {
    fn drop(&mut self) {
        cpu_profile::add(4, self.0);
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;
    use crate::diagnostics::Cover;

    #[test]
    fn covered_layer_bounds_match_the_blitted_image() {
        let Some(gpu) = gpu_or_skip() else { return; };
        let assets = Assets::test_files(&[
            ("models/layer.json", r#"{"material":"materials/layer.json"}"#),
            ("materials/layer.json", r#"{"passes":[{"blending":"normal"}]}"#),
        ], None);
        assets.enable_diagnostics();
        let scene: wallora_scene::Scene = serde_json::from_str(r#"{
            "general":{"orthogonalprojection":{"width":40,"height":20}},
            "objects":[{"id":1,"image":"models/layer.json","origin":"15 10 0","size":"10 6"}]
        }"#).unwrap();
        let layers = Layers::build(&scene, &assets, &wallora_scene::UserValues::new(), 0.0);
        let mut renderer = Renderer::new(&gpu, None);
        renderer.render(&layers, 40, 20, 0.0);
        let output = gpu.target_as(20, 20, FORMAT);
        let cover: Cover = renderer.cover(output.size).unwrap();
        assert_eq!(cover.uv, [0.25, 0.0, 0.5, 1.0]);
        let bounds = layers.pixel_bounds(cover, true)[0].unwrap();
        assert_eq!(bounds.clipped(output.size).unwrap().rect(), [0.0, 7.0, 10.0, 6.0]);
        renderer.present(&output.view, output.format, output.size);
        let pixels = gpu.read(&output);
        for y in 0..20 {
            for x in 0..20 {
                let red = pixels[(y * 20 + x) * 4];
                assert_eq!(red > 127, x < 10 && (7..13).contains(&y), "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn a_framed_screen_shows_the_part_of_the_picture_it_was_given() {
        type Framing = wallora_scene::framing::Frame;
        let Some(gpu) = gpu_or_skip() else { return };
        let assets = Assets::test_files(&[
            ("models/red.json", r#"{"material":"materials/layer.json"}"#),
            ("models/blue.json", r#"{"material":"materials/layer.json"}"#),
            ("materials/layer.json", r#"{"passes":[{"blending":"normal"}]}"#),
        ], None);
        // A red half on the left of the picture, a blue half on its right (40x20).
        let scene: wallora_scene::Scene = serde_json::from_str(r#"{
            "general":{"orthogonalprojection":{"width":40,"height":20}},
            "objects":[
                {"id":1,"image":"models/red.json","origin":"10 10 0","size":"20 20","color":"1 0 0"},
                {"id":2,"image":"models/blue.json","origin":"30 10 0","size":"20 20","color":"0 0 1"}
            ]
        }"#).unwrap();
        let layers = Layers::build(&scene, &assets, &wallora_scene::UserValues::new(), 0.0);
        let mut renderer = Renderer::new(&gpu, None);
        renderer.render(&layers, 40, 20, 0.0);
        // A square screen: the picture is twice as wide as what it shows.
        let output = gpu.target_as(20, 20, FORMAT);
        let framed = |renderer: &mut Renderer, frame: Framing| {
            renderer.set_framing(frame);
            renderer.present(&output.view, output.format, output.size);
            gpu.read(&output)
        };
        let red = |i: usize| i * 4;
        let blue = |i: usize| i * 4 + 2;
        // A pixel on the border of the two halves is a mix of both: what matters is which one wins.
        let is_red = |p: &[u8], i: usize| p[red(i)] as i32 - p[blue(i)] as i32 > 60;
        let is_blue = |p: &[u8], i: usize| p[blue(i)] as i32 - p[red(i)] as i32 > 60;
        let half_red_half_blue = |p: &[u8]| {
            (0..20).all(|y| (0..10).all(|x| is_red(p, y * 20 + x)))
                && (0..20).all(|y| (10..20).all(|x| is_blue(p, y * 20 + x)))
        };

        let pixels = framed(&mut renderer, Framing::CENTRED);
        assert!(half_red_half_blue(&pixels), "the centred frame shows the middle of the picture");
        assert_eq!(renderer.cover(output.size).unwrap().uv, [0.25, 0.0, 0.5, 1.0]);

        let pixels = framed(&mut renderer, Framing { x: 0.0, y: 0.5, zoom: 1.0 });
        assert!((0..400).all(|i| is_red(&pixels, i)), "against the left edge: the red half");
        let cover = renderer.cover(output.size).unwrap();
        assert_eq!(cover.uv, [0.0, 0.0, 0.5, 1.0]);
        // The pointer follows the frame: the screen's bottom right pixel is the picture's middle.
        assert_eq!(cover.unproject([0.0, 0.0]), [0.0, 0.0]);
        assert_eq!(cover.unproject([20.0, 20.0]), [0.5, 1.0]);

        let pixels = framed(&mut renderer, Framing { x: 1.0, y: 0.5, zoom: 1.0 });
        assert!((0..400).all(|i| is_blue(&pixels, i)), "against the right edge: the blue half");

        let pixels = framed(&mut renderer, Framing { x: 0.5, y: 0.5, zoom: 2.0 });
        assert!(half_red_half_blue(&pixels), "twice as close: the middle, twice as large");
        assert_eq!(renderer.cover(output.size).unwrap().uv, [0.375, 0.25, 0.25, 0.5]);

        use wallora_scene::framing::{Layout, Mode};
        renderer.set_layout(Layout { mode: Mode::Fit, color: Some([32, 128, 64]) });
        let (p, _, _) = renderer.presented_snapshot(output.size).unwrap();
        assert_eq!(&p[..4], &[32, 128, 64, 255]);
        assert!(is_red(&p, 205) && is_blue(&p, 215));
        assert_eq!(renderer.cover(output.size).unwrap().unproject([0.0, 5.0]), [0.0, 0.0]);
        renderer.set_layout(Layout { mode: Mode::Fit, color: None });
        let (p, _, _) = renderer.presented_snapshot(output.size).unwrap();
        assert!(p[red(9)] > 10 && p[blue(9)] > 10, "ambient band mixes the two halves");
        assert!(is_red(&p, 205) && is_blue(&p, 215));
        renderer.set_layout(Layout { mode: Mode::Stretch, color: None });
        assert!(half_red_half_blue(&renderer.presented_snapshot(output.size).unwrap().0));
        renderer.set_layout(Layout { mode: Mode::Center, color: None });
        renderer.render(&layers, 80, 40, 0.0);
        assert_eq!(renderer.cover((80, 40)).unwrap().uv, [-0.5, -0.5, 2.0, 2.0]);
        let (p, _, _) = renderer.presented_snapshot((80, 40)).unwrap();
        assert_eq!(&p[..4], &[0, 0, 0, 255]);
        assert!(is_red(&p, 20 * 80 + 21));
        renderer.set_layout(Layout::default());
        assert_eq!(renderer.cover(output.size).unwrap().uv, [0.375, 0.25, 0.25, 0.5]);
    }
}

#[cfg(test)]
mod shadow_tests {
    use super::*;
    use crate::layers::{Blend, MeshDraw};
    use crate::material::Raster;
    use crate::scene3d::{Scene3d, IDENTITY, MODEL_LAYOUT};
    use std::sync::Arc;
    use wallora_scene::VertexAttribute;

    /// An image layer's vertex layout: 16 floats a vertex, against a model's 12.
    const IMAGE_LAYOUT: [VertexAttribute; 5] = [VertexAttribute::Position, VertexAttribute::Normal, VertexAttribute::Tangent, VertexAttribute::Uv, VertexAttribute::Color];

    /// A quad in the plane z = 0 from (x0, y0) to (x1, y1), with `layout` floats a vertex.
    fn quad(name: &str, layout: &[VertexAttribute], x0: f32, y0: f32, x1: f32, y1: f32) -> MeshDraw {
        let floats: usize = layout.iter().map(|a| a.floats()).sum();
        let mut vertices = Vec::new();
        for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
            let mut v = vec![x, y, 0.0];
            v.resize(floats, 0.5);
            vertices.extend_from_slice(&v);
        }
        MeshDraw {
            name: name.into(),
            shader: String::new(),
            combos: BTreeMap::new(),
            blend: Blend::Normal,
            textures: Vec::new(),
            targets: Vec::new(),
            constants: BTreeMap::new(),
            format: layout.to_vec(),
            vertices: Arc::new(vertices),
            indices: Arc::new(vec![0, 1, 2, 0, 2, 3]),
            model: IDENTITY,
            color: [1.0; 4],
            raster: Raster { depth: true, depth_test: true, depth_write: true, cull: 0 },
            order: usize::MAX,
        }
    }

    fn scene(meshes: Vec<MeshDraw>) -> Scene3d {
        Scene3d {
            view_projection: IDENTITY,
            eye: [0.0; 3],
            lights: Vec::new(),
            point: Vec::new(),
            spot: Vec::new(),
            shadow: None,
            ambient: [0.0; 3],
            skylight: [0.0; 3],
            meshes,
            sprites: Vec::new(),
            clear: [0.0; 3],
            no_clear: false,
            hdr: false,
            bloom: None,
        }
    }

    /// The light's clip matrix: x and y in [-2, 2] fill the map, depth 0..1 over z in [-1, 1].
    fn light() -> crate::scene3d::Mat4 {
        let mut m = [0.0; 16];
        m[0] = 0.5;
        m[5] = 0.5;
        m[10] = 0.5;
        m[14] = 0.5;
        m[15] = 1.0;
        m
    }

    /// Whether anything was drawn at (x, y) of the 1024² map: the clear is 1.0, which is 0x3C00 as
    /// a half float.
    fn drawn(map: &[u8], x: usize, y: usize) -> bool {
        let at = 8 * (y * 1024 + x);
        u16::from_le_bytes([map[at], map[at + 1]]) != 0x3C00
    }

    #[test]
    fn every_mesh_is_drawn_with_its_own_vertex_stride() {
        let Some(gpu) = gpu_or_skip() else { return };
        let mut frame = Frame::new(&gpu, None);
        // A model's mesh (12 floats a vertex) on the left, an image layer's (16) on the right. The
        // pass used to draw both with the first one's stride: the second read garbage positions.
        let meshes = vec![
            quad("model", &MODEL_LAYOUT, -2.0, -1.0, -1.0, 1.0),
            quad("image", &IMAGE_LAYOUT, 1.0, -1.0, 2.0, 1.0),
        ];
        frame.render_shadow(&scene(meshes), &light());
        let map = gpu.read(&frame.shadow.as_ref().expect("shadow map").0);
        // Both quads span y in [-1, 1] (rows 256..768): the model covers the columns 0..256 and the
        // image layer 768..1024.
        let covered = |x0: usize, x1: usize| (256..768).all(|y| (x0..x1).all(|x| drawn(&map, x, y)));
        assert!(covered(0, 256), "the model's quad is missing from the map");
        assert!(covered(768, 1024), "the image layer's quad is missing from the map");
        // Nothing anywhere else: a mesh drawn with the wrong stride scatters over the map.
        let in_quads = |x: usize, y: usize| (256..768).contains(&y) && !(256..768).contains(&x);
        assert!((0..1024).all(|y| (0..1024).all(|x| !drawn(&map, x, y) || in_quads(x, y))), "something was drawn outside the two quads");
    }

    #[test]
    fn a_shadow_light_with_nothing_opaque_to_cast_draws_an_empty_map() {
        let Some(gpu) = gpu_or_skip() else { return };
        let mut frame = Frame::new(&gpu, None);
        // Only a translucent mesh: nothing to cast. The pass used to panic ("a shadow with meshes").
        let mut mesh = quad("translucent", &MODEL_LAYOUT, -1.0, -1.0, 1.0, 1.0);
        mesh.blend = Blend::Translucent;
        frame.render_shadow(&scene(vec![mesh]), &light());
        let map = gpu.read(&frame.shadow.as_ref().expect("shadow map").0);
        assert!((0..1024).all(|y| (0..1024).all(|x| !drawn(&map, x, y))), "a translucent mesh casts no shadow");
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::layers::Image;

    /// A picture of 100×100 pixels (40 000 bytes).
    fn picture() -> Arc<Image> {
        Arc::new(Image { width: 100, height: 100, rgba: vec![0; 40_000], uv: [0.0, 0.0, 1.0, 1.0], frames: Vec::new(), format: 0, clamp: false })
    }

    /// A scene of `count` pictures, and nothing else.
    fn scene(count: usize) -> Layers {
        Layers {
            width: 32,
            height: 32,
            clear: [0.0; 3],
            images: (0..count).map(|_| picture()).collect(),
            quads: Vec::new(),
            skipped: Vec::new(),
            visibility: Vec::new(),
            ignored: Vec::new(),
            scene3d: None,
        }
    }

    #[test]
    fn a_picture_that_does_not_fit_in_the_gpu_budget_is_refused() {
        let Some(gpu) = gpu_or_skip() else { return };
        let mut renderer = Renderer::new(&gpu, None);
        // The real budget is 4 GiB; the test uses a small one. The screen's own picture (4 KiB)
        // is always made and does not count against it.
        renderer.frame.vram.set_limit(100_000);
        let _ = renderer.render(&scene(3), 32, 32, 0.0);
        assert_eq!(renderer.frame.refused.len(), 1, "the picture that does not fit is refused");
        assert!(renderer.frame.vram.used() <= 100_000, "the refused picture is not counted");
    }

    #[test]
    fn the_gpu_budget_is_given_back_when_a_picture_leaves_the_gpu() {
        let Some(gpu) = gpu_or_skip() else { return };
        let mut renderer = Renderer::new(&gpu, None);
        renderer.frame.vram.set_limit(10_000_000);
        let _ = renderer.render(&scene(1), 32, 32, 0.0);
        let used = renderer.frame.vram.used();
        assert!(used > 40_000, "the picture is counted");
        // The next frame does not show it any more: it leaves the GPU and its bytes go back.
        let _ = renderer.render(&scene(0), 32, 32, 0.0);
        assert!(renderer.frame.vram.used() < used, "the bytes of the picture that left the GPU go back");
    }

    #[test]
    fn a_target_and_its_copies_are_given_back_once() {
        let Some(gpu) = gpu_or_skip() else { return };
        let renderer = Renderer::new(&gpu, None);
        renderer.frame.vram.set_limit(10_000_000);
        let kept = renderer.frame.target(64, 64, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        let used = renderer.frame.vram.used();
        assert_eq!(used, 64 * 64 * 4);
        // A copy handed out for one frame and then dropped: the texture lives on in `kept`,
        // so its bytes stay counted.
        drop(kept.clone());
        assert_eq!(renderer.frame.vram.used(), used, "a copy going away gives nothing back");
        drop(kept);
        // The pool keeps it for the next frames: taken again, it costs nothing more.
        assert_eq!(renderer.frame.vram.used(), used, "kept by the pool");
        let again = renderer.frame.target(64, 64, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        assert_eq!(renderer.frame.vram.used(), used, "taken again from the pool, not made anew");
        drop(again);
        // Unused for more than two frames: the bytes are given back, once.
        let mut renderer = renderer;
        renderer.frame.frame_no += 3;
        renderer.frame.trim_pool();
        assert_eq!(renderer.frame.vram.used(), 0, "the last one gives the bytes back");
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn fullscreen_passthrough_and_compose_leave_the_background_rgb_untinted() {
        let Some(gpu) = gpu_or_skip() else { return; };
        let assets = Assets::test_files(&[
            ("models/compose.json", r#"{"material":"materials/compose.json"}"#),
            ("materials/compose.json", r#"{"passes":[{"shader":"composelayer","blending":"normal","textures":["_rt_FullFrameBuffer"]}]}"#),
            ("models/passthrough.json", r#"{"material":"materials/passthrough.json","passthrough":true}"#),
            ("materials/passthrough.json", r#"{"passes":[{"shader":"passthrough","blending":"normal"}]}"#),
        ], None);
        let scene: wallora_scene::Scene = serde_json::from_str(r#"{
            "general":{"orthogonalprojection":{"width":16,"height":16},"clearcolor":"0.25 0.5 0.75"},
            "objects":[
                {"id":1,"image":"models/compose.json","color":"1 0 0"},
                {"id":2,"image":"models/passthrough.json","color":"0 1 0"}
            ]
        }"#).unwrap();
        let user = wallora_scene::UserValues::new();
        let layers = Layers::build(&scene, &assets, &user, 0.0);
        assert_eq!(layers.quads.len(), 2);
        assert!(layers.quads.iter().all(|q| q.passthrough));
        let (pixels, report) = gpu.render(&layers, 16, 16, Some(&assets), 0.0);
        assert_eq!(report.material_draws, 2);
        for pixel in pixels.as_chunks::<4>().0 {
            assert_eq!(*pixel, [64, 128, 191, 255]);
        }
    }

    #[test]
    fn copy_effect_pass_fills_the_named_history_buffer() {
        let Some(gpu) = gpu_or_skip() else { return; };
        let input = gpu.target_as(4, 4, FORMAT);
        let output = gpu.target_as(4, 4, FORMAT);
        let history = gpu.target_as(4, 4, FORMAT);
        let mut clear = gpu.device.create_command_encoder(&Default::default());
        drop(pass(&mut clear, &input.view, Some(wgpu::Color { r: 0.0, g: 0.25, b: 1.0, a: 1.0 })));
        gpu.queue.submit([clear.finish()]);
        let copy = EffectPass {
            shader: String::new(), blend: Blend::Normal, combos: BTreeMap::new(), constants: BTreeMap::new(),
            textures: BTreeMap::new(), target: Some("_rt_history".into()), copy_from: Some("previous".into()),
        };
        let targets = HashMap::from([("_rt_history".to_owned(), history.clone())]);
        let mut frame = Frame::new(&gpu, None);
        assert!(frame.effect_pass(&copy, &targets, &input, &output, 1, &input.bound()).is_ok());
        assert_eq!(gpu.read(&history), [0, 64, 255, 255].repeat(16));
    }
}

#[cfg(test)]
mod yuv_tests {
    use super::*;
    use std::process::Command;

    /// One frame of a synthetic video, as ffmpeg writes it in `pix_fmt`.
    fn frame(dir: &std::path::Path, input: &[&str], pix_fmt: &str) -> Vec<u8> {
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin"])
            .args(input)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", pix_fmt, "-"])
            .current_dir(dir)
            .output()
            .expect("ffmpeg");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    #[test]
    fn the_card_converts_video_frames_as_ffmpeg_does() {
        let Some(gpu) = gpu_or_skip() else { return };
        let dir = std::env::temp_dir().join(format!("wallora-yuv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Both matrices and both ranges (odd sizes stay with ffmpeg: `video::Stream::open`).
        for (w, h, matrix, range, pix, code) in [
            (320, 180, "bt601", "tv", "yuv420p", crate::yuv::YUV_601_TV),
            (322, 182, "bt709", "tv", "yuv420p", crate::yuv::YUV_709_TV),
            (320, 180, "bt709", "pc", "yuvj420p", crate::yuv::YUV_709_PC),
            (318, 178, "bt601", "pc", "yuvj420p", crate::yuv::YUV_601_PC),
        ] {
            let file = format!("t-{w}-{matrix}-{range}.mkv");
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", &format!("testsrc2=size={w}x{h}:rate=1"), "-frames:v", "1"])
                .args(["-vf", &format!("scale=out_color_matrix={matrix}:out_range={range},format={pix}")])
                .args(["-colorspace", if matrix == "bt709" { "bt709" } else { "smpte170m" }, "-color_range", range, "-c:v", "ffv1", &file])
                .current_dir(&dir)
                .status()
                .expect("ffmpeg");
            assert!(made.success());
            let probe = Command::new("ffprobe")
                .args(["-v", "error", "-show_entries", "stream=pix_fmt,color_space,color_range", "-of", "default=noprint_wrappers=1", &file])
                .current_dir(&dir)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&probe.stdout);
            let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='));
            assert_eq!(crate::yuv::code(field("pix_fmt").unwrap(), field("color_space"), field("color_range")), Some(code), "{text}");
            let yuv = frame(&dir, &["-i", &file], pix);
            assert_eq!(yuv.len(), crate::yuv::frame_bytes(w, h));
            let want = frame(&dir, &["-i", &file], "rgba");
            let texture = gpu.yuv_frame(w, h, &yuv, code);
            let target = Target { view: texture.create_view(&Default::default()), texture, size: (w, h), format: FORMAT, keep_contents: false, nominal: None, charge: None };
            let got = gpu.read(&target);
            let gap = |other: &[u8]| {
                assert_eq!(got.len(), other.len());
                let diffs: Vec<i32> = got.iter().zip(other).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
                (diffs.iter().max().copied().unwrap_or(0), diffs.iter().sum::<i32>() as f64 / diffs.len() as f64)
            };
            // The exact formula: only the GPU's own float rounding may differ.
            let (worst, mean) = gap(&crate::yuv::reference(w, h, &yuv, code));
            println!("{w}x{h} {matrix} {range}: vs exact formula worst {worst}, mean {mean:.4}");
            assert!(worst <= 1 && mean < 0.01, "{w}x{h} {matrix} {range} vs the formula: worst {worst}, mean {mean}");
            // ffmpeg's fast conversion approximates that formula by up to 3 steps.
            let (worst, mean) = gap(&want);
            println!("{w}x{h} {matrix} {range}: vs ffmpeg worst {worst}, mean {mean:.3}");
            assert!(worst <= 3 && mean < 0.7, "{w}x{h} {matrix} {range} vs ffmpeg: worst {worst}, mean {mean}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
