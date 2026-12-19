//! wallora-wayland WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--no-sound] [--no-pause]
//!
//! Shows a scene wallpaper as the desktop background on Wayland compositors with the layer-shell
//! protocol (niri, Sway, Hyprland, KDE Plasma…): one background surface per screen. Each screen
//! shows the wallpaper of its setup (`~/.config/wallora/screens.json`) and the part of the
//! picture that setup asks for; the screens without a setup of their own show the wallpaper the
//! player was started with. The setups are followed while it plays, without a restart. The
//! pointer reaches the wallpaper where no window covers it. Drawing pauses on a screen hidden by
//! a covering window (niri, Sway, Hyprland, KWin), unless --no-pause. The wallpaper's properties set in the app are read at start and
//! followed while it plays.

#[path = "sounds.rs"]
mod sounds;
#[path = "wallpapers.rs"]
mod wallpapers;

use raw_window_handle::{RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        calloop_wayland_source::WaylandSource,
        protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    registry::{ProvidesRegistryState, RegistryState, SimpleGlobal},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::{Duration, Instant};
use wallora_desktop::assign::Setups;
use wallora_render::{Assets, Cache, Gpu, Layers, Renderer, diagnostics::Cover};
use wallora_report::{Frame as DiagnosticFrame, LiveReport, Reader, RenderTarget, ScreenInfo};
use wallora_scene::{from_slice, framing::Frame, Project, Scene, UserValues};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_surface},
    Connection, Proxy, QueueHandle,
};

/// One screen: its background surface and what draws into it.
struct Screen {
    // Drop the raw-handle GPU surface before the layer owning the wl_surface.
    surface: wgpu::Surface<'static>,
    output: wl_output::WlOutput,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    /// A new or reconfigured surface needs one presentation even during a pause.
    stale: bool,
    config: Option<wgpu::SurfaceConfiguration>,
    renderer: Renderer<'static>,
    /// Size in logical pixels (from the compositor).
    logical: (u32, u32),
    /// The wallpaper the screen shows now: the key of its folder.
    folder: PathBuf,
    /// The part of the picture the screen shows.
    frame: Frame,
    /// The keys of its last frames: a picture that would not change is not drawn again.
    still: wallora_render::still::Stillness,
}

/// One wallpaper folder: what the screens that show it share.
struct Wallpaper {
    /// The folder, as it was named: its own name is the wallpaper's id.
    dir: PathBuf,
    /// The project of the wallpaper: its title, its default values.
    project: Project,
    /// The assets of the wallpaper: its files, and the pictures they hold.
    assets: &'static Assets,
    /// The scene, before it is animated.
    base: Scene,
    /// The wallpaper's own defaults, under the values saved in the app.
    defaults: UserValues,
    /// The values in use: the defaults with the user's saved values on top.
    user: UserValues,
    /// Wallpaper id (its folder name), where the app saves its values.
    id: String,
    /// When the saved values were last read (their file's modification time).
    values_seen: Option<std::time::SystemTime>,
    /// When the saved values were last looked at.
    values_checked: Instant,
    /// The size of the scene, in pixels.
    scene_size: (u32, u32),
    /// What is kept between the frames (decoded pictures, video streams…).
    cache: Cache,
    /// The scripts of the wallpaper.
    host: Option<wallora_script::Host>,
    /// The scripts could not be started: the reason.
    script_error: Option<String>,
}

/// What changed in the values of a wallpaper: the scripts start again, and may fail to.
struct Reloaded {
    /// The scripts could not start again.
    error: Option<String>,
}

struct State {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    viewporter: Option<SimpleGlobal<WpViewporter, 1>>,
    display: NonNull<std::ffi::c_void>,
    instance: &'static wgpu::Instance,
    gpu: Option<&'static Gpu>,
    screens: Vec<Screen>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Pointer over a background surface: (surface id, logical x, y).
    cursor: Option<(u32, f32, f32)>,
    left: bool,
    right: bool,

    /// The wallpapers shown, by the key of their folder: the one the player was started
    /// with, and the ones the screens are assigned.
    wallpapers: BTreeMap<PathBuf, Wallpaper>,
    /// The folders that could not be loaded: the player says it once for each of them.
    failed: BTreeSet<PathBuf>,
    /// The folders the screens show now.
    shown: BTreeSet<PathBuf>,
    /// The folder of the wallpaper the player was started with, as it was named.
    started: PathBuf,
    /// The same folder, by its real path: the key of that wallpaper.
    started_key: PathBuf,
    /// The assets folder the wallpapers share (`--assets`).
    shared: Option<PathBuf>,
    /// The setups of the screens, as they were read from the file.
    setups: Setups,
    /// When the setups file was last read (its modification time).
    setups_seen: Option<std::time::SystemTime>,
    /// When the setups file was last looked at.
    setups_checked: Instant,
    /// Whether the screens must be given their wallpaper again: one came or went, or the
    /// setups file was written again.
    plan_dirty: bool,
    settings: wallora_desktop::Settings,
    audio: Option<(wallora_audio::Capture, wallora_audio::Analyzer)>,
    /// The sound the wallpapers shown carry: one output per sound object of their scenes.
    sounds: sounds::Sounds,
    start: Instant,
    last: Instant,
    frames: u32,
    /// Images presented since `counted_since`: fewer than the frames while nothing moves.
    presents: u32,
    /// The "first frame on screen" marker: printed once, when a window has really presented
    /// an image.
    frame: wallora_desktop::marker::Frame,
    counted_since: Instant,
    /// Playback rules, started once the screens are known; None with --no-pause.
    playback: Option<wallora_desktop::Playback>,
    pause: bool,
    /// The screens the playback rules know, by output name, in their order.
    connectors: Vec<String>,
    /// The screens as they were read last, to tell what changed.
    known: Vec<wallora_desktop::screens::Screen>,
    /// Frames drawn since the start (the first second is always drawn).
    drawn: u32,
    frame_ms: f64,
    paused_since: Option<Instant>,
    diagnostic: LiveReport,
}

/// The line the player prints when its first frame is on screen: the words a human reads,
/// and the token the launcher looks for.
fn first_frame_line(token: Option<&str>) -> String {
    format!("first frame on screen{}", wallora_desktop::marker::suffix_of(token))
}

impl State {
    fn add_screen(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let wl_surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(qh, wl_surface, Layer::Background, Some("wallora"), Some(&output));
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(0, 0);
        layer.commit();
        let viewport = self.viewporter.as_ref().and_then(|v| v.get().ok()).map(|v| v.get_viewport(layer.wl_surface(), qh, ()));
        let raw_window = RawWindowHandle::Wayland(WaylandWindowHandle::new(NonNull::new(layer.wl_surface().id().as_ptr() as *mut _).expect("surface")));
        let raw_display = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(self.display));
        // The layer surface lives as long as this Screen, which drops the wgpu surface first.
        let surface = match unsafe { self.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle { raw_display_handle: Some(raw_display), raw_window_handle: raw_window }) } {
            Ok(s) => s,
            Err(e) => {
                // No graphics backend at all (no Vulkan driver, no GL): no screen will ever get one.
                if e.to_string().contains("any enabled backend") {
                    wallora_desktop::failure::give_up(wallora_desktop::failure::NO_GPU, &e.to_string());
                }
                eprintln!("no GPU surface for a screen: {e}");
                return;
            }
        };
        let gpu = *self.gpu.get_or_insert_with(|| Box::leak(Box::new(Gpu::with_instance(self.instance, Some(&surface)).unwrap_or_else(|e| {
            if e.starts_with(wallora_render::gpu::NO_ADAPTER) {
                wallora_desktop::failure::give_up(wallora_desktop::failure::NO_GPU, &e);
            }
            eprintln!("cannot open the graphics card: {e}");
            std::process::exit(1)
        }))));
        println!("screen added ({})", gpu.adapter_name);
        if gpu.software && self.screens.is_empty() {
            eprintln!("{} ({})", wallora_desktop::failure::SOFTWARE, gpu.adapter_name);
        }
        // The screen shows the wallpaper the player was started with, until its setup says
        // otherwise.
        let Some(assets) = self.wallpapers.get(&self.started_key).map(|w| w.assets) else { return };
        let mut renderer = Renderer::new(gpu, Some(assets));
        renderer.enable_timing();
        self.screens.push(Screen { stale: true, output, layer, viewport, surface, config: None, renderer, logical: (0, 0), folder: self.started_key.clone(), frame: Frame::CENTRED, still: Default::default() });
        // The new screen must be given the wallpaper of its setup.
        self.plan_dirty = true;
    }

    /// The name of a screen: the output's name, or its number when the compositor gives
    /// none. It is the key of the screen's setup.
    fn connector(&self, screen: &Screen) -> String {
        match self.output_state.info(&screen.output) {
            Some(info) => info.name.clone().unwrap_or_else(|| format!("output-{}", info.id)),
            None => format!("output-{}", screen.output.id().protocol_id()),
        }
    }

    /// Reads the setups file when it was written again, and gives the screens the wallpaper
    /// of their setup. The file is looked at once a second, and read again only when its
    /// date changed.
    fn refresh_plan(&mut self) {
        if self.setups_checked.elapsed() >= Duration::from_secs(1) {
            self.setups_checked = Instant::now();
            let stamp = Setups::stamp();
            if wallpapers::must_read(self.setups_seen, stamp) {
                self.setups_seen = stamp;
                self.setups = Setups::load();
                self.plan_dirty = true;
            }
        }
        if self.plan_dirty {
            self.plan_dirty = false;
            self.apply_plan();
        }
    }

    /// Gives each screen the wallpaper of its setup, framed as it says, and unloads the
    /// wallpapers no screen shows any more.
    fn apply_plan(&mut self) {
        let connectors: Vec<String> = self.screens.iter().map(|s| self.connector(s)).collect();
        // The folders the screens ask for.
        let wanted = wallpapers::wanted(&self.setups, &connectors, &self.started);
        // The wallpapers that are not loaded yet.
        for (connector, folder) in &wanted {
            if self.wallpapers.contains_key(folder) {
                continue;
            }
            // The folder as the setup names it: its own name is the wallpaper's id.
            let named = self.setups.wallpaper(connector, &self.started).to_path_buf();
            match load_wallpaper(&named, self.shared.clone()) {
                Ok(wallpaper) => {
                    if let Some(error) = &wallpaper.script_error {
                        eprintln!("scripts not started: {error}");
                    }
                    println!("wallpaper loaded: {}", wallpaper.project.title);
                    self.wallpapers.insert(folder.clone(), wallpaper);
                }
                Err(error) => {
                    // The screen keeps the wallpaper the player was started with, and the
                    // player says it once.
                    if self.failed.insert(folder.clone()) {
                        eprintln!("wallpaper not loaded ({}): {error}", folder.display());
                    }
                }
            }
        }
        // What each screen shows now: the wallpaper of its setup, or the one the player was
        // started with when it could not be loaded.
        // The shape of each screen: the framing kept for a wallpaper depends on it.
        let shapes: Vec<(String, bool)> = self.screens.iter().map(|s| (self.connector(s), s.logical.1 > s.logical.0)).collect();
        let portrait = |c: &str| shapes.iter().any(|(connector, tall)| connector == c && *tall);
        let plan = wallpapers::plan(&self.setups, &wanted, &self.started_key, &|folder| self.wallpapers.contains_key(folder), &portrait);
        // The screens that show the same wallpaper share it: one set of layers for them all.
        self.shown = wallpapers::groups(&plan).into_iter().map(|(folder, _)| folder).collect();
        for (screen, shown) in self.screens.iter_mut().zip(&plan) {
            let layout = self.setups.layout(&shown.connector);
            screen.stale |= screen.folder != shown.folder || screen.frame != shown.frame || screen.renderer.layout() != layout;
            if screen.folder != shown.folder {
                let Some(wallpaper) = self.wallpapers.get(&shown.folder) else { continue };
                let Some(gpu) = self.gpu else { continue };
                // The renderer draws the pictures of one wallpaper: it starts again with the
                // new one, and the pictures of the old one go with it.
                screen.renderer = Renderer::new(gpu, Some(wallpaper.assets));
                screen.renderer.enable_timing();
                // A new renderer starts centred: the screen's framing is given again.
                screen.renderer.set_framing(screen.frame);
                screen.folder = shown.folder.clone();
            }
            screen.renderer.set_layout(layout);
            if screen.frame != shown.frame {
                screen.frame = shown.frame;
                // The framing only changes the rectangle copied at the presentation: the
                // next image shows the new part of the picture.
                screen.renderer.set_framing(shown.frame);
                println!("framing changed on {}", shown.connector);
            }
        }
        // The wallpapers no screen shows any more are unloaded. The one the player was
        // started with stays: it is the default of the screens that have no setup.
        let started_key = self.started_key.clone();
        let shown = self.shown.clone();
        // The sound of the ones that left stops (`follow_sounds` opens the others').
        for folder in self.wallpapers.keys().filter(|folder| !shown.contains(*folder)) {
            self.sounds.forget(folder);
        }
        self.wallpapers.retain(|folder, _| shown.contains(folder) || *folder == started_key);
    }

    /// Opens the sounds of the wallpapers the screens show; a video being converted starts
    /// its own with the picture. A sound that cannot be opened is said once and left out.
    fn follow_sounds(&mut self) {
        for (folder, wallpaper) in self.wallpapers.iter().filter(|(folder, _)| self.shown.contains(*folder)) {
            if wallpaper.cache.converting() {
                self.sounds.forget(folder);
            } else {
                self.sounds.follow(folder, &wallpaper.base, &wallpaper.user);
            }
        }
    }

    /// The pointer, in the coordinates of the scene of the wallpaper under it: the wallpapers
    /// of the other screens do not see it.
    fn pointer_points(&self) -> BTreeMap<PathBuf, Option<[f32; 2]>> {
        let mut out = BTreeMap::new();
        let Some((id, x, y)) = self.cursor else { return out };
        let Some(screen) = self.screens.iter().find(|s| s.layer.wl_surface().id().protocol_id() == id) else { return out };
        let Some(wallpaper) = self.wallpapers.get(&screen.folder) else { return out };
        // The point of the scene, through the part of the picture the screen shows.
        let size = screen.config.as_ref().map_or(screen.logical, |c| (c.width, c.height));
        let p = [x * size.0 as f32 / screen.logical.0.max(1) as f32, y * size.1 as f32 / screen.logical.1.max(1) as f32];
        let point = cover_point(wallpaper.scene_size, size, screen.frame, screen.renderer.layout().mode, p);
        out.insert(screen.folder.clone(), point.iter().all(|v| (0.0..=1.0).contains(v)).then_some(point));
        out
    }

    /// The scene of every wallpaper shown, animated, and its layers: built once for the
    /// screens that show it.
    fn build_layers(&mut self, time: f32, dt: f32, spectrum: Option<&wallora_audio::Bands>, pointers: &BTreeMap<PathBuf, Option<[f32; 2]>>) -> Vec<(PathBuf, Scene, Layers)> {
        let mut built = Vec::new();
        let pixels: Option<Vec<_>> = self.settings.convert_videos.then(|| self.screens.iter().map(|s| self.pixel_size(s)).collect());
        for (folder, wallpaper) in self.wallpapers.iter_mut() {
            // No screen shows this wallpaper: nothing is built for it.
            if !self.shown.contains(folder) {
                continue;
            }
            let mut scene = wallpaper.base.clone();
            scene.animate(&wallpaper.user, time as f64);
            wallpaper.cache.pointer = pointers.get(folder).copied().flatten();
            wallpaper.cache.screens.clone_from(&pixels);
            if let Some(h) = wallpaper.host.as_mut() {
                if let Some(b) = spectrum {
                    let spectra: Vec<_> = wallora_audio::Bands::RESOLUTIONS.iter().map(|&r| (r, b.left(r), b.right(r))).collect();
                    h.set_audio(&spectra);
                }
                let [nx, ny] = wallpaper.cache.pointer.unwrap_or([0.5, 0.5]);
                let (w, hh) = (wallpaper.scene_size.0 as f32, wallpaper.scene_size.1 as f32);
                h.set_pointer([nx * w, ny * hh], [nx * w, (1.0 - ny) * hh], self.left, self.right);
                let outcome = h.step(&mut scene, dt);
                if *folder == self.started_key {
                    self.diagnostic.scripts(&outcome.errors);
                }
                for e in outcome.errors.iter().take(3) {
                    eprintln!("script error: {}", e.chars().take(160).collect::<String>());
                }
            }
            let layers = Layers::build_with(&scene, wallpaper.assets, &wallpaper.user, time, &mut wallpaper.cache);
            built.push((folder.clone(), scene, layers));
        }
        built
    }

    /// Buffer size in real pixels: the output's current mode, turned like the screen, when it
    /// matches the logical shape; otherwise the logical size.
    fn pixel_size(&self, s: &Screen) -> (u32, u32) {
        let info = self.output_state.info(&s.output);
        let mode = info.as_ref().and_then(|i| i.modes.iter().find(|m| m.current).map(|m| m.dimensions));
        let turned = info.as_ref().is_some_and(|i| {
            matches!(i.transform, wl_output::Transform::_90 | wl_output::Transform::_270 | wl_output::Transform::Flipped90 | wl_output::Transform::Flipped270)
        });
        match mode {
            Some((w, h)) if w > 0 && h > 0 => {
                let (w, h) = if turned { (h as u32, w as u32) } else { (w as u32, h as u32) };
                // Same proportions as the logical size (rounding aside): use the real pixels.
                let (lw, lh) = (s.logical.0.max(1) as f32, s.logical.1.max(1) as f32);
                if ((w as f32 / h as f32) - lw / lh).abs() < 0.02 { (w, h) } else { s.logical }
            }
            _ => s.logical,
        }
    }

    /// Configures the surface of a screen for the size its output shows now: the buffer is
    /// as big as the output's mode, and the viewport follows the logical size. The
    /// compositor sends a new size when it changes; a new mode (a resolution, a turn) is
    /// told by the output itself.
    fn configure_screen(&mut self, i: usize) {
        let Some(gpu) = self.gpu else { return };
        // The compositor has not said how big the screen is yet: nothing to configure.
        if self.screens[i].logical == (0, 0) {
            return;
        }
        let (w, h) = self.pixel_size(&self.screens[i]);
        let s = &mut self.screens[i];
        // The viewport can change even when the native buffer size stays the same.
        s.stale = true;
        if let Some(v) = &s.viewport {
            v.set_destination(s.logical.0 as i32, s.logical.1 as i32);
        }
        // The surface is configured again only when its size changed.
        if s.config.as_ref().is_some_and(|c| c.width == w && c.height == h) {
            return;
        }
        let caps = s.surface.get_capabilities(gpu.adapter());
        let Some(format) = caps.formats.iter().copied().find(|f| !f.is_srgb()).or_else(|| caps.formats.first().copied()) else { return };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: w.max(1),
            height: h.max(1),
            // Several screens must not wait for each other's refresh one after the other.
            present_mode: if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::Fifo },
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        s.surface.configure(gpu.device(), &config);
        println!("screen {}×{} (logical {}×{}), present {:?}", w, h, s.logical.0, s.logical.1, config.present_mode);
        s.config = Some(config);
    }

    /// The screens, as the desktop lays them out: the same model as under GNOME and X11.
    fn desktop_screens(&self) -> Vec<wallora_desktop::screens::Screen> {
        self.screens
            .iter()
            .filter_map(|s| {
                let info = self.output_state.info(&s.output)?;
                let mode = info.modes.iter().find(|m| m.current)?;
                let (w, h) = (u32::try_from(mode.dimensions.0).ok()?, u32::try_from(mode.dimensions.1).ok()?);
                let (lw, lh) = info.logical_size.map(|(w, h)| (f64::from(w), f64::from(h))).unwrap_or((f64::from(w), f64::from(h)));
                let (x, y) = info.logical_position.unwrap_or(info.location);
                Some(wallora_desktop::screens::Screen::new(
                    // The name of the output, or its id when the compositor gives none.
                    info.name.clone().unwrap_or_else(|| format!("output-{}", info.id)),
                    [f64::from(x), f64::from(y), lw, lh],
                    (w, h),
                    f64::from(info.scale_factor.max(1)),
                    info.transform as u64,
                    false,
                    (mode.refresh_rate > 0).then_some(f64::from(mode.refresh_rate) / 1000.0),
                ))
            })
            .collect()
    }

    /// Says what changed on the screens, in the same words as under GNOME and X11.
    fn report_screens(&mut self) {
        let now = self.desktop_screens();
        let diff = wallora_desktop::screens::diff(&self.known, &now);
        self.known = now;
        for line in diff.lines() {
            println!("screen: {line}");
        }
    }

    /// Starts the playback rules once every screen has its name (outputs come after start-up).
    fn start_playback(&mut self) {
        if !self.pause || self.screens.is_empty() {
            return;
        }
        let names: Option<Vec<String>> = self.screens.iter().map(|s| self.output_state.info(&s.output).and_then(|i| i.name)).collect();
        let Some(names) = names else { return };
        // The rules index the screens: they start again only when the screens changed (a
        // screen plugged in after the start was never paused).
        if self.playback.is_some() && names == self.connectors {
            return;
        }
        let settings = self.settings.clone();
        self.playback = Some(wallora_desktop::Playback::start_wayland(settings, names.clone()));
        self.connectors = names;
    }

    /// Rereads the user's values of every wallpaper when the app changed them (checked twice
    /// a second). The scripts are started again, so that the values they read at start-up
    /// follow too.
    fn reload_values(&mut self) {
        for (folder, wallpaper) in self.wallpapers.iter_mut() {
            let Some(reloaded) = wallpaper.reload_values() else { continue };
            if *folder == self.started_key {
                println!("properties changed");
            } else {
                println!("properties changed: {}", wallpaper.id);
            }
            if let Some(error) = reloaded.error {
                if *folder == self.started_key {
                    self.diagnostic.scripts(&[error]);
                } else {
                    eprintln!("scripts not started: {error}");
                }
            }
            // A sound volume bound to a property follows the value the app wrote.
            self.sounds.volumes(folder, &wallpaper.base, &wallpaper.user);
        }
    }

    fn draw(&mut self) {
        let Some(gpu) = self.gpu else { return };
        if self.screens.is_empty() {
            self.playback = None;
            self.connectors.clear();
            self.refresh_plan();
            self.sounds.set(self.settings.sound_volume, self.settings.sound_muted, true);
            self.paused_since.get_or_insert_with(Instant::now);
            return;
        }
        if self.screens.iter().all(|s| s.config.is_none()) {
            return;
        }
        self.start_playback();
        self.reload_values();
        // The setups of the screens are followed: a wallpaper or a framing written again
        // takes effect without a restart.
        self.refresh_plan();
        let begin = Instant::now();
        // While every screen is paused nothing is drawn, and the wallpaper's time stands still.
        // The first second is always drawn, so a wallpaper started behind a fullscreen window
        // still has a picture (seen in the overview).
        let warming_up = (self.drawn as f32) < self.settings.fps.clamp(1.0, 60.0);
        // The sound of the wallpapers follows the settings and the pause, before anything else:
        // while every screen is paused nothing is drawn, and the sound must hold its place.
        let paused = self.playback.as_ref().is_some_and(|p| p.all_paused());
        self.sounds.set(self.settings.sound_volume, self.settings.sound_muted, paused);
        if !warming_up && paused && !self.screens.iter().any(|s| s.stale && s.config.is_some()) {
            self.paused_since.get_or_insert(begin);
            self.last = begin;
            return;
        }
        if let Some(since) = self.paused_since.take() {
            self.start += begin - since;
        }
        let time = (begin - self.start).as_secs_f32();
        let dt = (begin - self.last).as_secs_f32().clamp(1e-3, 0.1);
        self.last = begin;

        let spectrum = self.audio.as_mut().map(|(capture, analyzer)| {
            analyzer.push(&capture.take());
            analyzer.bands(dt)
        });
        // The pointer, on the screen it is over: the wallpaper of that screen sees it.
        let pointers = self.pointer_points();
        // The scene and the layers of every wallpaper shown: one set for the screens that
        // show it.
        let built = self.build_layers(time, dt, spectrum.as_ref(), &pointers);
        self.follow_sounds();
        let mut outputs = Vec::new();
        let mut gpu_ms = None;
        let (playback, connectors) = (&self.playback, &self.connectors);
        for s in &mut self.screens {
            let Some(config) = s.config.as_ref() else { continue };
            // A paused screen keeps its last image.
            let name = self.output_state.info(&s.output).and_then(|i| i.name);
            let index = name.and_then(|n| connectors.iter().position(|c| *c == n));
            if !warming_up && !s.stale && index.is_some_and(|i| playback.as_ref().is_some_and(|p| p.paused(i))) {
                continue;
            }
            // The wallpaper this screen shows, and the layers built for it.
            let Some((_, _, layers)) = built.iter().find(|(folder, _, _)| *folder == s.folder) else { continue };
            if let Some(b) = &spectrum {
                s.renderer.set_audio(b.uniforms());
            }
            s.renderer.set_pointer(pointers.get(&s.folder).copied().flatten());
            let (ww, wh) = (config.width as f32, config.height as f32);
            // At most the screen's own resolution (`renderscale` can only lower it).
            let scale = (ww / layers.width.max(1) as f32).max(wh / layers.height.max(1) as f32) * self.settings.render_scale;
            let tw = ((layers.width as f32 * scale).round() as u32).clamp(1, gpu.max_texture);
            let th = ((layers.height as f32 * scale).round() as u32).clamp(1, gpu.max_texture);
            let surface = (config.width, config.height);
            // The same picture as the frames before: the surface keeps showing it.
            let key = wallora_render::still::and(s.renderer.still_key(layers, (tw, th), surface), format!("{:?}", config.format));
            if s.still.skip(key, warming_up || s.stale, begin) {
                continue;
            }
            if let Some(sample) = s.renderer.take_gpu_ms() {
                *gpu_ms.get_or_insert(0.0) += sample;
            }
            self.diagnostic.rendered(s.renderer.render(layers, tw, th, time).1);
            let frame = match s.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                _ => {
                    s.surface.configure(gpu.device(), config);
                    s.still.forget();
                    continue;
                }
            };
            let view = frame.texture.create_view(&Default::default());
            s.renderer.present(&view, config.format, (config.width, config.height));
            gpu.queue().present(frame);
            s.stale = false;
            let pixels = self.output_state.info(&s.output).and_then(|output| ScreenInfo::from_wayland(&output)).map_or(surface, |output| output.pixels);
            outputs.extend(RenderTarget::screen(&s.renderer, surface, pixels));
            self.frame.presented();
            self.presents += 1;
        }
        if self.frame.due() {
            // Launchers wait for this line before stopping the previous wallpaper: it is
            // printed only once a window has really presented an image.
            println!("{}", first_frame_line(wallora_desktop::marker::token().as_deref()));
        }
        let screens = self.output_state.outputs().filter_map(|output| ScreenInfo::from_wayland(&self.output_state.info(&output)?)).collect();
        let cpu_ms = begin.elapsed().as_secs_f64() * 1000.0;
        // The report describes the wallpaper the player was started with.
        let primary = self.wallpapers.get(&self.started_key);
        if let (Some(wallpaper), Some((_, scene, layers))) = (primary, built.into_iter().find(|(folder, _, _)| *folder == self.started_key)) {
            self.diagnostic.frame(wallpaper.assets, gpu, &wallpaper.user, DiagnosticFrame {
                scene, layers, outputs, screens, cpu_ms, gpu_ms,
            });
        }
        self.drawn += 1;
        self.frames += 1;
        self.frame_ms += cpu_ms;
        if self.counted_since.elapsed() >= Duration::from_secs(10) {
            let secs = self.counted_since.elapsed().as_secs_f64();
            println!("{:.0} fps, {:.1} ms per frame of work, {:.0} images/s presented", self.frames as f64 / secs, self.frame_ms / self.frames.max(1) as f64, self.presents as f64 / secs);
            self.frames = 0;
            self.presents = 0;
            self.frame_ms = 0.0;
            self.counted_since = Instant::now();
        }
    }
}

impl Wallpaper {
    /// Rereads the user's values when the app changed them (checked twice a second). The
    /// scripts are started again, so that the values they read at start-up follow too.
    fn reload_values(&mut self) -> Option<Reloaded> {
        if self.values_checked.elapsed() < Duration::from_millis(500) {
            return None;
        }
        self.values_checked = Instant::now();
        let seen = values_mtime(&self.id);
        if seen == self.values_seen {
            return None;
        }
        self.values_seen = seen;
        let user = with_saved_values(&self.defaults, &self.id);
        if user == self.user {
            return None;
        }
        self.user = user;
        let mut error = None;
        if self.host.is_some() {
            let opts = wallora_script::Options { width: self.scene_size.0, height: self.scene_size.1, ..Default::default() };
            self.host = wallora_script::Host::new(&self.base, &self.user, &opts).unwrap_or_else(|e| {
                error = Some(e);
                None
            });
        }
        Some(Reloaded { error })
    }
}

/// Loads a wallpaper folder: its assets, its scene, its values and its scripts. The error
/// says why it could not be read; the caller decides what to do about it.
/// The assets of the wallpapers opened so far, by folder. They live as long as the player
/// (the renderers borrow them for good): a wallpaper given back to a screen, or tried again
/// after a failure, reuses them instead of leaking another copy every time.
static OPENED: std::sync::Mutex<Option<HashMap<PathBuf, &'static Assets>>> = std::sync::Mutex::new(None);

fn assets_of(dir: &Path, shared: Option<PathBuf>) -> Result<&'static Assets, String> {
    let mut opened = OPENED.lock().unwrap_or_else(|e| e.into_inner());
    let opened = opened.get_or_insert_with(HashMap::new);
    let key = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if let Some(assets) = opened.get(&key) {
        return Ok(assets);
    }
    let assets: &'static Assets = Box::leak(Box::new(Assets::for_wallpaper(dir, shared).map_err(|e| e.to_string())?));
    opened.insert(key, assets);
    Ok(assets)
}

fn load_wallpaper(dir: &Path, shared: Option<PathBuf>) -> Result<Wallpaper, String> {
    let assets = assets_of(dir, shared)?;
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).map_err(|e| format!("project.json: {e}"))?).map_err(|e| format!("project.json: {e}"))?;
    let mut base: Scene = from_slice(&assets.get("scene.json").ok_or("no scene.json")?).map_err(|e| format!("scene.json: {e}"))?;
    wallora_render::scene3d::attach_model_materials(&mut base, assets);
    let defaults = project.default_values();
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let user = with_saved_values(&defaults, &id);
    let values_seen = values_mtime(&id);
    let size = base.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let scene_size = (dim("width").max(1), dim("height").max(1));
    let opts = wallora_script::Options { width: scene_size.0, height: scene_size.1, ..Default::default() };
    let (host, script_error) = match wallora_script::Host::new(&base, &user, &opts) {
        Ok(host) => (host, None),
        Err(error) => (None, Some(error)),
    };
    Ok(Wallpaper {
        dir: dir.to_path_buf(),
        project,
        assets,
        base,
        defaults,
        user,
        id,
        values_seen,
        values_checked: Instant::now(),
        scene_size,
        cache: Cache::live(),
        host,
        script_error,
    })
}

/// The wallpaper the player was started with cannot be played: it says why, and stops. No
/// window was opened, and the wallpaper that was there stays.
fn refuse(dir: &Path, error: &str) -> ! {
    eprintln!("wallpaper not loaded ({}): {error}", dir.display());
    std::process::exit(1);
}

/// The defaults with the user's saved values on top (only for properties the wallpaper has).
fn with_saved_values(defaults: &UserValues, id: &str) -> UserValues {
    let mut user = defaults.clone();
    for (k, v) in wallora_library::load_user_values(id) {
        // Wallora's own sound switch is not one of the wallpaper's properties.
        if user.contains_key(&k) || k == wallora_scene::sound::SOUND_KEY || k == wallora_scene::xray::XRAY_SIZE_KEY {
            user.insert(k, v);
        }
    }
    user
}

fn values_mtime(id: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(wallora_library::user_values_path(id)).and_then(|m| m.modified()).ok()
}

/// A point on a screen (logical pixels) as a point of the scene, 0..1 from the top left, through
/// the part of the picture the screen shows (the frame the setup asks for).
fn cover_point(picture: (u32, u32), screen: (u32, u32), frame: Frame, mode: wallora_scene::framing::Mode, p: [f32; 2]) -> [f32; 2] {
    Cover::placed(picture, screen, frame, mode).unproject(p)
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.screens.retain(|s| &s.layer != layer);
        // The screens that are left must be given their wallpaper again.
        self.plan_dirty = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface, configure: LayerSurfaceConfigure, _serial: u32) {
        let Some(i) = self.screens.iter().position(|s| &s.layer == layer) else { return };
        let tall = |(w, h): (u32, u32)| h > w;
        let was = tall(self.screens[i].logical);
        self.screens[i].logical = (configure.new_size.0.max(1), configure.new_size.1.max(1));
        // A screen that turned (or is known for the first time) takes the framing of its shape.
        if tall(self.screens[i].logical) != was {
            self.plan_dirty = true;
        }
        self.configure_screen(i);
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: wl_output::Transform) {
        // The surface was turned: the buffer it takes is turned too, and its size follows.
        let Some(i) = self.screens.iter().position(|s| s.layer.wl_surface() == surface) else { return };
        self.configure_screen(i);
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_screen(qh, output);
        self.report_screens();
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        // The output changed (its mode, its scale or its turn): the surface is configured
        // again for the size it shows now.
        let Some(i) = self.screens.iter().position(|s| s.output == output) else { return };
        self.configure_screen(i);
        self.report_screens();
        // The name of the output may have appeared since: its setup is looked up again.
        self.plan_dirty = true;
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.screens.retain(|s| s.output != output);
        self.report_screens();
        // The screens that are left must be given their wallpaper again.
        self.plan_dirty = true;
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
            self.cursor = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for State {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            let id = e.surface.id().protocol_id();
            match e.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => self.cursor = Some((id, e.position.0 as f32, e.position.1 as f32)),
                PointerEventKind::Leave { .. } => {
                    self.cursor = None;
                    self.left = false;
                    self.right = false;
                }
                // Linux input codes: BTN_LEFT 0x110, BTN_RIGHT 0x111.
                PointerEventKind::Press { button, .. } | PointerEventKind::Release { button, .. } => {
                    let down = matches!(e.kind, PointerEventKind::Press { .. });
                    match button {
                        0x110 => self.left = down,
                        0x111 => self.right = down,
                        _ => {}
                    }
                }
                PointerEventKind::Axis { .. } => {}
            }
        }
    }
}

delegate_registry!(State);

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(State);
wayland_client::delegate_noop!(State: ignore WpViewporter);
wayland_client::delegate_noop!(State: ignore WpViewport);

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let Some(dir) = args.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("usage: wallora-wayland WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--no-sound] [--no-pause]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let shared: Option<PathBuf> = opt("--assets").map(PathBuf::from);
    // The wallpaper the player was started with: the default of every screen that has no
    // setup of its own.
    // One that cannot be played is refused here, before any
    // window exists: it says why, and stops.
    let started = load_wallpaper(&dir, shared.clone()).unwrap_or_else(|error| refuse(&dir, &error));
    let started_key = wallpapers::key(&dir);
    let title = started.project.title.clone();
    let mut diagnostic = LiveReport::new(&started.dir, &started.project, started.assets, Reader::Wayland);
    if let Some(error) = &started.script_error {
        eprintln!("scripts not started: {error}");
        diagnostic.scripts(std::slice::from_ref(error));
    }
    let settings = wallora_desktop::Settings::load();
    let fps: f32 = opt("--fps").and_then(|f| f.parse().ok()).unwrap_or(settings.fps);
    // The setups of the screens: read before the date of the file, so that a file written
    // again in between is read once more.
    let setups_seen = Setups::stamp();
    let setups = Setups::load();
    // The sound the wallpapers themselves carry: played unless --no-sound says otherwise.
    // `--audio` is another thing: the sound that is analysed for the reactive wallpapers.
    let sounds = sounds::Sounds::new(!args.iter().any(|a| a == "--no-sound"));
    let audio = if args.iter().any(|a| a == "--no-audio") {
        None
    } else {
        let c = match opt("--audio") {
            Some(f) => wallora_audio::Capture::file(std::path::Path::new(&f)),
            None => wallora_audio::Capture::system(),
        };
        c.map_err(|e| eprintln!("no sound: {e}")).ok().map(|c| (c, wallora_audio::Analyzer::new()))
    };

    // A compositor restart takes the Wayland socket down with it, and the socket comes back
    // when the compositor does: wait for it here instead of dying, which would use up the
    // unit's restart budget and leave the wallpaper dead until the next apply.
    // `WALLORA_COMPOSITOR_WAIT` caps the wait, in seconds (tests).
    let cap: u64 = std::env::var("WALLORA_COMPOSITOR_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let waited_from = Instant::now();
    let conn = loop {
        match Connection::connect_to_env() {
            Ok(conn) => break conn,
            Err(error) => {
                let waited = waited_from.elapsed().as_secs();
                if waited >= cap {
                    eprintln!("no compositor after {cap} s of waiting: {error}");
                    std::process::exit(1);
                }
                if waited == 0 {
                    println!("compositor absent: {error}; waiting {cap} s before giving up (the restart will try again)");
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };
    let (globals, event_queue) = registry_queue_init(&conn).expect("Wayland registry");
    let qh = event_queue.handle();
    // OpenGL (EGL) can only present on the Wayland connection it was opened with; without it, it
    // reports no usable card. Vulkan ignores it.
    let instance: &'static wgpu::Instance = Box::leak(Box::new(wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(conn.backend())))));
    let now = Instant::now();
    let mut state = State {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh).expect("wl_compositor not available"),
        layer_shell: LayerShell::bind(&globals, &qh).unwrap_or_else(|e| wallora_desktop::failure::give_up(wallora_desktop::failure::NO_LAYER_SHELL, &e.to_string())),
        viewporter: SimpleGlobal::bind(&globals, &qh).ok(),
        display: NonNull::new(conn.backend().display_ptr() as *mut _).expect("display"),
        instance,
        gpu: None,
        screens: Vec::new(),
        pointer: None,
        cursor: None,
        left: false,
        right: false,
        wallpapers: BTreeMap::from([(started_key.clone(), started)]),
        failed: BTreeSet::new(),
        shown: BTreeSet::new(),
        started: dir.clone(),
        started_key: started_key.clone(),
        shared,
        setups,
        setups_seen,
        setups_checked: now,
        plan_dirty: true,
        settings: settings.clone(),
        audio,
        sounds,
        start: now,
        last: now,
        frames: 0,
        presents: 0,
        frame: wallora_desktop::marker::Frame::new(),
        counted_since: now,
        playback: None,
        pause: !args.iter().any(|a| a == "--no-pause"),
        connectors: Vec::new(),
        known: Vec::new(),
        drawn: 0,
        frame_ms: 0.0,
        paused_since: None,
        diagnostic,
    };
    if fps >= wallora_desktop::settings::SCREEN_RATE {
        println!("{title} — fps of the fastest screen");
    } else {
        println!("{title} — {fps} fps");
    }

    if let Err(error) = wallora_report::watch_shutdown() {
        eprintln!("cannot watch for shutdown: {error}");
    }
    let mut event_loop: EventLoop<State> = EventLoop::try_new().expect("event loop");
    WaylandSource::new(conn, event_queue).insert(event_loop.handle()).expect("Wayland source");
    // Outputs are announced after start-up (and can change): the frame period follows the
    // fastest screen's current refresh rate at every frame (ULTRA = that rate exactly).
    let period = move |state: &State| {
        if state.screens.is_empty() {
            return Duration::from_millis(250);
        }
        let hz = state
            .output_state
            .outputs()
            .filter_map(|o| state.output_state.info(&o))
            .filter_map(|i| i.modes.iter().find(|m| m.current).map(|m| m.refresh_rate))
            .filter(|&mhz| mhz > 0)
            .max()
            .map(|mhz| mhz as f32 / 1000.0);
        let game = state.playback.as_ref().is_some_and(|p| p.game_shown());
        Duration::from_secs_f32(1.0 / wallora_desktop::game_rate(wallora_desktop::settings::frame_rate(fps, hz), game).max(1.0))
    };
    event_loop
        .handle()
        .insert_source(Timer::from_duration(period(&state)), move |_, _, state: &mut State| {
            // The next frame is counted from the start of this one, so the drawing time is not
            // added to every period (60 i/s asked gave 27).
            let started = Instant::now();
            state.draw();
            TimeoutAction::ToInstant(started + period(state))
        })
        .expect("timer");
    while !wallora_report::shutdown_requested() {
        if let Err(e) = event_loop.dispatch(None, &mut state) {
            eprintln!("{e}");
            break;
        }
        // An empty desktop is temporary during docking. Keep dispatching wl_output
        // announcements until shutdown or disconnection from the compositor.
    }
    // The report is about the wallpaper the player was started with.
    if let Some(wallpaper) = state.wallpapers.get(&state.started_key) {
        state.diagnostic.finish(wallpaper.assets, &wallpaper.user);
    }
    // The GPU surfaces talk to the compositor while they are destroyed: they go before the
    // Wayland connection (held by the event loop, which would otherwise be dropped first).
    state.screens.clear();
    state.pointer = None;
    drop(event_loop);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_frame_line_carries_the_token_the_launcher_looks_for() {
        // The player started by hand: the words alone.
        assert_eq!(first_frame_line(None), "first frame on screen");
        // Started by the launcher: the token it looks for is in the line.
        assert_eq!(first_frame_line(Some("wallora-frame-abc")), "first frame on screen [wallora-frame-abc]");
    }

    #[test]
    fn the_pointer_goes_through_the_part_of_the_picture_the_screen_shows() {
        // A landscape picture on a portrait screen: the screen shows a strip of it.
        let picture = (1920, 1080);
        let screen = (1080, 1920);
        // The middle of the screen is the middle of the picture, when the screen shows the
        // middle of the picture.
        let centred = cover_point(picture, screen, Frame::CENTRED, wallora_scene::framing::Mode::Fill, [540.0, 960.0]);
        assert!((centred[0] - 0.5).abs() < 1e-5 && (centred[1] - 0.5).abs() < 1e-5, "{centred:?}");
        // The screen shows the left of the picture: the same point of the screen is further
        // left in the picture.
        let left = cover_point(picture, screen, Frame { x: 0.0, y: 0.5, zoom: 1.0 }, wallora_scene::framing::Mode::Fill, [540.0, 960.0]);
        assert!((left[0] - 0.158_203_13).abs() < 1e-5, "{left:?}");
        assert!((left[1] - 0.5).abs() < 1e-5, "{left:?}");
        // The screen shows the right of the picture: the point is further right in it.
        let right = cover_point(picture, screen, Frame { x: 1.0, y: 0.5, zoom: 1.0 }, wallora_scene::framing::Mode::Fill, [540.0, 960.0]);
        assert!((right[0] - 0.841_796_9).abs() < 1e-5, "{right:?}");
    }

    #[test]
    fn the_marker_is_due_only_once_and_only_after_an_image_was_presented() {
        let mut frame = wallora_desktop::marker::Frame::new();
        // No window has presented an image: the launcher must not be told the wallpaper is
        // on screen.
        assert!(!frame.due());
        // The first image presented: the marker is due, once.
        frame.presented();
        assert!(frame.due());
        assert!(!frame.due());
    }
}
