//! wallora-view WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio]
//! Opens a window and plays a scene wallpaper in it, live (testing tool for the engine).
//! Audio-reactive wallpapers hear the sound the computer plays (or the given file).
//! F: fullscreen on/off. Escape: quit.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wallora_render::{Assets, Cache, Gpu, Layers, Renderer};
use wallora_scene::{from_slice, Project, Scene, UserValues};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

struct Wallpaper {
    title: String,
    assets: &'static Assets,
    base: Scene,
    user: UserValues,
    /// Scene size in pixels.
    size: (u32, u32),
}

struct Live {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: &'static Gpu,
    renderer: Renderer<'static>,
    cache: Cache,
    host: Option<wallora_script::Host>,
    start: Instant,
    last: Instant,
    frames: u32,
    counted_since: Instant,
    frame_ms: f64,
    audio: Option<(wallora_audio::Capture, wallora_audio::Analyzer)>,
    /// Pointer in window pixels (None: outside), buttons down.
    cursor: Option<[f32; 2]>,
    left: bool,
    right: bool,
}

impl Live {
    /// Pointer over the scene, 0..1 from the top left, through the cover crop of `present`.
    fn scene_pointer(&self, scene: (u32, u32)) -> Option<[f32; 2]> {
        let [x, y] = self.cursor?;
        let (ww, wh) = (self.config.width.max(1) as f32, self.config.height.max(1) as f32);
        let (sw, sh) = (scene.0.max(1) as f32, scene.1.max(1) as f32);
        let (cw, ch) = if sw / sh > ww / wh { ((sh * ww / wh) / sw, 1.0) } else { (1.0, (sw * wh / ww) / sh) };
        Some([(1.0 - cw) / 2.0 + x / ww * cw, (1.0 - ch) / 2.0 + y / wh * ch])
    }
}

struct App {
    wp: Wallpaper,
    max_fps: f32,
    /// None: no sound; Some(None): the system sound; Some(Some(file)).
    audio: Option<Option<PathBuf>>,
    live: Option<Live>,
}

impl App {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<Live, String> {
        let window = Arc::new(
            el.create_window(Window::default_attributes().with_title(format!("Wallora — {}", self.wp.title)).with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0)))
                .map_err(|e| e.to_string())?,
        );
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(el.owned_display_handle())));
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let gpu: &'static Gpu = Box::leak(Box::new(Gpu::with_instance(&instance, Some(&surface))?));
        let caps = surface.get_capabilities(gpu.adapter());
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).or_else(|| caps.formats.first().copied()).ok_or("no surface format")?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(gpu.device(), &config);
        let opts = wallora_script::Options { width: self.wp.size.0, height: self.wp.size.1, ..Default::default() };
        let host = wallora_script::Host::new(&self.wp.base, &self.wp.user, &opts).unwrap_or_else(|e| {
            eprintln!("scripts not started: {e}");
            None
        });
        println!("{} on {}", self.wp.title, gpu.adapter_name);
        let audio = self.audio.as_ref().and_then(|src| {
            let c = match src {
                Some(f) => wallora_audio::Capture::file(f),
                None => wallora_audio::Capture::system(),
            };
            c.map_err(|e| eprintln!("no sound: {e}")).ok().map(|c| (c, wallora_audio::Analyzer::new()))
        });
        let now = Instant::now();
        Ok(Live {
            audio,
            cursor: None,
            left: false,
            right: false,
            window,
            surface,
            config,
            gpu,
            renderer: Renderer::new(gpu, Some(self.wp.assets)),
            cache: Cache::live(),
            host,
            start: now,
            last: now,
            frames: 0,
            counted_since: now,
            frame_ms: 0.0,
        })
    }

    fn draw(&mut self) {
        let wp = &self.wp;
        let Some(l) = self.live.as_mut() else { return };
        let begin = Instant::now();
        let time = (begin - l.start).as_secs_f32();
        let dt = (begin - l.last).as_secs_f32().clamp(0.0, 0.1);
        l.last = begin;
        let mut scene = wp.base.clone();
        scene.animate(&wp.user, time as f64);
        if let Some((capture, analyzer)) = l.audio.as_mut() {
            analyzer.push(&capture.take());
            let b = analyzer.bands(dt);
            l.renderer.set_audio(b.uniforms());
            if let Some(h) = l.host.as_mut() {
                let spectra: Vec<_> = wallora_audio::Bands::RESOLUTIONS.iter().map(|&r| (r, b.left(r), b.right(r))).collect();
                h.set_audio(&spectra);
            }
        }
        let pointer = l.scene_pointer(wp.size);
        l.cache.pointer = pointer;
        l.renderer.set_pointer(pointer);
        if let Some(h) = l.host.as_mut() {
            let [nx, ny] = pointer.unwrap_or([0.5, 0.5]);
            let (w, hh) = (wp.size.0 as f32, wp.size.1 as f32);
            h.set_pointer([nx * w, ny * hh], [nx * w, (1.0 - ny) * hh], l.left, l.right);
        }
        if let Some(h) = l.host.as_mut() {
            let o = h.step(&mut scene, dt.max(1e-3));
            for e in o.errors.iter().take(3) {
                eprintln!("script error: {}", e.chars().take(160).collect::<String>());
            }
        }
        let layers = Layers::build_with(&scene, wp.assets, &wp.user, time, &mut l.cache);
        // Render at a size that covers the window with the scene's proportions.
        let (ww, wh) = (l.config.width as f32, l.config.height as f32);
        let scale = (ww / layers.width.max(1) as f32).max(wh / layers.height.max(1) as f32);
        let (tw, th) = (((layers.width as f32 * scale).round() as u32).clamp(1, l.gpu.max_texture), ((layers.height as f32 * scale).round() as u32).clamp(1, l.gpu.max_texture));
        l.renderer.render(&layers, tw, th, time);
        let frame = match l.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                l.surface.configure(l.gpu.device(), &l.config);
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        l.renderer.present(&view, l.config.format, (l.config.width, l.config.height));
        l.window.pre_present_notify();
        l.gpu.queue().present(frame);
        l.frame_ms += begin.elapsed().as_secs_f64() * 1000.0;
        l.frames += 1;
        if l.counted_since.elapsed() >= Duration::from_secs(2) {
            let secs = l.counted_since.elapsed().as_secs_f64();
            println!("{:.0} fps, {:.1} ms per frame of work", l.frames as f64 / secs, l.frame_ms / l.frames as f64);
            l.frames = 0;
            l.frame_ms = 0.0;
            l.counted_since = Instant::now();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.live.is_none() {
            match self.start(el) {
                Ok(l) => self.live = Some(l),
                Err(e) => {
                    eprintln!("cannot open the window: {e}");
                    el.exit();
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event: KeyEvent { logical_key, state: ElementState::Pressed, .. }, .. } => match logical_key {
                Key::Named(NamedKey::Escape) => el.exit(),
                Key::Character(c) if c.eq_ignore_ascii_case("f") => {
                    if let Some(l) = &self.live {
                        let full = l.window.fullscreen().is_none();
                        l.window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
                    }
                }
                _ => {}
            },
            WindowEvent::Resized(size) => {
                if let Some(l) = self.live.as_mut() {
                    l.config.width = size.width.max(1);
                    l.config.height = size.height.max(1);
                    l.surface.configure(l.gpu.device(), &l.config);
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(l) = self.live.as_mut() {
                    l.cursor = Some([position.x as f32, position.y as f32]);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(l) = self.live.as_mut() {
                    l.cursor = None;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(l) = self.live.as_mut() {
                    let down = state == ElementState::Pressed;
                    match button {
                        winit::event::MouseButton::Left => l.left = down,
                        winit::event::MouseButton::Right => l.right = down,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(l) = &self.live {
            // Next frame at the wanted rate (the surface also waits for the screen).
            let next = l.last + Duration::from_secs_f32(1.0 / self.max_fps.max(1.0));
            if Instant::now() >= next {
                l.window.request_redraw();
                el.set_control_flow(ControlFlow::Poll);
            } else {
                el.set_control_flow(ControlFlow::WaitUntil(next));
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let Some(dir) = args.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("usage: wallora-view WALLPAPER_DIR [--assets DIR] [--fps F]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let assets: &'static Assets = Box::leak(Box::new(Assets::open(&dir, opt("--assets").map(PathBuf::from)).expect("open wallpaper")));
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).expect("project.json")).expect("project.json");
    let base: Scene = from_slice(&assets.get("scene.json").expect("scene.json")).expect("scene.json");
    let user = project.default_values();
    let size = base.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let wp = Wallpaper { title: project.title.clone(), assets, base, user, size: (dim("width").max(1), dim("height").max(1)) };
    let max_fps = opt("--fps").and_then(|f| f.parse().ok()).unwrap_or(60.0);
    let el = EventLoop::new().expect("event loop");
    let audio = if args.iter().any(|a| a == "--no-audio") { None } else { Some(opt("--audio").map(PathBuf::from)) };
    let mut app = App { wp, max_fps, audio, live: None };
    el.run_app(&mut app).expect("run");
}
