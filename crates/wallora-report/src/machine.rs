use serde_json::{Value, json};
use smithay_client_toolkit::{
    delegate_registry,
    output::{OutputHandler, OutputInfo, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
};
use wallora_desktop::{gnome, session};
use wallora_render::Gpu;
use wayland_client::{Connection, QueueHandle, globals::registry_queue_init, protocol::wl_output};
use x11rb::protocol::randr::{self, ConnectionExt};

#[derive(Clone, Debug)]
pub struct ScreenInfo {
    pub pixels: (u32, u32),
    pub scale: Option<[f64; 2]>,
    pub refresh_hz: Option<f64>,
    pub orientation: Option<&'static str>,
}

impl ScreenInfo {
    fn value(&self) -> Value {
        json!({"size_px": self.pixels, "scale": self.scale, "refresh_hz": self.refresh_hz, "orientation": self.orientation})
    }

    pub fn from_gnome(screen: &gnome::Screen) -> Self {
        Self {
            pixels: screen.native,
            scale: Some([screen.scale; 2]),
            refresh_hz: screen.refresh_hz,
            orientation: orientation(screen.transform as usize),
        }
    }

    pub fn from_wayland(info: &OutputInfo) -> Option<Self> {
        let mode = info.modes.iter().find(|mode| mode.current)?;
        let (w, h) = (
            u32::try_from(mode.dimensions.0).ok()?,
            u32::try_from(mode.dimensions.1).ok()?,
        );
        let transform = info.transform as usize;
        let pixels = if transform % 2 == 1 { (h, w) } else { (w, h) };
        let scale = info
            .logical_size
            .filter(|&(w, h)| w > 0 && h > 0)
            .map(|(w, h)| {
                [
                    f64::from(pixels.0) / f64::from(w),
                    f64::from(pixels.1) / f64::from(h),
                ]
            })
            .or_else(|| (info.scale_factor > 0).then_some([f64::from(info.scale_factor); 2]));
        Some(Self {
            pixels,
            scale,
            refresh_hz: (mode.refresh_rate > 0).then_some(f64::from(mode.refresh_rate) / 1000.0),
            orientation: orientation(transform),
        })
    }
}

fn orientation(transform: usize) -> Option<&'static str> {
    [
        "normal",
        "90",
        "180",
        "270",
        "flipped",
        "flipped-90",
        "flipped-180",
        "flipped-270",
    ]
    .get(transform)
    .copied()
}

/// Reads only local display metadata. No surfaces or windows are created.
pub fn attached_screens() -> Vec<ScreenInfo> {
    if session::desktop_name() == Some("GNOME")
        && let Some(bus) = gnome::bus().filter(|bus| bus.starts_with("unix:"))
        && let Some(screens) = gnome::screens(&bus)
    {
        return screens.iter().map(ScreenInfo::from_gnome).collect();
    }
    match session::display_server() {
        Some("Wayland") => wayland_screens().unwrap_or_default(),
        Some("X11") => x11_screens().unwrap_or_default(),
        _ => Vec::new(),
    }
}

struct Outputs {
    registry: RegistryState,
    output: OutputState,
}

impl OutputHandler for Outputs {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ProvidesRegistryState for Outputs {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_registry!(Outputs);
smithay_client_toolkit::delegate_dispatch2!(Outputs);

fn wayland_screens() -> Option<Vec<ScreenInfo>> {
    // WAYLAND_SOCKET may be a one-use inherited descriptor owned by the caller.
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return None;
    }
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init(&connection).ok()?;
    let mut state = Outputs {
        registry: RegistryState::new(&globals),
        output: OutputState::new(&globals, &queue.handle()),
    };
    queue.roundtrip(&mut state).ok()?;
    queue.roundtrip(&mut state).ok()?;
    Some(
        state
            .output
            .outputs()
            .filter_map(|output| ScreenInfo::from_wayland(&state.output.info(&output)?))
            .collect(),
    )
}

fn x11_screens() -> Option<Vec<ScreenInfo>> {
    use x11rb::connection::Connection as _;
    let display = std::env::var("DISPLAY").ok()?;
    if !(display.starts_with(':') || display.starts_with("unix:")) {
        return None;
    }
    let (connection, index) = x11rb::connect(Some(&display)).ok()?;
    let root = connection.setup().roots.get(index)?.root;
    let resources = connection
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    Some(
        resources
            .crtcs
            .into_iter()
            .filter_map(|crtc| {
                let crtc = connection
                    .randr_get_crtc_info(crtc, resources.config_timestamp)
                    .ok()?
                    .reply()
                    .ok()?;
                let mode = resources.modes.iter().find(|mode| mode.id == crtc.mode)?;
                let period = f64::from(mode.htotal) * f64::from(mode.vtotal);
                let flags = u32::from(mode.mode_flags);
                let hz = f64::from(mode.dot_clock) / period
                    * if flags & u32::from(randr::ModeFlag::INTERLACE) != 0 {
                        2.0
                    } else {
                        1.0
                    }
                    / if flags & u32::from(randr::ModeFlag::DOUBLE_SCAN) != 0 {
                        2.0
                    } else {
                        1.0
                    };
                let rotation = u16::from(crtc.rotation);
                let angle = ((rotation & 0x0f).trailing_zeros() as usize).min(3);
                Some(ScreenInfo {
                    pixels: (u32::from(crtc.width), u32::from(crtc.height)),
                    scale: Some([1.0; 2]),
                    refresh_hz: (hz.is_finite() && hz > 0.0).then_some(hz),
                    orientation: orientation(angle + if rotation & 0x30 != 0 { 4 } else { 0 }),
                })
            })
            .collect(),
    )
}

pub(crate) struct Machine {
    system: Value,
    gpu: Value,
    screens: Vec<ScreenInfo>,
}

impl Machine {
    pub fn new(gpu: &Gpu, screens: Vec<ScreenInfo>) -> Self {
        let adapter = gpu.adapter().get_info();
        let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu_field = |record: &'_ str, key: &str| {
            record
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.trim() == key)
                .map(|(_, value)| value.trim().to_owned())
        };
        let physical: std::collections::BTreeSet<_> = cpu
            .split("\n\n")
            .filter_map(|record| {
                Some((
                    cpu_field(record, "physical id")?,
                    cpu_field(record, "core id")?,
                ))
            })
            .collect();
        let logical = cpu
            .lines()
            .filter(|line| {
                line.split_once(':')
                    .is_some_and(|(key, _)| key.trim() == "processor")
            })
            .count();
        let cores = (!physical.is_empty())
            .then_some(physical.len())
            .or_else(|| std::thread::available_parallelism().ok().map(usize::from));
        let mem = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|contents| {
                contents
                    .lines()
                    .find_map(|line| line.strip_prefix("MemTotal:"))?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            });
        Self {
            system: json!({
                "distribution": distribution(&std::fs::read_to_string("/etc/os-release").unwrap_or_default()),
                "kernel": std::fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|s| s.trim().to_owned()),
                "desktop": session::desktop_name(),
                "session": session::display_server(),
                "cpu": {"model": cpu_field(&cpu, "model name").or_else(|| cpu_field(&cpu, "Hardware")), "cores": cores, "logical_cpus": (logical > 0).then_some(logical)},
                "memory_kib": mem,
            }),
            gpu: json!({
                "name": adapter.name, "driver": adapter.driver, "driver_version": adapter.driver_info,
                "type": format!("{:?}", adapter.device_type), "backend": format!("{:?}", adapter.backend),
                "vulkan_version": gpu.vulkan_version().map(|[a, b, c]| format!("{a}.{b}.{c}")),
            }),
            screens,
        }
    }

    pub fn value(&self, current: &[ScreenInfo]) -> Value {
        let mut machine = self.system.clone();
        machine["gpu"] = self.gpu.clone();
        let screens = if current.is_empty() {
            &self.screens
        } else {
            current
        };
        machine["screens"] = Value::Array(screens.iter().map(ScreenInfo::value).collect());
        machine
    }
}

fn distribution(contents: &str) -> Value {
    Value::Object(
        contents
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                matches!(key, "NAME" | "VERSION_ID" | "ID").then(|| {
                    (
                        key.to_owned(),
                        Value::String(value.trim().trim_matches(['"', '\'']).to_owned()),
                    )
                })
            })
            .collect(),
    )
}
