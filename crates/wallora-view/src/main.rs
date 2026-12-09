//! wallora-view WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--desktop] [--no-pause]
//!
//! Settings (fps, playback rules) come from `~/.config/wallora/config.json`, with Wallpaper
//! Engine's keys and presets; `--fps` overrides the file.
//!
//! Plays a scene wallpaper live.
//! - Without `--desktop`: in one window (testing tool). F: fullscreen on/off. Escape: quit.
//! - With `--desktop`: as the desktop background under X11 desktops and GNOME (through
//!   Xwayland): one borderless window per screen, of the X11 "desktop" type, which window
//!   managers keep under every window and out of the task bar and Alt+Tab.
//! - With `--gnome`: native Wayland under GNOME, with the Wallora GNOME extension: one window
//!   per screen titled `@wallora@<connector>`, which the extension hides and shows as the
//!   desktop background (overview included).
//!
//! Audio-reactive wallpapers hear the sound the computer plays (or the given file).
//! Drawing follows Wallpaper Engine's playback rules (pause while a game or a maximized window
//! covers a screen, while the screens sleep…), unless --no-pause.
//! Under GNOME with fractional scaling each screen is drawn at its true pixel size.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wallora_render::{Assets, Cache, Gpu, Layers, Renderer, diagnostics::Cover};
use wallora_report::{Frame as DiagnosticFrame, LiveReport, Reader, RenderTarget, ScreenInfo};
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
    /// The properties' default values; `user` = these + the user's saved values.
    defaults: UserValues,
    /// Wallpaper id (folder name): where the user's values are saved.
    id: String,
    /// When the saved values were last read (their file's modification time).
    values_seen: Option<std::time::SystemTime>,
    values_checked: Instant,
    /// Scene size in pixels.
    size: (u32, u32),
}

/// One window (one screen in desktop mode) and what draws into it.
struct Win {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer<'static>,
    /// The screen's true pixels when Xwayland shows it larger (GNOME fractional scaling).
    native: Option<(u32, u32)>,
    /// The GNOME screen the window covers.
    gnome: Option<wallora_desktop::gnome::Screen>,
    /// Its screen's connector (`--gnome`).
    connector: Option<String>,
    /// The screen this window is on: what tells it from the windows of the other screens.
    key: ScreenKey,
    /// Resized since its last frame: drawn once more even while paused (GNOME resizes the
    /// windows to their screens after start, often behind maximized windows).
    stale: bool,
}

/// What tells a screen apart from the others: its connector under GNOME (the name the
/// extension places the windows by), its position in the X server's coordinates elsewhere
/// (the X11 screens have no connector).
#[derive(Clone, Debug, PartialEq, Eq)]
enum ScreenKey {
    /// The screen's connector (`DP-1`).
    Connector(String),
    /// The screen's position in the X server's coordinates.
    Position(i32, i32),
}

struct Live {
    wins: Vec<Win>,
    gpu: &'static Gpu,
    cache: Cache,
    host: Option<wallora_script::Host>,
    start: Instant,
    last: Instant,
    frames: u32,
    counted_since: Instant,
    frame_ms: f64,
    audio: Option<(wallora_audio::Capture, wallora_audio::Analyzer)>,
    /// Pointer: the window it is over and its position there (None: over no window).
    cursor: Option<(WindowId, [f32; 2])>,
    left: bool,
    right: bool,
    /// With the extension: the pointer as the GNOME extension reports it on D-Bus.
    pointer: Option<wallora_desktop::gnome::PointerSource>,
    /// The last state the windows were placed from (they are looked up again when it changes).
    pointer_last: wallora_desktop::gnome::PointerState,
    /// Whether the extension's first pointer signal arrived (told once in the log).
    pointer_seen: bool,
    /// Wallpaper Engine's playback rules, per screen; None with --no-pause.
    playback: Option<wallora_desktop::Playback>,
    paused_since: Option<Instant>,
    /// Frames drawn since the start.
    drawn: u64,
    /// GNOME's own desktop picture was set from the wallpaper.
    picture_set: bool,
    /// The moment of the next try when the still could not be written yet.
    picture_retry: Option<Instant>,
    /// How many times the still was tried without every screen being captured.
    picture_tries: u32,
    /// The "first frame on screen" marker: printed once, when a window has really presented
    /// an image.
    frame: wallora_desktop::marker::Frame,
    /// The wallpaper the app had applied when this player started: when it changes, another
    /// wallpaper took over, and this one must not give GNOME its picture any more.
    applied: Option<String>,
    screens: Vec<ScreenInfo>,
    /// The screens of the desktop, and the watcher of their changes (mutter's signal under
    /// GNOME, RandR's notifications under X11).
    watcher: Option<wallora_desktop::screens::Watcher>,
    /// The instance the surfaces are made of (the windows created later need it).
    instance: &'static wgpu::Instance,
    /// The moment the screens are looked at again: the compositor may say a screen
    /// appeared before the reader knows it (winit learns of the new output later).
    retry: Option<Instant>,
}

/// What to do with GNOME's still after a capture attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Still {
    /// Every screen was captured: write the picture.
    Write,
    /// A screen could not be captured: try again later.
    Retry,
    /// Too many tries without every screen: stop reading the GPU for nothing.
    GiveUp,
}

/// Tries before giving up on a still that cannot be captured for every screen.
const STILL_TRIES: u32 = 30;
/// Wait between two tries.
const STILL_RETRY: Duration = Duration::from_secs(2);

/// Every screen must be captured, or the picture would be stretched over the whole desktop. A
/// capture can fail for a moment (a resize, a screen being read), so a miss is tried again
/// rather than leaving the session with the older still for good.
fn still_decision(captured: usize, screens: usize, tries: u32) -> Still {
    if captured == screens {
        Still::Write
    } else if tries >= STILL_TRIES {
        Still::GiveUp
    } else {
        Still::Retry
    }
}

/// The line the player prints when its first frame is on screen: the words a human reads,
/// and the token the launcher looks for.
fn first_frame_line(elapsed: Duration, token: Option<&str>) -> String {
    format!("[{:.2} s] first frame on screen (that frame took {:.2} s){}", since_start(), elapsed.as_secs_f32(), wallora_desktop::marker::suffix_of(token))
}

/// The GNOME screen an X11 window covers, and the true pixels to draw it at: the screen's
/// own, when they differ from the window's logical size. The screen is looked up again
/// whenever the window is resized: it may have moved to another screen, and the screen's
/// scale may have changed.
fn x11_binding(screens: &[wallora_desktop::gnome::Screen], pos: (i32, i32), size: (u32, u32)) -> (Option<wallora_desktop::gnome::Screen>, Option<(u32, u32)>) {
    let screen = wallora_desktop::gnome::screen_of(screens, pos, size).cloned();
    let native = screen.as_ref().map(|s| s.native).filter(|&n| n != size);
    (screen, native)
}

/// A point of a window (pixels) as a point of the scene, 0..1 from the top left, through the
/// cover crop of `Renderer::present`.
fn cover_point(scene: (u32, u32), window: (u32, u32), p: [f32; 2]) -> [f32; 2] {
    Cover::new(scene, window).unproject(p)
}

/// The connector each monitor's window is named after, in the monitors' order. The extension
/// places a window by its connector, so an output winit cannot name takes the screen no named
/// monitor claimed: without a connector it had no window at all, and that screen kept GNOME's
/// own picture for the whole session.
fn connectors_for(monitors: &[Option<String>], screens: &[wallora_desktop::gnome::Screen]) -> Vec<Option<String>> {
    let mut taken = vec![false; screens.len()];
    // A monitor winit can name keeps its own name: mutter resolves it, and pairing it with
    // another screen would put the wallpaper on the wrong one.
    let mut out: Vec<Option<String>> = monitors
        .iter()
        .map(|name| match screens.iter().position(|s| Some(s.connector.as_str()) == name.as_deref()) {
            Some(i) => {
                taken[i] = true;
                Some(screens[i].connector.clone())
            }
            None => name.clone(),
        })
        .collect();
    // An output winit cannot name takes a screen no named monitor claimed, in order: without a
    // connector it had no window at all, and that screen kept GNOME's own picture.
    let mut free = screens.iter().enumerate().filter(|(i, _)| !taken[*i]).map(|(_, s)| s.connector.clone());
    for slot in out.iter_mut().filter(|s| s.is_none()) {
        *slot = free.next();
    }
    out
}

/// A window and what draws into it: its surface, its renderer and the size it is drawn at.
fn make_win(
    gpu: &'static Gpu,
    assets: &'static Assets,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    connector: Option<String>,
    key: ScreenKey,
) -> Result<Win, String> {
    let caps = surface.get_capabilities(gpu.adapter());
    let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).or_else(|| caps.formats.first().copied()).ok_or("no surface format")?;
    // Several windows must not wait for the screen one after the other.
    let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::Fifo };
    let size = window.inner_size();
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(gpu.device(), &config);
    println!("window {}×{} at {:?}, present {:?} (offered: {:?})", config.width, config.height, window.outer_position().ok(), present_mode, caps.present_modes);
    let mut renderer = Renderer::new(gpu, Some(assets));
    renderer.enable_timing();
    Ok(Win { window, surface, config, renderer, native: None, gnome: None, connector, key, stale: false })
}

/// A window for a screen that appeared: the window itself, its surface and what draws
/// into it.
fn new_window(
    el: &ActiveEventLoop,
    attrs: winit::window::WindowAttributes,
    instance: &'static wgpu::Instance,
    gpu: &'static Gpu,
    assets: &'static Assets,
    gnome_ext: bool,
    key: ScreenKey,
) -> Result<Win, String> {
    let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
    if gnome_ext {
        window.set_cursor_hittest(false).map_err(|e| format!("cannot make GNOME wallpaper ignore pointer input: {e}"))?;
    }
    let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
    let connector = match &key {
        ScreenKey::Connector(connector) => Some(connector.clone()),
        ScreenKey::Position(_, _) => None,
    };
    make_win(gpu, assets, window, surface, connector, key)
}

struct App {
    wp: Wallpaper,
    max_fps: f32,
    desktop: bool,
    /// Native Wayland windows shown by the Wallora GNOME extension (implies `desktop`).
    gnome_ext: bool,
    settings: wallora_desktop::Settings,
    pause_for_games: bool,
    /// None: no sound; Some(None): the system sound; Some(Some(file)).
    audio: Option<Option<PathBuf>>,
    live: Option<Live>,
    diagnostic: LiveReport,
}

impl App {
    /// The windows the screens need, and the screen each one is for.
    fn window_attributes(&self, el: &ActiveEventLoop, screens: &[wallora_desktop::gnome::Screen]) -> Vec<(ScreenKey, winit::window::WindowAttributes)> {
        let base = Window::default_attributes().with_title(format!("Wallora — {}", self.wp.title));
        if !self.desktop {
            return vec![(ScreenKey::Position(0, 0), base.with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0)))];
        }
        if self.gnome_ext {
            // Fullscreen on its screen; the extension keeps them minimized and shows their
            // content as the background. Fullscreen pins each window to its screen's exact
            // geometry: a plain window is first clamped to the work area (GNOME's panel takes
            // 32 logical pixels: a 2048×1152 screen gave a 2048×1120 window, 2560×1400 real
            // pixels on a 2560×1440 screen) and the extension's later resize of a window that
            // stays on the same screen does not take effect, so the copy then showed bars.
            // The size comes from GNOME itself (winit's monitor sizes are wrong under GNOME).
            let monitors: Vec<_> = el.available_monitors().collect();
            let names: Vec<Option<String>> = monitors.iter().map(|m| m.name()).collect();
            return monitors
                .iter()
                .zip(connectors_for(&names, screens))
                .filter_map(|(m, connector)| {
                    let Some(connector) = connector else {
                        eprintln!("a screen winit cannot name and GNOME does not list: no wallpaper window for it");
                        return None;
                    };
                    let size = screens
                        .iter()
                        .find(|s| s.connector == connector)
                        .map(|s| winit::dpi::LogicalSize::new(s.logical[2], s.logical[3]))
                        .unwrap_or_else(|| m.size().to_logical::<f64>(m.scale_factor()));
                    // This window provides a background texture, so it must not compete with fullscreen apps.
                    //
                    // Not fullscreen: the extension sizes the window on its screen and minimises it,
                    // and mutter mishandles a minimised fullscreen window — it fails an assertion
                    // (`meta_window_set_stack_position_no_sync`) and the window can stay in front of
                    // the whole desktop. A plain window at the screen's size is minimised cleanly.
                    Some((
                        ScreenKey::Connector(connector.clone()),
                        base.clone()
                            .with_title(format!("@wallora@{connector}"))
                            .with_decorations(false)
                            .with_inner_size(size)
                            .with_active(false),
                    ))
                })
                .collect();
        }
        #[cfg(target_os = "linux")]
        use winit::platform::x11::{WindowAttributesExtX11, WindowType};
        el.available_monitors()
            .map(|m| {
                let a = base.clone().with_decorations(false).with_resizable(false).with_position(m.position()).with_inner_size(m.size());
                #[cfg(target_os = "linux")]
                let a = a.with_x11_window_type(vec![WindowType::Desktop]);
                (ScreenKey::Position(m.position().x, m.position().y), a)
            })
            .collect()
    }

    fn start(&mut self, el: &ActiveEventLoop) -> Result<Live, String> {
        if self.desktop && !self.gnome_ext {
            gnome_cursor(el);
        }
        let instance: &'static wgpu::Instance = Box::leak(Box::new(wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(el.owned_display_handle())))));
        // One snapshot of GNOME's screens for the windows and for their true pixel sizes.
        let gnome_screens: Vec<wallora_desktop::gnome::Screen> = if self.gnome_ext {
            wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::gnome::screens(&b)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut made = Vec::new();
        for (key, attrs) in self.window_attributes(el, &gnome_screens) {
            let connector = attrs.title.strip_prefix("@wallora@").map(str::to_string);
            let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
            if self.gnome_ext {
                window.set_cursor_hittest(false).map_err(|e| format!("cannot make GNOME wallpaper ignore pointer input: {e}"))?;
            }
            let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
            made.push((window, surface, connector, key));
        }
        let first = made.first().ok_or("no screen")?;
        println!("[{:.2} s] windows created", since_start());
        let gpu: &'static Gpu = Box::leak(Box::new(Gpu::with_instance(instance, Some(&first.1))?));
        println!("[{:.2} s] GPU ready", since_start());
        let mut wins = Vec::new();
        for (window, surface, connector, key) in made {
            wins.push(make_win(gpu, self.wp.assets, window, surface, connector, key)?);
        }
        // Screens in X11 coordinates, for the playback rules and the true pixel sizes.
        let rects: Vec<wallora_desktop::Rect> = wins
            .iter()
            .map(|w| {
                let p = w.window.outer_position().unwrap_or_default();
                wallora_desktop::Rect { x: p.x, y: p.y, w: w.config.width, h: w.config.height }
            })
            .collect();
        if let Some(screens) = (self.desktop && !self.gnome_ext && std::env::var_os("WALLORA_X11_SIZE").is_none()).then(wallora_desktop::gnome::bus).flatten().and_then(|b| wallora_desktop::gnome::screens(&b)) {
            for (w, r) in wins.iter_mut().zip(&rects) {
                let (screen, native) = x11_binding(&screens, (r.x, r.y), (r.w, r.h));
                w.gnome = screen;
                w.native = native;
                if let Some((nw, nh)) = w.native {
                    println!("window {}×{}: drawn at the screen's true {nw}×{nh}", r.w, r.h);
                }
            }
        }
        // With the extension, each window is named after its screen's connector: the same
        // screens the windows were created from, so each one has its screen.
        if self.gnome_ext {
            for w in wins.iter_mut() {
                w.gnome = gnome_screens.iter().find(|s| w.connector.as_deref() == Some(s.connector.as_str())).cloned();
            }
        }
        // Under Wayland a background window never learns where the pointer is elsewhere — these
        // are minimised and ignore the pointer besides, so the desktop's clicks stay the
        // desktop's. With the extension, the cursor and the desktop's clicks reach the scene
        // through its D-Bus relay instead (`window_event` keeps the winit path for the X11 ones).
        let pointer = if self.gnome_ext {
            let bus = wallora_desktop::gnome::bus();
            let source = bus.as_deref().and_then(wallora_desktop::gnome::PointerSource::start);
            println!("{}", if source.is_some() { "cursor: watching the GNOME extension's pointer relay" } else { "cursor: no pointer relay (dbus-monitor missing or the bus unreachable)" });
            // The shell keeps the extension it loaded at login: one from before the relay never
            // sends anything, and the cursor then stays dead until the next login.
            if bus.as_deref().is_some_and(|b| !wallora_desktop::gnome::extension_feeds_pointer(b)) {
                println!("cursor: the GNOME extension the shell runs does not report the pointer (log in again to load the new one)");
            }
            source
        } else {
            None
        };
        let opts = wallora_script::Options { width: self.wp.size.0, height: self.wp.size.1, ..Default::default() };
        let host = wallora_script::Host::new(&self.wp.base, &self.wp.user, &opts).unwrap_or_else(|e| {
            eprintln!("scripts not started: {e}");
            self.diagnostic.scripts(&[e]);
            None
        });
        println!("{} on {}", self.wp.title, gpu.adapter_name);
        // More frames than the fastest screen shows are never seen (ULTRA follows it exactly).
        let hz = el.available_monitors().filter_map(|m| m.refresh_rate_millihertz()).max().map(|m| m as f32 / 1000.0);
        let rate = wallora_desktop::settings::frame_rate(self.max_fps, hz);
        if rate < self.max_fps {
            self.max_fps = rate;
            println!("fps capped at {} (fastest screen{})", self.max_fps, if hz.is_some() { "" } else { " unknown" });
        }
        let audio = self.audio.as_ref().and_then(|src| {
            let c = match src {
                Some(f) => wallora_audio::Capture::file(f),
                None => wallora_audio::Capture::system(),
            };
            c.map_err(|e| eprintln!("no sound: {e}")).ok().map(|c| (c, wallora_audio::Analyzer::new()))
        });
        let connectors: Vec<String> = if self.gnome_ext { wins.iter().filter_map(|w| w.connector.clone()).collect() } else { Vec::new() };
        let now = Instant::now();
        let mut screens: Vec<_> = wins.iter().filter_map(|win| win.gnome.as_ref().map(ScreenInfo::from_gnome)).collect();
        if screens.is_empty() {
            screens = wallora_report::attached_screens();
        }
        if screens.is_empty() {
            screens = el.available_monitors().map(|monitor| {
                let pixels = monitor.size();
                ScreenInfo {
                    pixels: (pixels.width, pixels.height), scale: Some([monitor.scale_factor(); 2]),
                    refresh_hz: monitor.refresh_rate_millihertz().map(|hz| f64::from(hz) / 1000.0),
                    orientation: None,
                }
            }).collect();
        }
        // The screens of the desktop, and the watcher of their changes: mutter's signal
        // under GNOME, RandR's notifications under X11. Without them the screens are read
        // again when a window is resized, as before.
        let watcher = if self.gnome_ext {
            wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::screens::Watcher::gnome(&b))
        } else if self.desktop {
            wallora_desktop::screens::Watcher::x11(None)
        } else {
            None
        };
        Ok(Live {
            wins,
            screens,
            gpu,
            cache: Cache::live(),
            host,
            start: now,
            last: now,
            frames: 0,
            counted_since: now,
            frame_ms: 0.0,
            audio,
            cursor: None,
            left: false,
            right: false,
            pointer,
            pointer_last: Default::default(),
            pointer_seen: false,
            playback: self.pause_for_games.then(|| wallora_desktop::Playback::start(self.settings.clone(), if self.desktop && !self.gnome_ext { rects } else { Vec::new() }, connectors)),
            paused_since: None,
            drawn: 0,
            picture_set: false,
            picture_retry: None,
            picture_tries: 0,
            frame: wallora_desktop::marker::Frame::new(),
            applied: wallora_desktop::applied_wallpaper(),
            watcher,
            instance,
            retry: None,
        })
    }

    /// Follows the screens: a screen plugged in gets its window, a screen unplugged loses
    /// it, and the screens that changed are looked at again. A window that cannot be made
    /// leaves the reader on the other screens.
    fn follow_screens(&mut self, el: &ActiveEventLoop) {
        if !self.desktop {
            return;
        }
        let diff = self.live.as_mut().and_then(|l| l.watcher.as_mut()).and_then(|w| w.poll());
        let Some(l) = self.live.as_ref() else { return };
        // The compositor may say a screen appeared before the reader knows it (winit
        // learns of the new output a little later): the screens are looked at again then.
        let retry = l.retry.is_some_and(|at| Instant::now() >= at);
        if diff.is_none() && !retry {
            return;
        }
        for line in diff.iter().flat_map(|d| d.lines()) {
            println!("screen: {line}");
        }
        // GNOME's own list of the screens, read again: the windows follow it.
        let screens = if self.gnome_ext {
            wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::gnome::screens(&b)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let wanted = self.window_attributes(el, &screens);
        let gnome_ext = self.gnome_ext;
        let assets = self.wp.assets;
        let Some(l) = self.live.as_mut() else { return };
        let (instance, gpu) = (l.instance, l.gpu);
        // The windows of the screens that are still there keep their place.
        let mut wins: Vec<Option<Win>> = l.wins.drain(..).map(Some).collect();
        let mut taken = vec![false; wins.len()];
        let mut kept: Vec<Win> = Vec::new();
        for (key, attrs) in wanted {
            match wins.iter().enumerate().find(|(i, w)| !taken[*i] && w.as_ref().is_some_and(|w| w.key == key)) {
                Some((i, _)) => {
                    taken[i] = true;
                    if let Some(w) = wins[i].take() {
                        kept.push(w);
                    }
                }
                None => {
                    // A screen that appeared: it gets its window.
                    match new_window(el, attrs, instance, gpu, assets, gnome_ext, key.clone()) {
                        Ok(mut win) => {
                            if let ScreenKey::Connector(connector) = &key {
                                win.gnome = screens.iter().find(|s| &s.connector == connector).cloned();
                            }
                            kept.push(win);
                        }
                        Err(e) => eprintln!("no window for the screen: {e}"),
                    }
                }
            }
        }
        // The windows of the screens that went away are closed.
        l.wins = kept;
        let reported: Vec<ScreenInfo> = l.wins.iter().filter_map(|w| w.gnome.as_ref().map(ScreenInfo::from_gnome)).collect();
        if !reported.is_empty() {
            l.screens = reported;
        }
        // A screen the reader does not know yet (the compositor has not announced it):
        // the screens are looked at again in a moment.
        let expected = l.watcher.as_ref().map(|w| w.screens().len()).unwrap_or(0);
        l.retry = (l.wins.len() < expected).then(|| Instant::now() + Duration::from_millis(500));
    }

    fn draw(&mut self) {
        self.reload_values();
        let wp = &self.wp;
        let gnome_ext = self.gnome_ext;
        let Some(l) = self.live.as_mut() else { return };
        let begin = Instant::now();
        // The extension's pointer, when its state changed: the window it is over and the position
        // there, in the window's pixels — the same values winit gives on the X11 paths.
        if gnome_ext && let Some(source) = &l.pointer {
            let state = source.state();
            if state != l.pointer_last {
                l.pointer_last = state;
                l.left = state.left;
                l.right = state.right;
                let screens: Vec<_> = l.wins.iter().filter_map(|w| w.gnome.clone()).collect();
                let hit = state
                    .position
                    .and_then(|[x, y]| wallora_desktop::gnome::pointer_on_screen(&screens, x, y))
                    .and_then(|(i, p)| l.wins.iter().filter(|w| w.gnome.is_some()).nth(i).map(|w| (w.window.id(), [p[0] as f32, p[1] as f32])));
                l.cursor = hit;
                if !l.pointer_seen && source.received() {
                    l.pointer_seen = true;
                    println!("cursor: the GNOME extension feeds the pointer");
                }
            }
        }
        // While every screen is paused nothing is drawn, and the wallpaper's time stands still.
        // The first second is always drawn, so a wallpaper started behind maximized windows
        // still has a picture (seen in the overview, or when the windows move).
        let warming_up = (l.drawn as f32) < self.max_fps.max(1.0);
        if !warming_up && !l.wins.iter().any(|w| w.stale) && l.playback.as_ref().is_some_and(|p| p.all_paused()) {
            l.paused_since.get_or_insert(begin);
            l.last = begin;
            return;
        }
        if let Some(since) = l.paused_since.take() {
            l.start += begin - since;
        }
        let time = (begin - l.start).as_secs_f32();
        let dt = (begin - l.last).as_secs_f32().clamp(1e-3, 0.1);
        l.last = begin;
        let mut scene = wp.base.clone();
        scene.animate(&wp.user, time as f64);
        let spectrum = l.audio.as_mut().map(|(capture, analyzer)| {
            analyzer.push(&capture.take());
            analyzer.bands(dt)
        });
        let pointer = l.cursor.and_then(|(id, p)| {
            let w = l.wins.iter().find(|w| w.window.id() == id)?;
            Some(cover_point(wp.size, (w.config.width, w.config.height), p))
        });
        l.cache.pointer = pointer;
        if let Some(h) = l.host.as_mut() {
            if let Some(b) = &spectrum {
                let spectra: Vec<_> = wallora_audio::Bands::RESOLUTIONS.iter().map(|&r| (r, b.left(r), b.right(r))).collect();
                h.set_audio(&spectra);
            }
            let [nx, ny] = pointer.unwrap_or([0.5, 0.5]);
            let (w, hh) = (wp.size.0 as f32, wp.size.1 as f32);
            h.set_pointer([nx * w, ny * hh], [nx * w, (1.0 - ny) * hh], l.left, l.right);
            let outcome = h.step(&mut scene, dt);
            self.diagnostic.scripts(&outcome.errors);
            for e in outcome.errors.iter().take(3) {
                eprintln!("script error: {}", e.chars().take(160).collect::<String>());
            }
        }
        let t_script = begin.elapsed();
        let layers = Layers::build_with(&scene, wp.assets, &wp.user, time, &mut l.cache);
        let t_layers = begin.elapsed();
        let mut outputs = Vec::new();
        let mut gpu_ms = None;
        for (i, w) in l.wins.iter_mut().enumerate() {
            // A paused screen keeps its last image.
            if !warming_up && !w.stale && l.playback.as_ref().is_some_and(|p| p.paused(i)) {
                continue;
            }
            let was_stale = std::mem::replace(&mut w.stale, false);
            if let Some(b) = &spectrum {
                w.renderer.set_audio(b.uniforms());
            }
            w.renderer.set_pointer(pointer);
            // Render at a size that covers the screen with the scene's proportions, in the
            // screen's true pixels; `present` stretches it to the window.
            let true_pixels = w.gnome.as_ref().map(|s| s.native).or(w.native).unwrap_or((w.config.width, w.config.height));
            let (ww, wh) = (true_pixels.0 as f32, true_pixels.1 as f32);
            // At most the screen's own resolution (`renderscale` can only lower it).
            let scale = (ww / layers.width.max(1) as f32).max(wh / layers.height.max(1) as f32) * self.settings.render_scale;
            let tw = ((layers.width as f32 * scale).round() as u32).clamp(1, l.gpu.max_texture);
            let th = ((layers.height as f32 * scale).round() as u32).clamp(1, l.gpu.max_texture);
            let t0 = begin.elapsed();
            if let Some(sample) = w.renderer.take_gpu_ms() {
                *gpu_ms.get_or_insert(0.0) += sample;
            }
            self.diagnostic.rendered(w.renderer.render(&layers, tw, th, time).1);
            // Diagnosis: WALLORA_DUMP=DIR saves what is drawn for each screen (first frames and
            // after each resize), with the sizes involved in its name.
            if let Some(dir) = std::env::var_os("WALLORA_DUMP")
                && (l.drawn < 2 || was_stale || l.drawn == 600)
                && let Some((px, pw, ph)) = w.renderer.snapshot()
            {
                let name = format!("screen{}-frame{}-window{}x{}-render{}x{}.png", i + 1, l.drawn, w.config.width, w.config.height, pw, ph);
                if let Some(img) = image::RgbaImage::from_raw(pw, ph, px) {
                    let _ = img.save(std::path::Path::new(&dir).join(name));
                }
            }
            if l.drawn == 0 {
                println!("  first frame, screen {}: scripts {:.2} s, layers (textures) {:.2} s, render (shaders) {:.2} s", i + 1, t_script.as_secs_f32(), (t_layers - t_script).as_secs_f32(), (begin.elapsed() - t0).as_secs_f32());
            }
            let frame = match w.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                _ => {
                    w.surface.configure(l.gpu.device(), &w.config);
                    continue;
                }
            };
            let view = frame.texture.create_view(&Default::default());
            w.renderer.present(&view, w.config.format, (w.config.width, w.config.height));
            w.window.pre_present_notify();
            l.gpu.queue().present(frame);
            let surface = (w.config.width, w.config.height);
            let pixels = if self.desktop { w.gnome.as_ref().map(|screen| screen.native).or(w.native).unwrap_or(surface) } else { surface };
            outputs.extend(RenderTarget::screen(&w.renderer, surface, pixels));
            l.frame.presented();
        }
        if l.frame.due() {
            // The app waits for this line before it stops the previous wallpaper: it is
            // printed only once a window has really presented an image.
            println!("{}", first_frame_line(begin.elapsed(), wallora_desktop::marker::token().as_deref()));
        }
        l.drawn += 1;
        // GNOME shows its own desktop picture where Wallora is not drawn: in the overview
        // without the extension, between two wallpapers with it, and everywhere if a copy
        // failed to follow. It gets a still of the wallpaper once it has settled, so it is
        // never an old one (a still left by an earlier wallpaper).
        if self.desktop && !l.picture_set && l.drawn as f32 >= self.max_fps * 2.0 && l.picture_retry.is_none_or(|at| begin >= at) {
            let shots: Vec<_> = l.wins.iter().filter_map(|w| Some((w.renderer.snapshot()?, w.gnome.clone()?))).collect();
            match still_decision(shots.len(), l.wins.len(), l.picture_tries) {
                Still::Write => {
                    l.picture_set = true;
                    let applied = l.applied.clone();
                    std::thread::spawn(move || gnome_picture(shots, applied));
                }
                Still::Retry => {
                    l.picture_tries += 1;
                    l.picture_retry = Some(begin + STILL_RETRY);
                    if l.picture_tries == 1 {
                        eprintln!("still not written yet: {} of {} screens captured", shots.len(), l.wins.len());
                    }
                }
                Still::GiveUp => {
                    l.picture_set = true;
                    eprintln!("still not written: only {} of {} screens could be captured", shots.len(), l.wins.len());
                }
            }
        }
        let cpu_ms = begin.elapsed().as_secs_f64() * 1000.0;
        self.diagnostic.frame(wp.assets, l.gpu, &wp.user, DiagnosticFrame {
            scene, layers, outputs, screens: l.screens.clone(), cpu_ms, gpu_ms,
        });
        l.frame_ms += cpu_ms;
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

/// Over the wallpaper the pointer is an X11 one, which Xwayland draws at its whole scale and
/// mutter then shrinks per screen: it would look smaller than over other windows. GNOME's own
/// theme and size, times Xwayland's scale, make it the same. Set before any window exists.
fn gnome_cursor(el: &ActiveEventLoop) {
    use wallora_desktop::gnome;
    let Some(screens) = gnome::bus().and_then(|b| gnome::screens(&b)) else { return };
    let Some(k) = el.available_monitors().find_map(|m| {
        let (p, z) = (m.position(), m.size());
        gnome::xwayland_scale(&screens, (p.x, p.y), (z.width, z.height))
    }) else {
        return;
    };
    let Some((theme, size)) = gnome::cursor(&gnome::shell_root()) else { return };
    // SAFETY: called on the main thread before any window, audio or watcher thread starts.
    unsafe {
        std::env::set_var("XCURSOR_THEME", &theme);
        std::env::set_var("XCURSOR_SIZE", (size * k).to_string());
    }
    println!("pointer: {theme}, size {size} × {k}");
}

/// A rendered picture: RGBA pixels, width, height.
type Shot = (Vec<u8>, u32, u32);

/// Where GNOME's picture was before Wallora replaced it.
fn saved_background_path() -> Option<PathBuf> {
    wallora_desktop::Settings::path().map(|p| p.with_file_name("gnome-background-before.json"))
}

/// The home the still is written in: GNOME Shell's own, so the shell's user can read
/// the picture. The reader's own home is another one when GNOME runs in a container, and the
/// shell's user could not read the picture there.
fn still_home(shell: Option<PathBuf>, reader: Option<PathBuf>) -> Option<PathBuf> {
    shell.or(reader)
}

/// Where the still is written, and the URI GNOME reads it at: the path the shell sees,
/// for the URI, and the same path through the shell's own root, for the writing.
fn still_paths(root: &Path, home: &Path, name: &str) -> (PathBuf, String) {
    let inside = home.join(".cache/wallora").join(name);
    let outside = root.join(inside.strip_prefix("/").unwrap_or(&inside));
    (outside, format!("file://{}", inside.display()))
}

/// Whether this player may still give GNOME its picture: the app applied another wallpaper
/// since this player started, and that one writes its own still — two stills would fight
/// over GNOME's picture, and the last one written would win.
fn may_write_still(started: Option<&str>, applied: Option<&str>) -> bool {
    started == applied
}

/// Gives GNOME a still of the wallpaper as its desktop picture, spanned over the screens as
/// they are laid out. GNOME's own picture is saved first (`--restore-background` puts it back).
fn gnome_picture(shots: Vec<(Shot, wallora_desktop::gnome::Screen)>, applied: Option<String>) {
    use image::{imageops, RgbaImage};
    use wallora_desktop::gnome;
    let (Some(bus), root) = (gnome::bus(), gnome::shell_root()) else { return };
    // The picture belongs to the shell: it is written in the shell's own home, and GNOME
    // reads it at the path the shell sees.
    let Some(home) = still_home(gnome::shell_home(), std::env::var_os("HOME").map(PathBuf::from)) else { return };
    // Another wallpaper took over while the still was being captured: it writes its own
    // still, and this one would show the old background in the overview.
    if !may_write_still(applied.as_deref(), wallora_desktop::applied_wallpaper().as_deref()) {
        eprintln!("GNOME desktop picture: not written, another wallpaper was applied");
        return;
    }
    // The picture covers the screens' bounding box, at the finest screen scale.
    let (mut x0, mut y0, mut x1, mut y1, mut f) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN, 1.0f64);
    for (_, s) in &shots {
        let [x, y, w, h] = s.logical;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
        f = f.max(s.native.0 as f64 / w);
    }
    let mut canvas = RgbaImage::new(((x1 - x0) * f).round() as u32, ((y1 - y0) * f).round() as u32);
    for ((rgba, tw, th), s) in shots {
        let Some(img) = RgbaImage::from_raw(tw, th, rgba) else { return };
        let [x, y, w, h] = s.logical;
        let (rw, rh) = (((w * f).round() as u32).max(1), ((h * f).round() as u32).max(1));
        // The same centred crop as on the screen.
        let (cw, ch) = if tw as f64 / th as f64 > rw as f64 / rh as f64 { ((th as f64 * rw as f64 / rh as f64) as u32, th) } else { (tw, (tw as f64 * rh as f64 / rw as f64) as u32) };
        let part = imageops::crop_imm(&img, (tw - cw) / 2, (th - ch) / 2, cw, ch).to_image();
        let part = imageops::resize(&part, rw, rh, imageops::FilterType::Triangle);
        imageops::overlay(&mut canvas, &part, ((x - x0) * f).round() as i64, ((y - y0) * f).round() as i64);
    }
    let Some(before) = gnome::background(&root) else { return };
    // Two file names in turn, so GNOME sees a new picture each time.
    let name = if before.uri.ends_with("wallora-a.png") { "wallora-b.png" } else { "wallora-a.png" };
    let (outside, uri) = still_paths(&root, &home, name);
    if std::fs::create_dir_all(outside.parent().unwrap_or(&outside)).is_err() || canvas.save(&outside).is_err() {
        eprintln!("GNOME picture not written: {}", outside.display());
        return;
    }
    if !before.uri.contains("/.cache/wallora/")
        && let Some(p) = saved_background_path() {
            let json = serde_json::json!({ "picture-uri": before.uri, "picture-uri-dark": before.uri_dark, "picture-options": before.options });
            let _ = std::fs::create_dir_all(p.parent().unwrap_or(&p)).and_then(|_| std::fs::write(&p, json.to_string()));
        }
    let ok = gnome::set_background(&root, &bus, &gnome::Background { uri: uri.clone(), uri_dark: uri, options: "spanned".into() });
    if ok {
        // The token marks the line the app waits for: a script error cannot be taken for it.
        println!("{}{}", wallora_desktop::marker::STILL_LINE, wallora_desktop::marker::suffix());
    } else {
        println!("GNOME desktop picture not set");
    }
}

/// Puts back GNOME's own desktop picture, as it was before Wallora.
fn restore_background() -> bool {
    use wallora_desktop::gnome;
    let Some(p) = saved_background_path() else { return false };
    let Some(v) = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return false };
    let (Some(uri), Some(dark), Some(options)) = (v["picture-uri"].as_str(), v["picture-uri-dark"].as_str(), v["picture-options"].as_str()) else { return false };
    let Some(bus) = gnome::bus() else { return false };
    let b = gnome::Background { uri: uri.into(), uri_dark: dark.into(), options: options.into() };
    gnome::set_background(&gnome::shell_root(), &bus, &b) && std::fs::remove_file(&p).is_ok()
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

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let desktop = self.desktop;
        let Some(l) = self.live.as_mut() else { return };
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event: KeyEvent { logical_key, state: ElementState::Pressed, .. }, .. } if !desktop => match logical_key {
                Key::Named(NamedKey::Escape) => el.exit(),
                Key::Character(c) if c.eq_ignore_ascii_case("f") => {
                    for w in &l.wins {
                        let full = w.window.fullscreen().is_none();
                        w.window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
                    }
                }
                _ => {}
            },
            WindowEvent::Resized(size) => {
                let gnome_ext = self.gnome_ext;
                let desktop = self.desktop;
                if let Some(w) = l.wins.iter_mut().find(|w| w.window.id() == id) {
                    if (w.config.width, w.config.height) != (size.width.max(1), size.height.max(1)) {
                        println!("window resized to {}×{}", size.width, size.height);
                    }
                    w.config.width = size.width.max(1);
                    w.config.height = size.height.max(1);
                    // The screen may have moved, turned or changed scale: reread its true size
                    // so the scene is rendered for the right pixels.
                    if gnome_ext {
                        if let Some(connector) = w.connector.clone() {
                            w.gnome = wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::gnome::screens(&b)).and_then(|screens| screens.into_iter().find(|s| s.connector == connector));
                        }
                    } else if desktop && std::env::var_os("WALLORA_X11_SIZE").is_none() {
                        // The same without the extension: the window may be on another screen
                        // now, and the screen's scale may have changed.
                        let pos = w.window.outer_position().unwrap_or_default();
                        let screens = wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::gnome::screens(&b)).unwrap_or_default();
                        let (screen, native) = x11_binding(&screens, (pos.x, pos.y), (w.config.width, w.config.height));
                        w.gnome = screen;
                        w.native = native;
                    }
                    w.surface.configure(l.gpu.device(), &w.config);
                    w.stale = true;
                    w.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => l.cursor = Some((id, [position.x as f32, position.y as f32])),
            WindowEvent::CursorLeft { .. } => {
                if l.cursor.is_some_and(|(c, _)| c == id) {
                    l.cursor = None;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                match button {
                    winit::event::MouseButton::Left => l.left = down,
                    winit::event::MouseButton::Right => l.right = down,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if wallora_report::shutdown_requested() {
            el.exit();
            return;
        }
        // The screens are followed: a screen plugged in gets its window.
        self.follow_screens(el);
        let Some(last) = self.live.as_ref().map(|l| l.last) else { return };
        // Next frame at the wanted rate.
        let next = last + Duration::from_secs_f32(1.0 / self.max_fps.max(1.0));
        if Instant::now() >= next {
            self.draw();
            // Counted from the start of the frame just drawn, so the drawing time is not
            // added to every period (240 i/s asked gave about 70).
            let started = self.live.as_ref().map_or_else(Instant::now, |l| l.last);
            el.set_control_flow(ControlFlow::WaitUntil(started + Duration::from_secs_f32(1.0 / self.max_fps.max(1.0))));
        } else {
            el.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}

/// The defaults with the user's saved values on top (only for properties the wallpaper has).
fn with_saved_values(defaults: &UserValues, id: &str) -> UserValues {
    let mut user = defaults.clone();
    for (k, v) in wallora_library::load_user_values(id) {
        if user.contains_key(&k) {
            user.insert(k, v);
        }
    }
    user
}

fn values_mtime(id: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(wallora_library::user_values_path(id)).and_then(|m| m.modified()).ok()
}

impl App {
    /// Rereads the user's values when the app changed them (checked twice a second). Scripts are
    /// started again so that values they read at start-up follow too.
    fn reload_values(&mut self) {
        let wp = &mut self.wp;
        if wp.values_checked.elapsed() < Duration::from_millis(500) {
            return;
        }
        wp.values_checked = Instant::now();
        let seen = values_mtime(&wp.id);
        if seen == wp.values_seen {
            return;
        }
        wp.values_seen = seen;
        let user = with_saved_values(&wp.defaults, &wp.id);
        if user == wp.user {
            return;
        }
        wp.user = user;
        println!("properties changed");
        if let Some(l) = self.live.as_mut()
            && l.host.is_some()
        {
            let opts = wallora_script::Options { width: wp.size.0, height: wp.size.1, ..Default::default() };
            l.host = wallora_script::Host::new(&wp.base, &wp.user, &opts).unwrap_or_else(|error| {
                self.diagnostic.scripts(&[error]);
                None
            });
        }
    }
}

/// When the process started, for the start-up timings printed in the log.
static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn since_start() -> f32 {
    T0.get().map_or(0.0, |t| t.elapsed().as_secs_f32())
}

fn main() {
    T0.get_or_init(Instant::now);
    // For launchers: exit status 0 when the Wallora GNOME extension answers.
    if std::env::args().any(|a| a == "--has-gnome-extension") {
        let ok = wallora_desktop::gnome::bus().and_then(|b| wallora_desktop::gnome::shell_windows(&b, &mut Vec::new())).is_some();
        std::process::exit(if ok { 0 } else { 1 });
    }
    if std::env::args().any(|a| a == "--restore-background") {
        println!("{}", if restore_background() { "GNOME desktop picture restored" } else { "nothing to restore" });
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let Some(dir) = args.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("usage: wallora-view WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--desktop | --gnome]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let assets: &'static Assets = Box::leak(Box::new(Assets::for_wallpaper(&dir, opt("--assets").map(PathBuf::from)).expect("open wallpaper")));
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).expect("project.json")).expect("project.json");
    let mut base: Scene = from_slice(&assets.get("scene.json").expect("scene.json")).expect("scene.json");
    wallora_render::scene3d::attach_model_materials(&mut base, assets);
    let defaults = project.default_values();
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let user = with_saved_values(&defaults, &id);
    let size = base.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let values_seen = values_mtime(&id);
    let wp = Wallpaper { title: project.title.clone(), assets, base, user, defaults, id, values_seen, values_checked: Instant::now(), size: (dim("width").max(1), dim("height").max(1)) };
    let gnome_ext = args.iter().any(|a| a == "--gnome");
    let desktop = gnome_ext || args.iter().any(|a| a == "--desktop");
    let settings = wallora_desktop::Settings::load();
    let max_fps = opt("--fps").and_then(|f| f.parse().ok()).unwrap_or(if desktop { settings.fps } else { 60.0 });
    if desktop {
        println!("quality: {} preset, {max_fps} fps, render scale {}", settings.preset, settings.render_scale);
    }
    // Mutter crashes take the Wayland socket down with the shell, and the socket comes back
    // when GNOME Shell restarts (measured outage: 20 s, 03:38:49 → 03:39:09). The event loop
    // cannot be built twice in a process (winit's limit), so on a dead socket wait here,
    // then fail: systemd's restart brings a fresh process, which connects once the socket
    // is back. `WALLORA_COMPOSITOR_WAIT` caps the wait, in seconds (tests).
    let cap: u64 = std::env::var("WALLORA_COMPOSITOR_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let mut builder = EventLoop::builder();
    // The desktop window type exists only under X11 (Xwayland under GNOME).
    #[cfg(target_os = "linux")]
    if gnome_ext {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        builder.with_wayland();
    } else if desktop {
        use winit::platform::x11::EventLoopBuilderExtX11;
        builder.with_x11();
    }
    let el = match builder.build() {
        Ok(el) => el,
        Err(error) => {
            println!("compositor absent: {error}; waiting {cap} s before giving up (the restart will try again)");
            std::thread::sleep(Duration::from_secs(cap));
            eprintln!("no compositor after {cap} s of waiting");
            std::process::exit(1);
        }
    };
    let audio = if args.iter().any(|a| a == "--no-audio") { None } else { Some(opt("--audio").map(PathBuf::from)) };
    let pause_for_games = !args.iter().any(|a| a == "--no-pause");
    let reader = if gnome_ext { Reader::Gnome } else if desktop { Reader::Desktop } else { Reader::View };
    let diagnostic = LiveReport::new(&dir, &project, assets, reader);
    if let Err(error) = wallora_report::watch_shutdown() {
        eprintln!("cannot watch for shutdown: {error}");
    }
    let mut app = App { wp, max_fps, desktop, gnome_ext, settings, pause_for_games, audio, live: None, diagnostic };
    let result = el.run_app(&mut app);
    app.diagnostic.finish(app.wp.assets, &app.wp.user);
    result.expect("run");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_winit_cannot_name_still_gets_a_window() {
        let screen = |connector: &str| wallora_desktop::gnome::Screen {
            logical: [0.0, 0.0, 1920.0, 1080.0],
            native: (1920, 1080),
            scale: 1.0,
            refresh_hz: None,
            transform: 0,
            primary: false,
            connector: connector.to_string(),
        };
        let screens = vec![screen("DP-1"), screen("HDMI-1")];
        let some = |c: &str| Some(c.to_string());
        // The output winit cannot name takes the screen no other monitor claimed.
        assert_eq!(connectors_for(&[some("DP-1"), None], &screens), vec![some("DP-1"), some("HDMI-1")]);
        // A name GNOME's list does not have is kept: mutter may still resolve it, and pairing it
        // with another screen would put the wallpaper on the wrong one.
        assert_eq!(connectors_for(&[some("HDMI-A-1")], &screens), vec![some("HDMI-A-1")]);
        // Two outputs winit cannot name take the two screens, in order.
        assert_eq!(connectors_for(&[None, None], &screens), vec![some("DP-1"), some("HDMI-1")]);
        // Nothing left to claim: its own name, as before.
        assert_eq!(connectors_for(&[some("DP-1"), some("DP-2")], &[screen("DP-1")]), vec![some("DP-1"), some("DP-2")]);
        // No screens list at all (the bus is unreachable): the names winit gives are kept, and
        // an output without a name still has no connector.
        assert_eq!(connectors_for(&[some("DP-1"), None], &[]), vec![some("DP-1"), None]);
    }

    #[test]
    fn a_resized_window_is_drawn_for_the_screen_it_is_on_now() {
        let screen = |x: f64, y: f64, w: f64, h: f64, nw: u32, nh: u32, connector: &str| wallora_desktop::gnome::Screen {
            logical: [x, y, w, h],
            native: (nw, nh),
            scale: 1.0,
            refresh_hz: None,
            transform: 0,
            primary: false,
            connector: connector.to_string(),
        };
        let screens = vec![
            screen(0.0, 0.0, 1920.0, 1080.0, 3840, 2160, "DP-1"),
            screen(1920.0, 0.0, 1920.0, 1080.0, 1920, 1080, "HDMI-1"),
        ];
        // The window on the first screen is drawn at the screen's true pixels.
        let (found, native) = x11_binding(&screens, (0, 0), (1920, 1080));
        assert_eq!(found.map(|s| s.connector), Some("DP-1".to_string()));
        assert_eq!(native, Some((3840, 2160)));
        // After a resize that moved it to the other screen, the screen is looked up again:
        // the true pixels of the screen it is on now, not the ones it had.
        let (found, native) = x11_binding(&screens, (1920, 0), (1920, 1080));
        assert_eq!(found.map(|s| s.connector), Some("HDMI-1".to_string()));
        assert_eq!(native, None);
    }

    #[test]
    fn the_still_is_written_where_gnome_reads_it() {
        // The shell's own home, and its own root: another one when GNOME runs in a container.
        let root = Path::new("/proc/42/root");
        let home = Path::new("/srv/gnome/home");
        let (outside, uri) = still_paths(root, home, "wallora-a.png");
        // GNOME reads the still at the path the shell sees...
        assert_eq!(uri, "file:///srv/gnome/home/.cache/wallora/wallora-a.png");
        // ...and the file is written there, through the shell's own root.
        assert_eq!(outside, root.join("srv/gnome/home/.cache/wallora/wallora-a.png"));
        // Without a root of its own (GNOME not in a container), both are the same path.
        let (outside, uri) = still_paths(Path::new("/"), home, "wallora-b.png");
        assert_eq!(outside, Path::new("/srv/gnome/home/.cache/wallora/wallora-b.png"));
        assert_eq!(uri, "file:///srv/gnome/home/.cache/wallora/wallora-b.png");
    }

    #[test]
    fn the_still_is_written_in_the_shells_own_home() {
        // GNOME Shell's own home: the picture is written there, and GNOME reads it there.
        assert_eq!(still_home(Some("/srv/gnome/home".into()), Some("/srv/gnome/reader".into())), Some(PathBuf::from("/srv/gnome/home")));
        // Without the shell's home (its environment cannot be read), the reader's own is used.
        assert_eq!(still_home(None, Some("/srv/gnome/reader".into())), Some(PathBuf::from("/srv/gnome/reader")));
        assert_eq!(still_home(None, None), None);
    }

    #[test]
    fn a_replaced_wallpaper_does_not_give_gnome_its_picture() {
        // The wallpaper this player shows is the one the app applied: it gives GNOME its
        // still.
        assert!(may_write_still(Some("/srv/gnome/wallpapers/a"), Some("/srv/gnome/wallpapers/a")));
        // Another wallpaper was applied since: that one writes its own still, and this one
        // would show the old background in the overview.
        assert!(!may_write_still(Some("/srv/gnome/wallpapers/a"), Some("/srv/gnome/wallpapers/b")));
        // No wallpaper applied at all: the still is written as before.
        assert!(may_write_still(None, None));
    }

    #[test]
    fn the_still_is_retried_until_every_screen_is_captured() {
        assert_eq!(still_decision(2, 2, 0), Still::Write);
        // A screen missed: nothing is written, and the first miss is not the end of it.
        assert_eq!(still_decision(1, 2, 0), Still::Retry);
        assert_eq!(still_decision(1, 2, 29), Still::Retry);
        assert_eq!(still_decision(1, 2, 30), Still::GiveUp);
    }
}
