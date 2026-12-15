//! wallora-view WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--no-sound] [--desktop] [--no-pause]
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

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use wallora_desktop::assign::Setups;
use wallora_render::{Assets, Cache, Gpu, Layers, Renderer, diagnostics::Cover};
use wallora_report::{Frame as DiagnosticFrame, LiveReport, Reader, RenderTarget, ScreenInfo};
use wallora_scene::{from_slice, framing::Frame, Project, Scene, UserValues};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

#[path = "sounds.rs"]
mod sounds;

struct Wallpaper {
    title: String,
    /// The folder it was opened from, as it was named: its own name is the wallpaper's id.
    dir: PathBuf,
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

/// What one wallpaper keeps between frames while it is played: the screens that show it
/// share one cache, one script host and one set of layers, built once per frame.
struct Playing {
    /// The wallpaper the screens were given; `None`: the one the player was started with.
    wp: Option<Wallpaper>,
    cache: Cache,
    host: Option<wallora_script::Host>,
}

impl Playing {
    /// The wallpaper this is; `started` is the one the player was started with.
    fn wallpaper<'a>(&'a self, started: &'a Wallpaper) -> &'a Wallpaper {
        self.wp.as_ref().unwrap_or(started)
    }

    /// The folder this is; `None` for the one the player was started with.
    fn dir(&self) -> Option<&Path> {
        self.wp.as_ref().map(|w| w.dir.as_path())
    }
}

/// One window (one screen in desktop mode) and what draws into it.
struct Win {
    window: Arc<Window>,
    /// When to put the window at its screen's place again (after the window manager resized it).
    place_again: Option<Instant>,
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
    /// Which wallpaper the window shows: an index in `Live::playing` (0: the started-with one).
    playing: usize,
    /// The part of the picture the screen shows (moved and zoomed by the user).
    frame: Frame,
    /// Window orientation used for the last setup, before any subsequent resize.
    framed_portrait: bool,
    /// Resized since its last frame: drawn once more even while paused (GNOME resizes the
    /// windows to their screens after start, often behind maximized windows).
    stale: bool,
    /// Frames drawn since the window was given its wallpaper: the picture of the whole scene is
    /// saved for the framing window once it has settled.
    drawn_here: u32,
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
    /// What is played: the started-with wallpaper first, then the ones the screens were given.
    playing: Vec<Playing>,
    start: Instant,
    last: Instant,
    frames: u32,
    counted_since: Instant,
    frame_ms: f64,
    /// WALLORA_PROFILE: milliseconds spent per stage since the last report (scripts, layers,
    /// render, present, GPU) and the render sizes.
    profile: [f64; 5],
    audio: Option<(wallora_audio::Capture, wallora_audio::Analyzer)>,
    /// Pointer: the window it is over and its position there (None: over no window).
    cursor: Option<(WindowId, [f32; 2])>,
    left: bool,
    right: bool,
    /// With the extension: the pointer as the GNOME extension reports it on D-Bus.
    pointer: Option<wallora_desktop::gnome::PointerSource>,
    /// The last state the windows were placed from (they are looked up again when it changes).
    pointer_last: wallora_desktop::gnome::PointerState,
    /// When the cursor last moved or a button changed.
    pointer_moved: Option<Instant>,
    /// Whether the extension's first pointer signal arrived (told once in the log).
    pointer_seen: bool,
    /// On an X11 desktop: the windows let the clicks through to the desktop, and the pointer is
    /// read from the X server.
    x11_input: Option<wallora_desktop::x11_input::X11Input>,
    x11_last: wallora_desktop::x11_input::X11Pointer,
    /// On an X11 desktop the windows are created hidden and shown once they have presented an
    /// image. Measured under Openbox (picom): a window shown at once had no image for 0.4 s,
    /// faded in over the old wallpaper — neither wallpaper on the screen — before the new one
    /// appeared.
    hidden: bool,
    /// When the hidden windows were shown, and how long the app is kept waiting after that
    /// before it stops the old wallpaper: with a compositor, the time its fade-in takes
    /// (measured under Openbox with picom: the old wallpaper faded out while the new one faded
    /// in, and the desktop's own background showed between them).
    shown_at: Option<Instant>,
    settle: Duration,
    /// Wallpaper Engine's playback rules, per screen; None with --no-pause.
    playback: Option<wallora_desktop::Playback>,
    /// The screens the playback rules were started with, by connector (GNOME with the
    /// extension): they index `playback`, and it is started again when they change.
    playback_screens: Vec<String>,
    paused_since: Option<Instant>,
    /// Frames drawn since the start.
    drawn: u64,
    /// GNOME's own desktop picture was set from what the screens show now.
    picture_set: bool,
    /// The frame count from which the still may be taken: two seconds after the last change
    /// of what a screen shows, so that the new wallpaper has settled.
    picture_from: u64,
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
    /// The wallpapers whose whole scene was saved for the framing window by this player.
    scenes_saved: std::collections::HashSet<PathBuf>,
}

impl Live {
    /// What the screens show changed: GNOME's still is taken again once it has settled.
    fn picture_again(&mut self) {
        self.picture_set = false;
        self.picture_from = self.drawn;
        self.picture_retry = None;
        self.picture_tries = 0;
    }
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
/// A surface error: with no graphics backend at all (no Vulkan driver, no GL), wgpu fails here
/// before any adapter is looked for, and that is said as « no graphics adapter ».
fn surface_error(e: wgpu::CreateSurfaceError) -> String {
    let e = e.to_string();
    if e.contains("any enabled backend") { format!("{}: {e}", wallora_render::gpu::NO_ADAPTER) } else { e }
}

/// Whether the player's display accepts a connection: the X server of `$DISPLAY` with the
/// key of `$XAUTHORITY` (a server that refuses the key is not ready yet), or GNOME's Wayland
/// socket with the extension.
fn display_answers(gnome_ext: bool) -> bool {
    if gnome_ext {
        let Some(name) = std::env::var_os("WAYLAND_DISPLAY").filter(|n| !n.is_empty()) else { return false };
        let path = PathBuf::from(&name);
        let path = if path.is_absolute() { path } else { std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_default().join(path) };
        std::os::unix::net::UnixStream::connect(path).is_ok()
    } else {
        wallora_desktop::X11Windows::connect(None).is_some()
    }
}

/// Waits until the display answers, looking every half second, at most `cap`. Says once that
/// it waits, and how long it waited when the display came.
fn wait_for_display(gnome_ext: bool, cap: Duration) -> bool {
    const STEP: Duration = Duration::from_millis(500);
    let t0 = Instant::now();
    let mut said = false;
    loop {
        if display_answers(gnome_ext) {
            if said {
                println!("display there after {:.1} s", t0.elapsed().as_secs_f32());
            }
            return true;
        }
        if t0.elapsed() >= cap {
            return false;
        }
        if !said {
            println!("display absent or not ready; looking again every 0.5 s for {} s (the restart will try again)", cap.as_secs());
            said = true;
        }
        std::thread::sleep(STEP);
    }
}

/// The exit status once the display did not come within the wait: 1 lets systemd start the
/// player again (a mutter crash: the shell comes back within seconds); `failure::EXIT` stops it
/// for good when it was made for a GNOME session whose shell is gone.
fn exit_after_wait(gnome_ext: bool, shell_running: bool) -> i32 {
    if gnome_ext && !shell_running { wallora_desktop::failure::EXIT } else { 1 }
}

/// Whether a GNOME Shell of this user runs (the login screen's own shell belongs to `gdm`).
fn my_shell_running() -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(me) = std::fs::metadata("/proc/self").map(|m| m.uid()) else { return true };
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { return false };
        std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "gnome-shell")
            && std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == me)
    })
}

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

/// The size whose proportions the picture is cut with: what is seen of it. Under GNOME the
/// extension stretches the window over its whole screen, and mutter may keep the window at the
/// work area's size (2560×1400 on a 2560×1440 screen): the screen is what is seen.
fn seen_size(gnome_ext: bool, window: (u32, u32), screen: Option<(u32, u32)>) -> (u32, u32) {
    if gnome_ext { screen.unwrap_or(window) } else { window }
}

/// A point of a window (pixels) as a point of the scene, 0..1 from the top left, through the
/// cover crop of `Renderer::present` and the part of the picture the screen shows.
fn cover_point(scene: (u32, u32), window: (u32, u32), frame: Frame, mode: wallora_scene::framing::Mode, p: [f32; 2]) -> Option<[f32; 2]> {
    let point = Cover::placed(scene, window, frame, mode).unproject(p);
    point.iter().all(|v| (0.0..=1.0).contains(v)).then_some(point)
}

/// How long after the cursor stops a cursor effect is still drawn at the screen's rate (the
/// effect's own easing, ripples, catch up).
const CURSOR_FAST_FOR: Duration = Duration::from_millis(300);

/// Whether the wallpaper is drawn at the screen's rate now: a shader reads the cursor and the
/// cursor moved a moment ago.
fn cursor_effect_moving(moved: Option<Instant>, reads_pointer: bool, now: Instant) -> bool {
    reads_pointer && moved.is_some_and(|t| now.saturating_duration_since(t) < CURSOR_FAST_FOR)
}

/// A global GNOME position (logical pixels) in the true pixels of `screen`, from its top left:
/// outside the screen too.
fn screen_pixels(screen: &wallora_desktop::gnome::Screen, [x, y]: [f64; 2]) -> [f32; 2] {
    let [sx, sy, sw, sh] = screen.logical;
    [((x - sx) * screen.native.0 as f64 / sw) as f32, ((y - sy) * screen.native.1 as f64 / sh) as f32]
}

/// Like `cover_point`, for a point outside the window too (the pointer over another screen):
/// where it lies relative to this screen's picture, beyond 0..1.
fn outside_point(scene: (u32, u32), window: (u32, u32), frame: Frame, mode: wallora_scene::framing::Mode, p: [f32; 2]) -> [f32; 2] {
    Cover::placed(scene, window, frame, mode).unproject(p)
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
    Ok(Win { window, place_again: None, surface, config, renderer, native: None, gnome: None, connector, key, playing: 0, frame: Frame::CENTRED, framed_portrait: false, stale: false, drawn_here: 0 })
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
    let surface = instance.create_surface(window.clone()).map_err(surface_error)?;
    let connector = match &key {
        ScreenKey::Connector(connector) => Some(connector.clone()),
        ScreenKey::Position(_, _) => None,
    };
    make_win(gpu, assets, window, surface, connector, key)
}

struct App {
    wp: Wallpaper,
    /// The folder the player was started with, and the assets folder the wallpapers share.
    started_dir: PathBuf,
    assets_dir: Option<PathBuf>,
    /// What each screen shows and how, as the application saved it (`screens.json`), and
    /// when the file was read.
    setups: Setups,
    setups_seen: Option<SystemTime>,
    setups_checked: Instant,
    /// The assets of the wallpapers opened for a screen: one given back to a screen later is
    /// not opened twice.
    opened: HashMap<PathBuf, &'static Assets>,
    /// The folders that could not be loaded: the player says it once for each of them.
    failed: BTreeSet<PathBuf>,
    max_fps: f32,
    /// The fastest screen's refresh rate: the rate a cursor effect is drawn at while the
    /// cursor moves (the cursor itself moves at it; at the wallpaper's own rate the effect
    /// trailed behind it).
    screen_hz: Option<f32>,
    desktop: bool,
    /// Native Wayland windows shown by the Wallora GNOME extension (implies `desktop`).
    gnome_ext: bool,
    settings: wallora_desktop::Settings,
    pause_for_games: bool,
    /// None: no sound; Some(None): the system sound; Some(Some(file)).
    audio: Option<Option<PathBuf>>,
    /// The sound the wallpapers themselves carry — not the analysed one, which is `audio`.
    sounds: sounds::Sounds,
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
            // One window per screen; the extension keeps them minimized and shows their content
            // as the background, stretched over the whole screen. A plain window is clamped to
            // the work area (GNOME's panel takes 32 logical pixels: 2560×1400 real pixels on a
            // 2560×1440 screen), so the picture is cut with the screen's proportions, not the
            // window's (see `present` in `redraw`). The size comes from GNOME itself (winit's
            // monitor sizes are wrong under GNOME).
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
        // On an X11 desktop the windows stay hidden until they have an image (see `hidden`).
        let hide = self.desktop && !self.gnome_ext;
        for (key, attrs) in self.window_attributes(el, &gnome_screens) {
            let attrs = if hide { attrs.with_visible(false) } else { attrs };
            let connector = attrs.title.strip_prefix("@wallora@").map(str::to_string);
            let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
            if self.gnome_ext {
                window.set_cursor_hittest(false).map_err(|e| format!("cannot make GNOME wallpaper ignore pointer input: {e}"))?;
            }
            let surface = instance.create_surface(window.clone()).map_err(surface_error)?;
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
            println!("{}", if source.is_some() { "cursor: watching the GNOME extension's pointer relay" } else { "cursor: no pointer relay" });
            // The shell keeps the extension it loaded at login: one from before the relay never
            // sends anything, and the cursor then stays dead until the next login.
            if bus.as_deref().is_some_and(|b| !wallora_desktop::gnome::extension_feeds_pointer(b)) {
                println!("cursor: the GNOME extension the shell runs does not report the pointer (log in again to load the new one)");
            }
            source
        } else {
            None
        };
        // On an X11 desktop (Openbox, other window managers), a window that takes the clicks
        // keeps them from the desktop below: Openbox's menu no longer opened on a right click.
        // The windows let every click through and the pointer is read from the X server.
        let x11_input = if self.desktop && !self.gnome_ext && wallora_desktop::session::display_server() == Some("X11") {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let ids: Vec<u32> = wins
                .iter()
                .filter_map(|w| match w.window.window_handle().ok()?.as_raw() {
                    RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
                    RawWindowHandle::Xcb(h) => Some(h.window.get()),
                    _ => None,
                })
                .collect();
            let input = wallora_desktop::x11_input::X11Input::start(&ids);
            println!("{}", if input.is_some() { "cursor: clicks go through to the desktop, the pointer is read from the X server" } else { "cursor: no SHAPE extension, the wallpaper windows keep the clicks" });
            input
        } else {
            None
        };
        let host = host_for(&self.wp).unwrap_or_else(|error| {
            eprintln!("scripts not started: {error}");
            self.diagnostic.scripts(&[error]);
            None
        });
        println!("{} on {}", self.wp.title, gpu.adapter_name);
        // More frames than the fastest screen shows are never seen (ULTRA follows it exactly).
        let hz = el.available_monitors().filter_map(|m| m.refresh_rate_millihertz()).max().map(|m| m as f32 / 1000.0);
        self.screen_hz = hz;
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
            playing: vec![Playing { wp: None, cache: Cache::live(), host }],
            start: now,
            last: now,
            frames: 0,
            counted_since: now,
            frame_ms: 0.0,
            profile: [0.0; 5],
            audio,
            cursor: None,
            left: false,
            right: false,
            pointer,
            pointer_last: Default::default(),
            pointer_moved: None,
            pointer_seen: false,
            x11_input,
            x11_last: Default::default(),
            hidden: hide,
            shown_at: None,
            settle: if hide && wallora_desktop::x11_input::compositing() { Duration::from_millis(600) } else { Duration::ZERO },
            playback: self.pause_for_games.then(|| wallora_desktop::Playback::start(self.settings.clone(), if self.desktop && !self.gnome_ext { rects } else { Vec::new() }, connectors.clone())),
            playback_screens: connectors,
            paused_since: None,
            drawn: 0,
            picture_set: false,
            picture_from: 0,
            scenes_saved: Default::default(),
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
        let watched: Vec<wallora_desktop::screens::Screen> = l.watcher.as_ref().map(|w| w.screens().to_vec()).unwrap_or_default();
        let mut wins: Vec<Option<Win>> = l.wins.drain(..).map(Some).collect();
        let mut taken = vec![false; wins.len()];
        let mut kept: Vec<Win> = Vec::new();
        for (key, attrs) in wanted {
            match wins.iter().enumerate().find(|(i, w)| !taken[*i] && w.as_ref().is_some_and(|w| w.key == key)) {
                Some((i, _)) => {
                    taken[i] = true;
                    if let Some(mut w) = wins[i].take() {
                        // On an X server the window is the screen's by its place: a screen turned
                        // or given another mode keeps that place, and its window must take the
                        // new size (it stayed 1080×1920 on a screen turned to 1920×1080). The
                        // `Resized` that follows reconfigures the surface and the render size.
                        // The size is the watcher's (read from RandR when the change came):
                        // winit keeps the old one for a while.
                        let watched = match &key {
                            ScreenKey::Position(x, y) => watched.iter().find(|s| s.logical[0] as i32 == *x && s.logical[1] as i32 == *y).map(|s| s.native),
                            ScreenKey::Connector(_) => None,
                        };
                        let wanted = watched.or_else(|| attrs.inner_size.map(|size| size.to_physical::<u32>(w.window.scale_factor()).into()));
                        if !gnome_ext && let Some((ww, wh)) = wanted {
                            let now = w.window.inner_size();
                            if (now.width, now.height) != (ww, wh) {
                                println!("screen resized: window {}×{} → {ww}×{wh}", now.width, now.height);
                                if let ScreenKey::Position(x, y) = key {
                                    w.window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                                }
                                let _ = w.window.request_inner_size(winit::dpi::PhysicalSize::new(ww, wh));
                                // The window manager may move a window it resizes (Openbox put it
                                // 10 px low): its place is asked again once it has its size.
                                w.place_again = Some(Instant::now() + Duration::from_millis(300));
                            }
                        }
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
        // Screens came or went: GNOME's still must show the screens there are now.
        l.picture_again();
        // The playback rules index the screens: with other screens, they start again (a
        // screen unplugged would have paused its neighbour, one plugged in never paused).
        if self.gnome_ext && l.playback.is_some() {
            let connectors: Vec<String> = l.wins.iter().filter_map(|w| w.connector.clone()).collect();
            if connectors != l.playback_screens {
                l.playback = Some(wallora_desktop::Playback::start(self.settings.clone(), Vec::new(), connectors.clone()));
                l.playback_screens = connectors;
            }
        }
        let reported: Vec<ScreenInfo> = l.wins.iter().filter_map(|w| w.gnome.as_ref().map(ScreenInfo::from_gnome)).collect();
        if !reported.is_empty() {
            l.screens = reported;
        }
        // A screen the reader does not know yet (the compositor has not announced it):
        // the screens are looked at again in a moment.
        let expected = l.watcher.as_ref().map(|w| w.screens().len()).unwrap_or(0);
        // A screen that changed: looked at again too, as winit may still give its old size.
        l.retry = (l.wins.len() < expected || diff.is_some()).then(|| Instant::now() + Duration::from_millis(500));
        // The screens changed: each one is given the wallpaper of its setup again.
        self.apply_setups();
    }

    fn draw(&mut self) {
        self.reload_values();
        // The setups of the screens are followed: a wallpaper or a framing written again
        // takes effect without a restart.
        self.follow_setups();
        let wp = &self.wp;
        let gnome_ext = self.gnome_ext;
        let Some(l) = self.live.as_mut() else { return };
        let begin = Instant::now();
        // The extension's pointer, when its state changed: the window it is over and the position
        // there, in the screen's true pixels (the window, stretched over the screen, may be smaller).
        if gnome_ext && let Some(source) = &l.pointer {
            let state = source.state();
            if state != l.pointer_last {
                l.pointer_last = state;
                l.pointer_moved = Some(begin);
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
        // On an X11 desktop: the pointer as the X server has it, on the window it is over.
        if let Some(input) = &l.x11_input
            && let Some(state) = input.state()
            && state != l.x11_last
        {
            l.x11_last = state;
            l.pointer_moved = Some(begin);
            l.left = state.left;
            l.right = state.right;
            l.cursor = l.wins.iter().find_map(|w| {
                let at = w.window.inner_position().ok()?;
                let (x, y) = (state.position[0] - at.x, state.position[1] - at.y);
                let inside = x >= 0 && y >= 0 && (x as u32) < w.config.width && (y as u32) < w.config.height;
                inside.then(|| (w.window.id(), [x as f32, y as f32]))
            });
        }
        // While every screen is paused nothing is drawn, and the wallpaper's time stands still.
        // The first second is always drawn, so a wallpaper started behind maximized windows
        // still has a picture (seen in the overview, or when the windows move).
        // Drawn also until the first-frame line is out (hidden windows, then the compositor's
        // fade-in): a pause before it would keep the app waiting on the old wallpaper.
        let warming_up = (l.drawn as f32) < self.max_fps.max(1.0) || l.hidden || l.shown_at.is_some_and(|t| begin.duration_since(t) <= l.settle + Duration::from_millis(100));
        // The sound of the wallpapers follows the settings and the pause, before anything else:
        // while every screen is paused nothing is drawn, and the sound must hold its place.
        let paused = l.playback.as_ref().is_some_and(|p| p.all_paused());
        self.sounds.set(self.settings.sound_volume, self.settings.sound_muted, paused);
        if !warming_up && !l.wins.iter().any(|w| w.stale) && paused {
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
        let spectrum = l.audio.as_mut().map(|(capture, analyzer)| {
            analyzer.push(&capture.take());
            analyzer.bands(dt)
        });
        // The pointer, on the window it is over: the wallpaper of that window sees it, the
        // wallpapers of the other screens do not.
        let mut pointers: Vec<Option<[f32; 2]>> = vec![None; l.playing.len()];
        if let Some((id, p)) = l.cursor
            && let Some(w) = l.wins.iter().find(|w| w.window.id() == id)
            && let Some(point) = pointers.get_mut(w.playing)
        {
            // The extension gives the pointer in the screen's true pixels, and the window is
            // stretched over the whole screen: the screen is what the point is a part of.
            let seen = seen_size(gnome_ext, (w.config.width, w.config.height), w.gnome.as_ref().map(|s| s.native));
            *point = cover_point(l.playing[w.playing].wallpaper(wp).size, seen, w.frame, w.renderer.layout().mode, p);
        }
        // What each screen's shaders see: the screen the pointer is over sees it as above; the
        // others see it where it is relative to them, outside their picture, as Wallpaper
        // Engine gives it to each screen. Given the other screen's point, a screen showing the
        // same wallpaper drew the cursor effects (X-ray, ripples) under a cursor that was not
        // there.
        let shader_pointers: Vec<Option<[f32; 2]>> = l
            .wins
            .iter()
            .map(|w| {
                if l.cursor.is_some_and(|(id, _)| id == w.window.id()) {
                    return pointers[w.playing];
                }
                l.cursor?;
                let local = if gnome_ext {
                    screen_pixels(w.gnome.as_ref()?, l.pointer_last.position?)
                } else {
                    let at = w.window.inner_position().ok()?;
                    let [x, y] = l.x11_last.position;
                    [(x - at.x) as f32, (y - at.y) as f32]
                };
                let seen = seen_size(gnome_ext, (w.config.width, w.config.height), w.gnome.as_ref().map(|s| s.native));
                Some(outside_point(l.playing[w.playing].wallpaper(wp).size, seen, w.frame, w.renderer.layout().mode, local))
            })
            .collect();
        // The scene and the layers of every wallpaper shown: one set for the screens that
        // show it.
        let mut shown: Vec<usize> = l.wins.iter().map(|w| w.playing).collect();
        shown.sort_unstable();
        shown.dedup();
        let mut built: Vec<(usize, Scene, Layers, Duration, Duration)> = Vec::with_capacity(shown.len());
        for index in shown {
            let t_scene = begin.elapsed();
            let Playing { wp: own, cache, host } = &mut l.playing[index];
            let wallpaper = own.as_ref().unwrap_or(wp);
            let mut scene = wallpaper.base.clone();
            scene.animate(&wallpaper.user, time as f64);
            let pointer = pointers[index];
            cache.pointer = pointer;
            if let Some(h) = host.as_mut() {
                if let Some(b) = &spectrum {
                    let spectra: Vec<_> = wallora_audio::Bands::RESOLUTIONS.iter().map(|&r| (r, b.left(r), b.right(r))).collect();
                    h.set_audio(&spectra);
                }
                let [nx, ny] = pointer.unwrap_or([0.5, 0.5]);
                let (w, hh) = (wallpaper.size.0 as f32, wallpaper.size.1 as f32);
                h.set_pointer([nx * w, ny * hh], [nx * w, (1.0 - ny) * hh], l.left, l.right);
                let outcome = h.step(&mut scene, dt);
                // The report describes the wallpaper the player was started with.
                if index == 0 {
                    self.diagnostic.scripts(&outcome.errors);
                }
                for e in outcome.errors.iter().take(3) {
                    eprintln!("script error: {}", e.chars().take(160).collect::<String>());
                }
            }
            let t_script = begin.elapsed();
            let layers = Layers::build_with(&scene, wallpaper.assets, &wallpaper.user, time, cache);
            let t_layers = begin.elapsed();
            l.profile[0] += (t_script.saturating_sub(t_scene)).as_secs_f64() * 1000.0;
            l.profile[1] += (t_layers - t_script).as_secs_f64() * 1000.0;
            built.push((index, scene, layers, t_script, t_layers));
        }
        let mut outputs = Vec::new();
        let mut gpu_ms = None;
        for (i, w) in l.wins.iter_mut().enumerate() {
            // A paused screen keeps its last image.
            if !warming_up && !w.stale && l.playback.as_ref().is_some_and(|p| p.paused(i)) {
                continue;
            }
            // The wallpaper this screen shows, and the layers built for it.
            let Some((_, _, layers, t_script, t_layers)) = built.iter().find(|(index, ..)| *index == w.playing) else { continue };
            let was_stale = std::mem::replace(&mut w.stale, false);
            if let Some(b) = &spectrum {
                w.renderer.set_audio(b.uniforms());
            }
            w.renderer.set_pointer(shader_pointers[i]);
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
                l.profile[4] += sample;
            }
            self.diagnostic.rendered(w.renderer.render(layers, tw, th, time).1);
            l.profile[2] += (begin.elapsed() - t0).as_secs_f64() * 1000.0;
            if profiling() && l.drawn % 240 == 0 {
                eprintln!("profile: screen {} rendered at {tw}×{th}", i + 1);
            }
            let t_present = begin.elapsed();
            // The whole scene, once the screen has drawn it for a moment (its first frames may
            // still be fading in): the framing window shows it at once.
            w.drawn_here = w.drawn_here.saturating_add(1);
            if w.drawn_here == SCENE_SETTLED {
                let dir = l.playing[w.playing].wallpaper(wp).dir.clone();
                if !l.scenes_saved.contains(&dir)
                    && let Some(shot) = w.renderer.snapshot()
                {
                    l.scenes_saved.insert(dir.clone());
                    let size = (layers.width, layers.height);
                    std::thread::spawn(move || save_scene(&dir, size, shot));
                }
            }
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
                println!("  first frame, screen {}: scripts {:.2} s, layers (textures) {:.2} s, render (shaders) {:.2} s", i + 1, t_script.as_secs_f32(), (*t_layers - *t_script).as_secs_f32(), (begin.elapsed() - t0).as_secs_f32());
            }
            let frame = match w.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                _ => {
                    w.surface.configure(l.gpu.device(), &w.config);
                    continue;
                }
            };
            let view = frame.texture.create_view(&Default::default());
            let surface = (w.config.width, w.config.height);
            let pixels = if self.desktop { w.gnome.as_ref().map(|screen| screen.native).or(w.native).unwrap_or(surface) } else { surface };
            // The part of the picture is cut with the proportions of what is seen. Under GNOME
            // the extension stretches the window over its whole screen, and mutter may keep that
            // window at the work area's size (2560×1400 on a 2560×1440 screen, the panel taken
            // off): cut for the window, the copy showed the picture's sides squeezed into bars.
            let shown = seen_size(self.gnome_ext, surface, Some(pixels));
            w.renderer.present(&view, w.config.format, shown);
            w.window.pre_present_notify();
            l.gpu.queue().present(frame);
            l.profile[3] += (begin.elapsed() - t_present).as_secs_f64() * 1000.0;
            outputs.extend(RenderTarget::screen(&w.renderer, shown, pixels));
            l.frame.presented();
        }
        if l.hidden && l.wins.iter().all(|w| w.drawn_here > 0) {
            // Every window has an image: shown now, and the line below comes with the next
            // frame, drawn in the shown windows (the old wallpaper is stopped on that line).
            for w in &l.wins {
                w.window.set_visible(true);
                w.window.request_redraw();
            }
            l.hidden = false;
            l.shown_at = Some(begin);
        } else if !l.hidden && l.shown_at.is_none_or(|t| begin.duration_since(t) >= l.settle) && l.frame.due() {
            // The app waits for this line before it stops the previous wallpaper: it is
            // printed only once a window has really presented an image.
            println!("{}", first_frame_line(begin.elapsed(), wallora_desktop::marker::token().as_deref()));
        }
        l.drawn += 1;
        // GNOME shows its own desktop picture where Wallora is not drawn: in the overview
        // without the extension, between two wallpapers with it, and everywhere if a copy
        // failed to follow. It gets a still of the wallpaper once it has settled, so it is
        // never an old one (a still left by an earlier wallpaper).
        // Only under GNOME: elsewhere (Openbox, X11 window managers) nothing shows that picture,
        // and no screen can give one (measured under Openbox: « 0 of 2 screens captured »).
        if self.desktop && !l.picture_set && l.wins.iter().any(|w| w.gnome.is_some()) && l.drawn.saturating_sub(l.picture_from) as f32 >= self.max_fps * 2.0 && l.picture_retry.is_none_or(|at| begin >= at) {
            let shots: Vec<_> = l.wins.iter_mut().filter_map(|w| {
                let screen = w.gnome.clone()?;
                if w.renderer.layout().mode == wallora_scene::framing::Mode::Fill {
                    Some((w.renderer.snapshot()?, screen, w.frame))
                } else {
                    Some((w.renderer.presented_snapshot(screen.native)?, screen, Frame::CENTRED))
                }
            }).collect();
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
        // The report describes the wallpaper the player was started with.
        if let Some((_, scene, layers, _, _)) = built.into_iter().find(|(index, ..)| *index == 0) {
            self.diagnostic.frame(wp.assets, l.gpu, &wp.user, DiagnosticFrame {
                scene, layers, outputs, screens: l.screens.clone(), cpu_ms, gpu_ms,
            });
        }
        l.frame_ms += cpu_ms;
        l.frames += 1;
        if l.counted_since.elapsed() >= Duration::from_secs(2) {
            let secs = l.counted_since.elapsed().as_secs_f64();
            println!("{:.0} fps, {:.1} ms per frame of work", l.frames as f64 / secs, l.frame_ms / l.frames as f64);
            if profiling() {
                let n = l.frames.max(1) as f64;
                let [s, y, r, p, g] = l.profile.map(|v| v / n);
                eprintln!("profile per frame: scripts {s:.2} ms, layers {y:.2} ms, render (CPU) {r:.2} ms, present {p:.2} ms, GPU {g:.2} ms");
            }
            l.profile = [0.0; 5];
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

/// Frames a screen draws a wallpaper before its whole scene is saved for the framing window.
const SCENE_SETTLED: u32 = 20;

/// Saves the picture of a wallpaper's whole scene for the framing window: at most 1920 pixels
/// wide, in JPEG (quick to write and to read), the scene's own size in the name.
fn save_scene(dir: &Path, size: (u32, u32), (rgba, w, h): Shot) {
    use wallora_desktop::scene_still;
    let Some(folder) = scene_still::folder() else { return };
    let Some(img) = image::RgbaImage::from_raw(w, h, rgba) else { return };
    let img = image::DynamicImage::ImageRgba8(img);
    let img = if w > 1920 { img.resize(1920, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    let path = scene_still::path_in(&folder, dir, size);
    let part = path.with_extension("part");
    let mut bytes = Vec::new();
    let encoded = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88).encode_image(&img.to_rgb8());
    if encoded.is_err() || std::fs::create_dir_all(&folder).is_err() || std::fs::write(&part, &bytes).is_err() || std::fs::rename(&part, &path).is_err() {
        let _ = std::fs::remove_file(&part);
        eprintln!("picture of the scene not saved: {}", path.display());
        return;
    }
    for old in scene_still::others_in(&folder, dir, &path) {
        let _ = std::fs::remove_file(old);
    }
}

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

/// A still's file name, from the time it is written: never the name GNOME shows now.
fn still_name(now_ms: u128, shown: &str) -> String {
    let name = format!("wallora-still-{now_ms}.png");
    if shown.ends_with(&format!("/{name}")) { format!("wallora-still-{now_ms}-1.png") } else { name }
}

/// The stills of the folder that are not kept: Wallora's own (`wallora-still-…png`, and the
/// `wallora-a.png`/`wallora-b.png` of the versions that used two names in turn), nothing else.
fn stale_stills<'a>(names: &'a [String], keep: &[&str]) -> Vec<&'a str> {
    names
        .iter()
        .map(String::as_str)
        .filter(|n| (n.starts_with("wallora-still-") && n.ends_with(".png")) || *n == "wallora-a.png" || *n == "wallora-b.png")
        .filter(|n| !keep.contains(n))
        .collect()
}

/// Whether this player may still give GNOME its picture: the app applied another wallpaper
/// since this player started, and that one writes its own still — two stills would fight
/// over GNOME's picture, and the last one written would win.
fn may_write_still(started: Option<&str>, applied: Option<&str>) -> bool {
    started == applied
}

/// Gives GNOME a still of the wallpaper as its desktop picture, spanned over the screens as
/// they are laid out. GNOME's own picture is saved first (`--restore-background` puts it back).
fn gnome_picture(shots: Vec<(Shot, wallora_desktop::gnome::Screen, Frame)>, applied: Option<String>) {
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
    for (_, s, _) in &shots {
        let [x, y, w, h] = s.logical;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
        f = f.max(s.native.0 as f64 / w);
    }
    let mut canvas = RgbaImage::new(((x1 - x0) * f).round() as u32, ((y1 - y0) * f).round() as u32);
    for ((rgba, tw, th), s, frame) in shots {
        let Some(img) = RgbaImage::from_raw(tw, th, rgba) else { return };
        let [x, y, w, h] = s.logical;
        let (rw, rh) = (((w * f).round() as u32).max(1), ((h * f).round() as u32).max(1));
        // The same part of the picture as on the screen.
        let (cx, cy, cw, ch) = still_rect((tw, th), (rw, rh), frame);
        let part = imageops::crop_imm(&img, cx, cy, cw, ch).to_image();
        let part = imageops::resize(&part, rw, rh, imageops::FilterType::Triangle);
        imageops::overlay(&mut canvas, &part, ((x - x0) * f).round() as i64, ((y - y0) * f).round() as i64);
    }
    let Some(before) = gnome::background(&root) else { return };
    // A file name GNOME has never seen: GNOME keeps the pictures it loaded by file name, and
    // a name used before (two names in turn, as it was) could show the picture it held for
    // it — the still of an older wallpaper — while the new one was being put on screen.
    let name = still_name(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0), &before.uri);
    let (outside, uri) = still_paths(&root, &home, &name);
    if std::fs::create_dir_all(outside.parent().unwrap_or(&outside)).is_err() || canvas.save(&outside).is_err() {
        eprintln!("GNOME picture not written: {}", outside.display());
        return;
    }
    if !before.uri.contains("/.cache/wallora/")
        && let Some(p) = saved_background_path() {
            let json = serde_json::json!({ "picture-uri": before.uri, "picture-uri-dark": before.uri_dark, "picture-options": before.options });
            let _ = std::fs::create_dir_all(p.parent().unwrap_or(&p)).and_then(|_| std::fs::write(&p, json.to_string()));
        }
    let ok = gnome::set_background_from(&root, &bus, &before, &gnome::Background { uri: uri.clone(), uri_dark: uri, options: "spanned".into() });
    if ok {
        // The stills GNOME no longer shows go: the one it showed until now stays, for the
        // background that fades out.
        if let Some(dir) = outside.parent()
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            let names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            let before_name = before.uri.rsplit('/').next().unwrap_or("");
            for stale in stale_stills(&names, &[&name, before_name]) {
                let _ = std::fs::remove_file(dir.join(stale));
            }
        }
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
                Ok(l) => {
                    self.live = Some(l);
                    // Every screen shows what the setups say for it, the started-with
                    // wallpaper when they say nothing.
                    self.apply_setups();
                }
                Err(e) => {
                    if e.starts_with(wallora_render::gpu::NO_ADAPTER) {
                        wallora_desktop::failure::give_up(wallora_desktop::failure::NO_GPU, &e);
                    }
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
        if let Some(l) = self.live.as_mut() {
            let now = Instant::now();
            for w in l.wins.iter_mut().filter(|w| w.place_again.is_some_and(|at| now >= at)) {
                w.place_again = None;
                if let ScreenKey::Position(x, y) = w.key {
                    let at = w.window.outer_position().ok();
                    if at != Some(winit::dpi::PhysicalPosition::new(x, y)) {
                        w.window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                    }
                }
            }
        }
        let Some(last) = self.live.as_ref().map(|l| l.last) else { return };
        // Next frame at the wanted rate (lower while a game shows fullscreen).
        let game = self.live.as_ref().and_then(|l| l.playback.as_ref()).is_some_and(|p| p.game_shown());
        let mut fps = wallora_desktop::game_rate(self.max_fps, game).max(1.0);
        // A cursor effect follows the cursor at the screen's rate while it moves (on a screen
        // that is drawn: a paused one, under a game or a window, stays at rest).
        if !game && let Some(hz) = self.screen_hz && let Some(l) = self.live.as_ref() && cursor_effect_moving(l.pointer_moved, l.wins.iter().enumerate().any(|(i, w)| w.renderer.reads_pointer() && !l.playback.as_ref().is_some_and(|p| p.paused(i))), Instant::now()) {
            fps = fps.max(wallora_desktop::settings::frame_rate(hz, Some(hz)));
        }
        let next = last + Duration::from_secs_f32(1.0 / fps);
        if Instant::now() >= next {
            self.draw();
            // Counted from the start of the frame just drawn, so the drawing time is not
            // added to every period (240 i/s asked gave about 70).
            let started = self.live.as_ref().map_or_else(Instant::now, |l| l.last);
            el.set_control_flow(ControlFlow::WaitUntil(started + Duration::from_secs_f32(1.0 / fps)));
        } else {
            el.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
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

impl App {
    /// Rereads the user's values of every wallpaper played when the app changed them (checked
    /// twice a second). Scripts are started again so that values they read at start-up follow too.
    fn reload_values(&mut self) {
        let Self { live, wp, diagnostic, sounds, .. } = self;
        if wp.reload_values() {
            println!("properties changed");
            if let Some(l) = live.as_mut()
                && let Some(playing) = l.playing.first_mut()
                && playing.host.is_some()
            {
                playing.host = host_for(wp).unwrap_or_else(|error| {
                    diagnostic.scripts(&[error]);
                    None
                });
            }
            // A sound volume bound to a property follows the value the app wrote.
            sounds.volumes(&wp.dir, &wp.base, &wp.user);
        }
        let Some(l) = live.as_mut() else { return };
        for playing in l.playing.iter_mut().skip(1) {
            let Some(other) = playing.wp.as_mut() else { continue };
            if !other.reload_values() {
                continue;
            }
            println!("properties changed: {}", other.id);
            if playing.host.is_some() {
                playing.host = host_for(other).unwrap_or_else(|error| {
                    eprintln!("scripts not started: {error}");
                    None
                });
            }
            sounds.volumes(&other.dir, &other.base, &other.user);
        }
    }

    /// Gives each screen the wallpaper of its setup, framed as it says, and unloads the
    /// wallpapers no screen shows any more. A folder that cannot be loaded leaves its screen
    /// as it was, and is told once.
    fn apply_setups(&mut self) {
        let started_key = folder_key(&self.started_dir);
        let Self { live, wp, opened, failed, assets_dir, sounds, .. } = self;
        let Some(l) = live.as_mut() else { return };
        let asked: Vec<_> = l.wins.iter_mut().map(|w| {
            w.framed_portrait = w.config.height > w.config.width;
            setup_of(&self.setups, connector_of(w), &self.started_dir, w.framed_portrait)
        }).collect();
        // The wallpaper each screen shows now: the one of its setup, or what it showed when
        // that one could not be loaded.
        let mut shown: Vec<Option<usize>> = Vec::with_capacity(asked.len());
        for (folder, _) in &asked {
            let Some(folder) = folder else {
                shown.push(Some(0));
                continue;
            };
            match playing_of(l, &started_key, folder, assets_dir.as_deref(), opened) {
                Ok(index) => {
                    failed.remove(&folder_key(folder));
                    shown.push(Some(index));
                }
                Err(error) => {
                    if must_say(failed, &folder_key(folder)) {
                        eprintln!("wallpaper not loaded ({}): {error}", folder.display());
                    }
                    shown.push(None);
                }
            }
        }
        let mut again = false;
        for ((w, (_, frame)), index) in l.wins.iter_mut().zip(&asked).zip(&shown) {
            let Some(index) = *index else { continue };
            if w.playing != index {
                // The renderer draws the pictures of one wallpaper: it starts again with the
                // new one, and the pictures of the old one go with it.
                let wallpaper = l.playing[index].wallpaper(wp);
                w.renderer = Renderer::new(l.gpu, Some(wallpaper.assets));
                w.renderer.enable_timing();
                // A new renderer starts centred: the screen's framing is given again.
                w.renderer.set_framing(w.frame);
                w.playing = index;
                w.drawn_here = 0;
                again = true;
                println!("wallpaper changed on {}: {}", connector_of(w).unwrap_or("a screen"), wallpaper.title);
            }
            let layout = self.setups.layout(connector_of(w).unwrap_or_default());
            if w.frame != *frame || w.renderer.layout() != layout {
                w.renderer.set_layout(layout);
                w.frame = *frame;
                w.stale = true;
                again = true;
                // The framing only changes the rectangle copied at the presentation: the next
                // image shows the new part of the picture.
                w.renderer.set_framing(*frame);
                if let Some(connector) = connector_of(w) {
                    println!("framing changed on {connector}");
                }
            }
        }
        if again {
            l.picture_again();
        }
        // The wallpapers no screen shows any more are unloaded. The one the player was
        // started with stays: it is the default of the screens that have no setup.
        let mut used: Vec<usize> = l.wins.iter().map(|w| w.playing).collect();
        used.push(0);
        used.sort_unstable();
        used.dedup();
        let mut kept: Vec<Playing> = Vec::with_capacity(used.len());
        let mut remap: Vec<usize> = Vec::with_capacity(l.playing.len());
        for (index, playing) in std::mem::take(&mut l.playing).into_iter().enumerate() {
            if used.binary_search(&index).is_ok() {
                remap.push(kept.len());
                kept.push(playing);
            } else {
                // A wallpaper no screen shows any more: its sounds stop with it.
                if let Some(dir) = playing.dir() {
                    sounds.forget(dir);
                }
                remap.push(0);
            }
        }
        l.playing = kept;
        for w in l.wins.iter_mut() {
            w.playing = remap.get(w.playing).copied().unwrap_or(0);
        }
        // The sound follows the wallpapers the screens show: opened for the ones that are on a
        // screen, stopped for the ones that are not. A sound that cannot be opened is said once
        // and left out; the screens keep what they show.
        let shown: BTreeSet<PathBuf> = l.wins.iter().map(|w| l.playing[w.playing].wallpaper(wp).dir.clone()).collect();
        for playing in l.playing.iter() {
            let wallpaper = playing.wallpaper(wp);
            if shown.contains(&wallpaper.dir) {
                sounds.follow(&wallpaper.dir, &wallpaper.base, &wallpaper.user);
            } else {
                sounds.forget(&wallpaper.dir);
            }
        }
    }

    /// Reads the setups file again when it was written, and gives the screens what it says.
    /// The file is looked at once a second, and read again only when its date changed.
    fn follow_setups(&mut self) {
        // A rotation needs the right crop on the first redraw, even while paused.
        let mut changed = self.live.as_ref().is_some_and(|l| l.wins.iter().any(|w| w.framed_portrait != (w.config.height > w.config.width)));
        if self.setups_checked.elapsed() >= Duration::from_secs(1) {
            self.setups_checked = Instant::now();
            let stamp = Setups::stamp();
            if must_read_setups(self.setups_seen, stamp) {
                self.setups_seen = stamp;
                self.setups = Setups::load();
                changed = true;
            }
        }
        if changed {
            self.apply_setups();
        }
    }
}

/// The identity of a wallpaper folder: its real path, so that one folder named two ways
/// (a relative path, a link) is one wallpaper and not two.
fn folder_key(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// The assets of a wallpaper folder: its files, and the pictures they hold. A folder is
/// opened once: one given back to a screen later is not opened twice.
fn assets_of(dir: &Path, shared: Option<&Path>, opened: &mut HashMap<PathBuf, &'static Assets>) -> Result<&'static Assets, String> {
    let key = folder_key(dir);
    if let Some(assets) = opened.get(&key) {
        return Ok(assets);
    }
    let assets: &'static Assets = Box::leak(Box::new(Assets::for_wallpaper(dir, shared.map(PathBuf::from)).map_err(|e| e.to_string())?));
    opened.insert(key, assets);
    Ok(assets)
}

/// Opens a wallpaper folder: its project, its scene and its values. The error says why it
/// could not be read. Video and local Web projects provide a virtual one-layer scene.
fn open_wallpaper(dir: &Path, assets: &'static Assets) -> Result<(Wallpaper, Project), String> {
    let project: Project = from_slice(&std::fs::read(dir.join("project.json")).map_err(|e| format!("project.json: {e}"))?).map_err(|e| format!("project.json: {e}"))?;
    let mut base: Scene = from_slice(&assets.get("scene.json").ok_or("no scene.json")?).map_err(|e| format!("scene.json: {e}"))?;
    wallora_render::scene3d::attach_model_materials(&mut base, assets);
    let defaults = project.default_values();
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let user = with_saved_values(&defaults, &id);
    let values_seen = values_mtime(&id);
    let size = base.general.get("orthogonalprojection").map(|l| l.value.clone());
    let dim = |k: &str| size.as_ref().and_then(|s| s.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let wallpaper = Wallpaper { title: project.title.clone(), dir: dir.to_path_buf(), assets, base, user, defaults, id, values_seen, values_checked: Instant::now(), size: (dim("width").max(1), dim("height").max(1)) };
    Ok((wallpaper, project))
}

/// The wallpaper the player was started with cannot be played: it says why, and stops. No
/// window was opened, and the wallpaper that was there stays.
fn refuse(dir: &Path, error: &str) -> ! {
    eprintln!("wallpaper not loaded ({}): {error}", dir.display());
    std::process::exit(1);
}

/// The scripts of a wallpaper; the error says why they could not be started.
fn host_for(wp: &Wallpaper) -> Result<Option<wallora_script::Host>, String> {
    let opts = wallora_script::Options { width: wp.size.0, height: wp.size.1, ..Default::default() };
    wallora_script::Host::new(&wp.base, &wp.user, &opts)
}

/// The connector of the screen a window is on: the key of its setup. None for a window that
/// is on no screen the player can name (the testing window, an X11 screen GNOME does not list).
fn connector_of(w: &Win) -> Option<&str> {
    w.connector.as_deref().or_else(|| w.gnome.as_ref().map(|s| s.connector.as_str()))
}

/// What a screen shows: the folder of its own wallpaper (`None`: the one the player was
/// started with), and the part kept for that wallpaper in the window's orientation.
fn setup_of(setups: &Setups, connector: Option<&str>, started: &Path, portrait: bool) -> (Option<PathBuf>, Frame) {
    let own = connector.and_then(|c| setups.get(c)).and_then(|s| s.wallpaper.as_deref());
    let frame = setups.frame_for(connector.unwrap_or_default(), own.unwrap_or(started), portrait);
    (own.map(Path::to_path_buf), frame)
}

/// Whether the setups file must be read again: its date changed since the last read (the
/// file appeared, was written again, or went away).
fn must_read_setups(seen: Option<SystemTime>, now: Option<SystemTime>) -> bool {
    seen != now
}

/// Whether a folder that could not be loaded must be told: once for each folder.
fn must_say(failed: &mut BTreeSet<PathBuf>, key: &Path) -> bool {
    failed.insert(key.to_path_buf())
}

/// The rectangle of a rendered picture that a screen shows with `frame`, in pixels: what
/// the still given to GNOME is cut from, as the screen shows it.
fn still_rect(picture: (u32, u32), screen: (u32, u32), frame: Frame) -> (u32, u32, u32, u32) {
    let [left, top, width, height] = wallora_scene::framing::crop(picture, screen, frame);
    let (pw, ph) = (picture.0.max(1) as f32, picture.1.max(1) as f32);
    let w = ((width * pw).round() as u32).clamp(1, picture.0.max(1));
    let h = ((height * ph).round() as u32).clamp(1, picture.1.max(1));
    (((left * pw).round() as u32).min(picture.0.saturating_sub(w)), ((top * ph).round() as u32).min(picture.1.saturating_sub(h)), w, h)
}

/// The wallpaper a folder is played as: its index in `Live::playing` (0: the one the player
/// was started with), opened when it is not played yet. The error says why the folder could
/// not be opened.
fn playing_of(l: &mut Live, started_key: &Path, folder: &Path, assets_dir: Option<&Path>, opened: &mut HashMap<PathBuf, &'static Assets>) -> Result<usize, String> {
    let key = folder_key(folder);
    if key == started_key {
        return Ok(0);
    }
    if let Some(index) = l.playing.iter().position(|p| p.dir().map(folder_key).as_deref() == Some(key.as_path())) {
        return Ok(index);
    }
    let assets = assets_of(folder, assets_dir, opened)?;
    let (wp, _) = open_wallpaper(folder, assets)?;
    let host = host_for(&wp).unwrap_or_else(|error| {
        eprintln!("scripts not started: {error}");
        None
    });
    println!("wallpaper loaded: {}", wp.title);
    l.playing.push(Playing { wp: Some(wp), cache: Cache::live(), host });
    Ok(l.playing.len() - 1)
}

impl Wallpaper {
    /// Rereads the user's values when the app changed them (checked twice a second); true
    /// when they changed. The caller starts the scripts again, so that the values they read
    /// at start-up follow too.
    fn reload_values(&mut self) -> bool {
        if self.values_checked.elapsed() < Duration::from_millis(500) {
            return false;
        }
        self.values_checked = Instant::now();
        let seen = values_mtime(&self.id);
        if seen == self.values_seen {
            return false;
        }
        self.values_seen = seen;
        let user = with_saved_values(&self.defaults, &self.id);
        if user == self.user {
            return false;
        }
        self.user = user;
        true
    }
}

/// When the process started, for the start-up timings printed in the log.
static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn since_start() -> f32 {
    T0.get().map_or(0.0, |t| t.elapsed().as_secs_f32())
}

/// The line printed when the player is started without a wallpaper folder.
fn usage() -> String {
    "usage: wallora-view WALLPAPER_DIR [--assets DIR] [--fps F] [--audio SOUND_FILE | --no-audio] [--no-sound] [--desktop | --gnome]".to_string()
}

/// The sound the wallpapers themselves carry: played unless `--no-sound` says otherwise.
/// `--audio` is another thing: the sound that is analysed for the reactive wallpapers.
fn sound_enabled(args: &[String]) -> bool {
    !args.iter().any(|a| a == "--no-sound")
}

/// What the reactive wallpapers hear: None with `--no-audio`, Some(None) the sound the computer
/// plays, Some(Some(file)) the file given to `--audio`.
fn audio_source(args: &[String]) -> Option<Option<PathBuf>> {
    if args.iter().any(|a| a == "--no-audio") {
        return None;
    }
    Some(args.iter().position(|a| a == "--audio").and_then(|i| args.get(i + 1)).map(PathBuf::from))
}

pub fn main() {
    wallora_desktop::gnome::settings_worker();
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
        eprintln!("{}", usage());
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let assets_dir = opt("--assets").map(PathBuf::from);
    let mut opened = HashMap::new();
    // The wallpaper the player was started with: the default of every screen that has no
    // setup of its own. One that cannot be played is refused here, before any window exists.
    let assets = assets_of(&dir, assets_dir.as_deref(), &mut opened).unwrap_or_else(|e| refuse(&dir, &e));
    let (wp, project) = open_wallpaper(&dir, assets).unwrap_or_else(|e| refuse(&dir, &e));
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
    // The display is looked at every half second before the event loop is built: when a
    // session ends, the restarted player meets no X server, or the new one before its key is
    // written, and must start the moment it answers, not a whole wait later.
    if desktop && !wait_for_display(gnome_ext, Duration::from_secs(cap)) {
        let code = exit_after_wait(gnome_ext, my_shell_running());
        if code == wallora_desktop::failure::EXIT {
            // The session this player was made for has ended (another desktop now, or the
            // login screen): restarting it every minute would never show anything. The next
            // GNOME login applies the wallpaper again.
            eprintln!("no compositor after {cap} s of waiting, and GNOME Shell is not running for this user any more: the GNOME wallpaper stops here (apply it again in this session)");
        } else {
            eprintln!("no compositor after {cap} s of waiting");
        }
        std::process::exit(code);
    }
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
            // The display answered a moment ago: a short pause, and the restart tries again.
            eprintln!("compositor absent: {error}; the restart will try again");
            std::thread::sleep(Duration::from_secs(2));
            std::process::exit(1);
        }
    };
    let audio = audio_source(&args);
    let pause_for_games = !args.iter().any(|a| a == "--no-pause");
    let reader = if gnome_ext { Reader::Gnome } else if desktop { Reader::Desktop } else { Reader::View };
    let diagnostic = LiveReport::new(&dir, &project, assets, reader);
    if let Err(error) = wallora_report::watch_shutdown() {
        eprintln!("cannot watch for shutdown: {error}");
    }
    // The setups of the screens: the date of the file is taken before it is read, so that a
    // file written again in between is read once more.
    let setups_seen = Setups::stamp();
    let setups = Setups::load();
    let mut app = App {
        wp,
        started_dir: dir,
        assets_dir,
        setups,
        setups_seen,
        setups_checked: Instant::now(),
        opened,
        failed: BTreeSet::new(),
        max_fps,
        screen_hz: None,
        desktop,
        gnome_ext,
        settings,
        pause_for_games,
        audio,
        sounds: sounds::Sounds::new(sound_enabled(&args)),
        live: None,
        diagnostic,
    };
    let result = el.run_app(&mut app);
    app.diagnostic.finish(app.wp.assets, &app.wp.user);
    // The display went away (the session ends): a plain exit, not a failure. As a failure
    // (a panic), systemd started the wallpaper again three seconds later, into the next
    // session, where it stood as a still of the old wallpaper.
    if let Err(error) = result {
        eprintln!("the display went away: {error}");
    }
}

/// WALLORA_PROFILE set: the player prints where the time of a frame goes.
fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WALLORA_PROFILE").is_some())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cursor_effect_is_drawn_at_the_screens_rate_only_while_the_cursor_moves() {
        let now = Instant::now();
        let just = Some(now - Duration::from_millis(50));
        assert!(cursor_effect_moving(just, true, now));
        // No shader reads the cursor: the wallpaper's own rate.
        assert!(!cursor_effect_moving(just, false, now));
        // The cursor stopped a while ago, or never moved.
        assert!(!cursor_effect_moving(Some(now - Duration::from_secs(1)), true, now));
        assert!(!cursor_effect_moving(None, true, now));
    }

    #[test]
    fn a_screen_sees_the_pointer_of_another_screen_outside_its_picture() {
        use wallora_desktop::gnome::Screen;
        let screen = |logical, native, scale, connector: &str| Screen { logical, native, scale, refresh_hz: None, transform: 0, primary: false, connector: connector.into() };
        // Saya's layout: a 2560×1440 screen at 125 % on the left, a 1080×1920 one on its right.
        let left = screen([0.0, 360.0, 2048.0, 1152.0], (2560, 1440), 1.25, "DP-1");
        let right = screen([2048.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1.0, "DP-2");
        let scene = (8002, 5658);
        let cursor = [1476.0, 896.0];
        // The screen the pointer is over: inside its picture.
        let on = screen_pixels(&left, cursor);
        assert_eq!(on, [1845.0, 670.0]);
        let p = cover_point(scene, left.native, Frame::CENTRED, wallora_scene::framing::Mode::Fill, on).unwrap();
        assert!((p[0] - 0.7207).abs() < 1e-3 && (p[1] - 0.4724).abs() < 1e-3, "{p:?}");
        // The other one, framed on the right of the picture: left of its picture.
        let frame = Frame { x: 0.8588, ..Frame::CENTRED };
        let off = screen_pixels(&right, cursor);
        assert!(off[0] < 0.0, "{off:?}");
        let q = outside_point(scene, right.native, frame, wallora_scene::framing::Mode::Fill, off);
        // Left of what that screen shows of the picture (it shows the part from `edge` on).
        let edge = outside_point(scene, right.native, frame, wallora_scene::framing::Mode::Fill, [0.0, 0.0])[0];
        assert!(q[0] < edge - 0.1, "the other screen must see the pointer left of its part of the picture ({edge}), not at {q:?}");
        // It used to be given the first screen's point, inside its own part: a second cursor.
        assert!(p[0] > edge, "{p:?}");
    }

    #[test]
    fn a_gnome_player_stops_for_good_once_its_session_has_ended() {
        let stop = wallora_desktop::failure::EXIT;
        // The shell crashed and comes back: systemd starts the player again.
        assert_eq!(exit_after_wait(true, true), 1);
        // No GNOME Shell of this user any more (another desktop, the login screen): stop.
        assert_eq!(exit_after_wait(true, false), stop);
        // An X11 desktop player waits for the next X server through restarts, as before.
        assert_eq!(exit_after_wait(false, false), 1);
        assert_eq!(exit_after_wait(false, true), 1);
    }

    use super::*;

    #[test]
    fn under_gnome_the_picture_is_cut_for_the_screen_not_the_clamped_window() {
        // CITRUS (2719898311): a 1980×1080 scene whose picture is 1920 wide, 30 empty columns
        // on each side. Rendered to cover a 2560×1440 screen: 2640×1440.
        let picture = (2640, 1440);
        let screen = (2560, 1440);
        let clamped = (2560, 1400);
        let seen = seen_size(true, clamped, Some(screen));
        assert_eq!(seen, screen);
        let uv = Cover::framed(picture, seen, Frame::CENTRED).uv;
        // 40 picture columns (the 30 empty scene columns) are cut on each side.
        assert!((uv[0] * picture.0 as f32 - 40.0).abs() < 0.5, "{uv:?}");
        // Cut for the window instead, the sides stayed in and the copy showed them as bars.
        let wrong = Cover::framed(picture, clamped, Frame::CENTRED).uv;
        assert!(wrong[0] * (picture.0 as f32) < 4.0, "{wrong:?}");
        // Outside GNOME the window is what is seen.
        assert_eq!(seen_size(false, clamped, Some(screen)), clamped);
        assert_eq!(seen_size(true, clamped, None), clamped);
    }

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
    fn every_still_has_a_name_gnome_has_not_seen() {
        // Two stills written one after the other never share a name: GNOME would show the
        // picture it kept for the first one.
        assert_ne!(still_name(1000, "file:///h/.cache/wallora/wallora-a.png"), still_name(1001, "file:///h/.cache/wallora/wallora-still-1000.png"));
        // Even in the same millisecond, the name GNOME shows is not taken again.
        let shown = format!("file:///h/.cache/wallora/{}", still_name(5, ""));
        assert_ne!(still_name(5, &shown), still_name(5, ""));
    }

    #[test]
    fn only_the_stills_gnome_no_longer_shows_are_removed() {
        let names: Vec<String> = ["wallora-a.png", "wallora-b.png", "wallora-still-1.png", "wallora-still-2.png", "wallora-still-3.png", "wallora.log", "wallora-b.log", "reports"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // The new still and the one shown until now stay; logs and folders are never touched.
        assert_eq!(stale_stills(&names, &["wallora-still-3.png", "wallora-still-2.png"]), ["wallora-a.png", "wallora-b.png", "wallora-still-1.png"]);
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

    #[test]
    fn a_screen_shows_the_wallpaper_and_the_part_its_setup_names() {
        let setups = Setups::from_json(&serde_json::json!({"screens": {
            "DP-1": {"wallpaper": "/wallpapers/two"},
            "DP-2": {"frame": {"x": 0.2, "y": 0.5, "zoom": 1.5}},
            "HDMI-A-1": {"wallpaper": "/wallpapers/three", "frame": {"zoom": 2}}
        }}));
        let started = Path::new("/wallpapers/one");
        // A screen with a wallpaper of its own shows it, framed in the middle.
        assert_eq!(setup_of(&setups, Some("DP-1"), started, false), (Some(PathBuf::from("/wallpapers/two")), Frame::CENTRED));
        // A screen with only a framing shows the wallpaper the player was started with, and
        // that part of it.
        assert_eq!(setup_of(&setups, Some("DP-2"), started, false), (None, Frame { x: 0.2, y: 0.5, zoom: 1.5 }));
        // Both.
        assert_eq!(setup_of(&setups, Some("HDMI-A-1"), started, false), (Some(PathBuf::from("/wallpapers/three")), Frame { x: 0.5, y: 0.5, zoom: 2.0 }));
        // A screen without an entry, and a window on no screen the player can name: the
        // started-with wallpaper, framed in the middle.
        assert_eq!(setup_of(&setups, Some("DP-9"), started, false), (None, Frame::CENTRED));
        assert_eq!(setup_of(&setups, None, started, false), (None, Frame::CENTRED));
        // An entry for a screen that is not there is kept by the file: the screens that are
        // there still have theirs.
        assert_eq!(setups.screens.keys().collect::<Vec<_>>(), ["DP-1", "DP-2", "HDMI-A-1"]);
    }

    #[test]
    fn one_folder_named_two_ways_is_one_wallpaper() {
        let dir = std::env::temp_dir();
        assert_eq!(folder_key(&dir), folder_key(&dir.join(".")));
        // A folder that is not there keeps its name: there is nothing to resolve.
        assert_eq!(folder_key(Path::new("/wallpapers/absent")), PathBuf::from("/wallpapers/absent"));
    }

    #[test]
    fn a_folder_that_cannot_be_loaded_is_told_once() {
        let mut failed = BTreeSet::new();
        assert!(must_say(&mut failed, Path::new("/wallpapers/two")));
        assert!(!must_say(&mut failed, Path::new("/wallpapers/two")));
        assert!(must_say(&mut failed, Path::new("/wallpapers/three")));
    }

    #[test]
    fn turning_a_screen_uses_the_frame_of_the_wallpaper_it_shows() {
        let started = Path::new("/wallpapers/one");
        let own = Path::new("/wallpapers/two");
        let mut setups = Setups::default();
        setups.set_wallpaper("DP-1", Some(own.to_path_buf()));
        let left = Frame { x: 0.1, ..Frame::CENTRED };
        let right = Frame { x: 0.9, ..Frame::CENTRED };
        setups.remember(started, true, left);
        setups.remember(own, true, right);
        assert_eq!(setup_of(&setups, Some("DP-1"), started, true), (Some(own.to_path_buf()), right));
        assert_eq!(setup_of(&setups, Some("DP-2"), started, true), (None, left));
        assert_eq!(setup_of(&setups, Some("DP-2"), started, false), (None, Frame::CENTRED));
    }

    #[test]
    fn the_setups_file_is_read_again_only_when_its_date_changed() {
        let now = SystemTime::UNIX_EPOCH;
        let later = now + Duration::from_secs(1);
        // The same date: nothing is read again.
        assert!(!must_read_setups(Some(now), Some(now)));
        // Another date: the file is read again.
        assert!(must_read_setups(Some(now), Some(later)));
        // The file appeared, then went away.
        assert!(must_read_setups(None, Some(now)));
        assert!(must_read_setups(Some(now), None));
        // No file at all: nothing to read.
        assert!(!must_read_setups(None, None));
    }

    #[test]
    fn the_still_shows_the_part_of_the_picture_the_screen_shows() {
        // A 1920×1080 picture on a 1080×1920 screen: the whole height, a strip in the middle.
        assert_eq!(still_rect((1920, 1080), (1080, 1920), Frame::CENTRED), (656, 0, 608, 1080));
        // Moved to the left edge, then twice as close: the strip the screen shows.
        assert_eq!(still_rect((1920, 1080), (1080, 1920), Frame { x: 0.0, y: 0.5, zoom: 1.0 }), (0, 0, 608, 1080));
        assert_eq!(still_rect((1920, 1080), (1080, 1920), Frame { x: 0.5, y: 0.5, zoom: 2.0 }), (808, 270, 304, 540));
        // Never outside the picture, whatever the frame asks for.
        for frame in [Frame { x: 0.0, y: 0.0, zoom: 8.0 }, Frame { x: 1.0, y: 1.0, zoom: 1.0 }, Frame { x: 0.5, y: 0.5, zoom: 1e9 }] {
            let (x, y, w, h) = still_rect((1920, 1080), (1080, 1920), frame);
            assert!(x + w <= 1920 && y + h <= 1080 && w > 0 && h > 0, "{frame:?} gave {x},{y} {w}x{h}");
        }
    }

    #[test]
    fn the_wallpapers_own_sound_is_played_unless_no_sound_is_given() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        // Played by default: nothing has to be asked for.
        assert!(sound_enabled(&args(&["/wallpapers/one"])));
        // --no-sound: the sound the wallpapers themselves carry is never opened.
        assert!(!sound_enabled(&args(&["/wallpapers/one", "--no-sound"])));
        // --audio and --no-audio are another thing: the sound that is analysed for the
        // reactive wallpapers. They never silence the wallpapers' own sound...
        assert!(sound_enabled(&args(&["/wallpapers/one", "--no-audio"])));
        assert!(sound_enabled(&args(&["/wallpapers/one", "--audio", "song.mp3"])));
        // ...and --no-sound never changes what the reactive wallpapers hear.
        assert_eq!(audio_source(&args(&["/wallpapers/one", "--no-sound", "--audio", "song.mp3"])), Some(Some(PathBuf::from("song.mp3"))));
        assert_eq!(audio_source(&args(&["/wallpapers/one", "--no-sound", "--no-audio"])), None);
        assert_eq!(audio_source(&args(&["/wallpapers/one"])), Some(None), "the sound the computer plays");
    }

    #[test]
    fn the_usage_names_no_sound_next_to_audio() {
        let line = usage();
        assert!(line.contains("--audio SOUND_FILE"), "{line}");
        assert!(line.contains("--no-sound"), "{line}");
        // The modes must stay named as they were.
        assert!(line.contains("--desktop") && line.contains("--gnome"), "{line}");
    }
}
