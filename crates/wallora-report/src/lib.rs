//! Schema, export and live collection for Wallora diagnostics.

mod anchors;
mod engine;
mod findings;
mod machine;
mod privacy;
pub mod snapshot;

pub use anchors::RenderTarget;
pub use machine::{ScreenInfo, attached_screens};

use engine::Engine;
use machine::Machine;
use privacy::Privacy;
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use wallora_render::{Assets, Gpu, Layers, gpu::Report};
use wallora_scene::{Project, Scene, UserValues};

#[derive(Clone, Copy)]
pub enum Reader {
    View,
    Gnome,
    Desktop,
    Wayland,
    Snapshot,
    Report,
}

impl Reader {
    fn name(self) -> &'static str {
        match self {
            Self::View => "wallora-view",
            Self::Gnome => "wallora-view --gnome",
            Self::Desktop => "wallora-view --desktop",
            Self::Wayland => "wallora-wayland",
            Self::Snapshot => "wallora-snapshot",
            Self::Report => "wallora-report",
        }
    }
}

pub(crate) struct Source {
    id: String,
    title: String,
    kind: String,
    rating: Option<String>,
    defaults: UserValues,
    /// Picture settings (`scenetexture`) still empty: the wallpaper shows a placeholder.
    pictures: Vec<String>,
    reader: Reader,
}

impl Source {
    fn new(dir: &Path, project: &Project, reader: Reader) -> Self {
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| {
                let path = dir.canonicalize().ok()?;
                Some(path.file_name()?.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "local".into());
        let meta = read_json(&dir.join("project.json"));
        let defaults = project.default_values();
        let chosen = wallora_library::load_user_values(&id);
        let pictures = project
            .ordered_properties()
            .into_iter()
            .filter(|(key, p)| {
                let value = chosen.get(*key).or_else(|| defaults.get(*key));
                p.kind == "scenetexture" && value.and_then(|v| v.as_str()).unwrap_or_default().is_empty()
            })
            // Its label, unless it is an editor key (`ui_editor_…`): then the setting's own name.
            .map(|(key, p)| if p.text.is_empty() || p.text.starts_with("ui_") { key.to_owned() } else { p.text.clone() })
            .collect();
        Self {
            id,
            title: project.title.clone(),
            kind: project.kind.clone(),
            rating: meta["contentrating"].as_str().map(str::to_owned),
            defaults,
            pictures,
            reader,
        }
    }

    pub fn saved(&self) -> UserValues {
        wallora_library::load_user_values(&self.id)
            .into_iter()
            .filter(|(k, value)| self.defaults.get(k).is_some_and(|default| default != value))
            .collect()
    }
}

struct Sample {
    scene: Scene,
    layers: Layers,
    outputs: Vec<RenderTarget>,
    screens: Vec<ScreenInfo>,
}

pub struct DiagnosticReport(Value);

impl DiagnosticReport {
    fn from_value(value: Value, privacy: &Privacy) -> Self {
        let mut report = Self(privacy.scrub_value(value));
        report.refresh_findings();
        report
    }

    /// A wallpaper whose report could not be made (in a combined report).
    pub fn failed(dir: &Path, error: &str) -> Self {
        let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let title = wallora_scene::from_slice::<Project>(&std::fs::read(dir.join("project.json")).unwrap_or_default()).map(|p| (p.title, p.kind)).ok();
        let (title, kind) = title.unwrap_or_default();
        let mut report = Self::from_value(
            json!({"schema": 1, "wallpaper": {"title": title, "workshop_id": id, "type": kind}, "engine": {"report_failed": error}}),
            &Privacy::system(),
        );
        let error = report.0["engine"]["report_failed"].as_str().unwrap_or("unknown").to_owned();
        report.0["findings"] = json!([format!("No report: {error}. Only scene wallpapers are read so far (videos and web pages are played as they are).")]);
        report
    }

    fn refresh_findings(&mut self) {
        if self.0.is_object() {
            self.0["findings"] = json!(findings::findings(&self.0));
        }
    }

    /// Takes what the players measured on the real screens (where each layer landed, speed,
    /// screens) from the report of their last run of this wallpaper, if there is one; the rest
    /// (textures, settings, engine findings) stays as computed now by this version.
    pub fn merge_saved(&mut self) {
        let Some(id) = self.0["wallpaper"]["workshop_id"].as_str() else { return };
        let Some(saved) = cache_path(id).filter(|p| p.is_file()).and_then(|p| {
            let age = p.metadata().and_then(|m| m.modified()).ok()?.elapsed().ok()?.as_secs() / 60;
            Some((Self::load(&p).ok()?, age))
        }) else {
            return;
        };
        let (saved, minutes) = (saved.0.0, saved.1);
        if saved["anchors"]["objects"].as_array().is_none_or(Vec::is_empty) {
            return;
        }
        let parallax = self.0["anchors"]["camera_parallax"].clone();
        self.0["anchors"] = saved["anchors"].clone();
        if self.0["anchors"]["camera_parallax"].is_null() {
            self.0["anchors"]["camera_parallax"] = parallax;
        }
        self.0["engine"]["performance"] = saved["engine"]["performance"].clone();
        self.0["machine"]["screens"] = saved["machine"]["screens"].clone();
        // A measure taken by another build may predate a fix: say so, the user replays it.
        let older = saved["wallora"]["commit"].as_str().filter(|c| Some(*c) != option_env!("WALLORA_BUILD_COMMIT"));
        self.0["measured_on_screens"] = json!(format!(
            "by {}, {minutes} min ago{}",
            saved["wallora"]["reader"].as_str().unwrap_or("a player"),
            older.map(|c| format!(", with an older build ({}): apply the wallpaper again to measure this one", &c[..c.len().min(7)])).unwrap_or_default()
        ));
        self.refresh_findings();
    }

    fn collect(
        source: &Source,
        privacy: &Privacy,
        assets: &Assets,
        machine: &Machine,
        sample: &Sample,
        user: &UserValues,
        engine: &Engine,
    ) -> Self {
        let (anchors, counts) =
            anchors::anchors(assets, &sample.scene, &sample.layers, user, &sample.outputs);
        let resources = assets.resources();
        let live = !matches!(source.reader, Reader::Snapshot | Reader::Report);
        Self::from_value(
            json!({
                "schema": 1,
                "machine": machine.value(&sample.screens),
                "wallora": {
                    "version": env!("CARGO_PKG_VERSION"), "commit": option_env!("WALLORA_BUILD_COMMIT"),
                    "reader": source.reader.name(), "settings": saved_settings(),
                },
                "wallpaper": {
                    "workshop_id": source.id.parse::<u64>().ok().map(|_| source.id.as_str()),
                    "title": source.title, "type": source.kind, "contentrating": source.rating,
                    "formats": {
                        "package": assets.package_version().map(|v| format!("PKGV{v:04}")),
                        "texture": resources.texture_versions, "model": resources.model_versions,
                        "scene": sample.scene.version,
                    },
                    "object_counts": counts, "properties": source.saved(),
                    "pictures_to_choose": source.pictures,
                    "textures": textures(&resources.textures),
                },
                "anchors": anchors,
                "engine": engine.value(assets, Instant::now(), live),
            }),
            privacy,
        )
    }

    /// A saved report (such as a player's cache file), scrubbed again before it is shown or copied.
    pub fn load(path: &Path) -> io::Result<Self> {
        let value: Value = serde_json::from_slice(&std::fs::read(path)?).map_err(io::Error::other)?;
        if !value.is_object() {
            return Err(io::Error::other("not a diagnostic report"));
        }
        Ok(Self::from_value(value, &Privacy::system()))
    }

    pub fn json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(&self.0).map(|mut text| {
            text.push('\n');
            text
        })
    }

    pub fn text(&self) -> String {
        let mut out = format!("Wallora diagnostic report (schema {})\n", self.0["schema"]);
        self.shared_text(&mut out);
        self.wallpaper_text(&mut out);
        out
    }

    /// Several wallpapers in one text: the machine and Wallora once, then each wallpaper.
    pub fn combined(reports: &[Self]) -> String {
        let Some(first) = reports.first() else { return String::new() };
        let mut out = format!("Wallora diagnostic report (schema {}), {} wallpapers\n", first.0["schema"], reports.len());
        for (i, r) in reports.iter().enumerate() {
            let w = &r.0["wallpaper"];
            let _ = writeln!(out, "  {}. {} ({})", i + 1, w["title"].as_str().unwrap_or("?"), w["workshop_id"].as_str().unwrap_or("local"));
        }
        first.shared_text(&mut out);
        for (i, r) in reports.iter().enumerate() {
            let w = &r.0["wallpaper"];
            let _ = writeln!(out, "\n════════ {}/{} · {} ({}) ════════", i + 1, reports.len(), w["title"].as_str().unwrap_or("?"), w["workshop_id"].as_str().unwrap_or("local"));
            r.wallpaper_text(&mut out);
        }
        out
    }

    fn shared_text(&self, out: &mut String) {
        for section in ["machine", "wallora"] {
            let _ = writeln!(out, "\n{}", section.to_ascii_uppercase());
            write_text(out, &self.0[section], 1);
        }
    }

    fn wallpaper_text(&self, out: &mut String) {
        match self.0["measured_on_screens"].as_str() {
            Some(measured) => { let _ = writeln!(out, "Layers and speed measured on the user's screens {measured}."); }
            None => { let _ = writeln!(out, "Computed offscreen (the wallpaper was not played since reports exist): no real screens, no speed."); }
        }
        let _ = writeln!(out, "\nFINDINGS");
        for line in self.0["findings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let _ = writeln!(out, "  - {line}");
        }
        let mut wallpaper = self.0["wallpaper"].clone();
        let textures = wallpaper.as_object_mut().and_then(|w| w.remove("textures")).unwrap_or_default();
        let _ = writeln!(out, "\nWALLPAPER");
        write_text(out, &wallpaper, 1);
        if let Some(textures) = textures.as_object().filter(|t| !t.is_empty()) {
            let _ = writeln!(out, "\nTEXTURES ({})", textures.len());
            for (path, t) in textures {
                let _ = writeln!(out, "  {path}  {}", texture_line(t));
            }
        }
        let _ = writeln!(out, "\nENGINE");
        write_text(out, &self.0["engine"], 1);
        layers_text(out, &self.0["anchors"]);
        if let Some(map) = self.0.as_object() {
            for (key, value) in map {
                if !matches!(key.as_str(), "schema" | "machine" | "wallora" | "wallpaper" | "anchors" | "engine" | "findings" | "measured_on_screens") {
                    let _ = writeln!(out, "\n{}", key.to_ascii_uppercase());
                    write_text(out, value, 1);
                }
            }
        }
    }

    pub fn write(&self, path: &Path, text: bool) -> io::Result<()> {
        let bytes = if text { self.text() } else { self.json()? };
        write_atomic(path, bytes.as_bytes())
    }
}

fn write_text(out: &mut String, value: &Value, depth: usize) {
    let spaces = "  ".repeat(depth);
    let leaf = |value: &Value| {
        !matches!(value, Value::Object(map) if !map.is_empty())
            && !matches!(value, Value::Array(values) if values.iter().any(|v| matches!(v, Value::Object(_) | Value::Array(_))))
    };
    match value {
        Value::Object(map) => {
            for (key, value) in map.iter().filter(|(_, v)| !empty(v)) {
                if leaf(value) {
                    let _ = writeln!(out, "{spaces}{key}: {}", rounded(value));
                } else {
                    let _ = writeln!(out, "{spaces}{key}:");
                    write_text(out, value, depth + 1);
                }
            }
        }
        Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                let _ = writeln!(out, "{spaces}[{}]", index + 1);
                write_text(out, value, depth + 1);
            }
        }
        other => {
            let _ = writeln!(out, "{spaces}{other}");
        }
    }
}

/// Floats with two decimals at most (the text is read by people; the JSON keeps them whole).
fn rounded(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.is_f64() => n.as_f64().map(|f| json!((f * 100.0).round() / 100.0)).unwrap_or(Value::Null),
        Value::Array(a) => Value::Array(a.iter().map(rounded).collect()),
        other => other.clone(),
    }
}

/// Nothing to say: left out of the text (`null`, `[]`, `{}`).
fn empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

/// A number as short as it stays readable (pixels and scene units: one decimal at most).
fn short(value: &Value) -> String {
    match value.as_f64() {
        Some(f) if (f - f.round()).abs() < 0.05 => format!("{:.0}", f.round() + 0.0),
        Some(f) => format!("{f:.1}"),
        None => value.to_string(),
    }
}

fn vector(value: &Value, dims: usize) -> String {
    value.as_array().map(|a| a.iter().take(dims).map(short).collect::<Vec<_>>().join(",")).unwrap_or_default()
}

/// Texture facts, as the report keeps them.
fn textures(all: &std::collections::BTreeMap<String, wallora_render::diagnostics::TextureInfo>) -> Value {
    Value::Object(all.iter().map(|(path, t)| {
        let format = match t.format { 0 => "RGBA8888".to_owned(), 4 => "DXT5".into(), 6 => "DXT3".into(), 7 => "DXT1".into(), 8 => "RG88".into(), 9 => "R8".into(), 12 => "BC7".into(), n => format!("format {n}") };
        let mut info = json!({"format": format, "size": t.size, "image": t.image, "flags": t.flag_names()});
        if let Some((frames, seconds)) = t.frames {
            info["frames"] = json!(frames);
            info["seconds"] = json!(seconds);
        }
        (path.clone(), info)
    }).collect())
}

fn texture_line(t: &Value) -> String {
    let size = |key: &str| t[key].as_array().map(|s| format!("{}×{}", short(&s[0]), short(&s[1]))).unwrap_or_default();
    let mut line = format!("{} {}", t["format"].as_str().unwrap_or("?"), size("size"));
    if t["image"] != t["size"] && t["image"].is_array() {
        let _ = write!(line, " (picture {})", size("image"));
    }
    let flags: Vec<_> = t["flags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !flags.is_empty() {
        let _ = write!(line, " [{}]", flags.join(", "));
    }
    if let Some(frames) = t["frames"].as_u64() {
        let _ = write!(line, " {frames} frames over {} s", short(&t["seconds"]));
    }
    line
}

/// One line per layer: only what differs from the defaults, then where it lands on each screen.
fn layers_text(out: &mut String, anchors: &Value) {
    let objects = anchors["objects"].as_array().map(Vec::as_slice).unwrap_or_default();
    if objects.is_empty() {
        return;
    }
    let _ = writeln!(out, "\nLAYERS ({}), scene {} {}{}", objects.len(), vector(&anchors["scene_size"], 2).replace(',', "×"), anchors["projection"].as_str().unwrap_or(""),
        anchors["camera_parallax"].as_f64().map(|a| format!(", camera parallax {a}")).unwrap_or_default());
    for (i, o) in anchors["outputs"].as_array().into_iter().flatten().enumerate() {
        let _ = writeln!(out, "  screen {}: {} px, scale {}, offset {}, crop {}", i + 1, vector(&o["size_px"], 2).replace(',', "×"), vector(&o["scale"], 2), vector(&o["offset_px"], 2), vector(&o["crop_uv"], 4));
    }
    for o in objects {
        let mut line = format!("  #{} {}", o["id"], o["type"].as_str().unwrap_or("?"));
        if let Some(name) = o["name"].as_str().filter(|n| !n.is_empty()) {
            let _ = write!(line, " \"{name}\"");
        }
        if o["visible"] != Value::Bool(true) {
            line.push_str(" (hidden)");
        }
        let _ = write!(line, " at {}", vector(&o["origin"], 2));
        if !o["size"].is_null() {
            let _ = write!(line, " size {}", vector(&o["size"], 2).replace(',', "×"));
        }
        let skip = |key: &str, default: f64| o[key].as_array().is_none_or(|a| a.iter().all(|v| v.as_f64() == Some(default)));
        for (key, label, default) in [("scale", "scale", 1.0), ("angles", "angles", 0.0), ("parallax_depth", "depth", 0.0)] {
            if !skip(key, default) {
                let _ = write!(line, " {label} {}", vector(&o[key], 3));
            }
        }
        if let Some(a) = o["alignment"].as_str().filter(|a| *a != "center") {
            let _ = write!(line, " align {a}");
        }
        if let Some(b) = o["blend"].as_str().filter(|b| *b != "Normal") {
            let _ = write!(line, " blend {b}");
        }
        let effects: Vec<_> = o["effects"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|e| e.trim_start_matches("effects/").trim_end_matches("/effect.json")).collect();
        if !effects.is_empty() {
            let _ = write!(line, " effects {}", effects.join(","));
        }
        for (i, output) in o["outputs"].as_array().into_iter().flatten().enumerate() {
            let rect = |r: &Value| r.as_array().map(|r| format!("{},{} {}×{}", short(&r[0]), short(&r[1]), short(&r[2]), short(&r[3])));
            let place = match (rect(&output["rect_px"]), rect(&output["clipped_rect_px"])) {
                (None, _) => continue,
                (Some(_), None) => "OFF SCREEN".to_owned(),
                (Some(full), Some(seen)) if full == seen => full,
                (Some(full), Some(seen)) => format!("{seen} (whole {full})"),
            };
            let _ = write!(line, " | s{} {place}", i + 1);
        }
        let _ = writeln!(out, "{line}");
    }
}

fn read_json(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| wallora_scene::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn saved_settings() -> Value {
    let raw = wallora_desktop::Settings::path()
        .map(|path| read_json(&path))
        .unwrap_or_default();
    selected_settings(&raw)
}

fn selected_settings(raw: &Value) -> Value {
    let valid = |key| match key {
        "preset" => raw[key]
            .as_str()
            .is_some_and(|s| wallora_desktop::settings::PRESETS.contains(&s)),
        "fps" => raw[key].is_number(),
        "gamescreen" => raw[key].is_u64(),
        "showmature" | "blurmature" => raw[key].is_boolean(),
        _ => raw[key]
            .as_str()
            .is_some_and(|s| matches!(s, "run" | "mute" | "pause" | "pauseall" | "stop")),
    };
    Value::Object(
        [
            "preset",
            "fps",
            "playbackmaximized",
            "playbackfullscreen",
            "playbackfocus",
            "playbackonbattery",
            "gamescreen",
            "showmature",
            "blurmature",
        ]
        .into_iter()
        .filter(|key| valid(*key))
        .map(|key| (key.to_owned(), raw[key].clone()))
        .collect::<Map<_, _>>(),
    )
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "report has no file name"))?;
    std::fs::create_dir_all(parent)?;
    let (temporary, mut file) = loop {
        let mut temporary = std::ffi::OsString::from(".");
        temporary.push(name);
        temporary.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = parent.join(temporary);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

fn cache_path(id: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".cache")))?;
    Some(dir.join("wallora/reports").join(format!("{id}.json")))
}

/// Per-player state. Progress is written locally when the first frame is presented, every minute,
/// and on orderly shutdown, using the last presented scene and output geometry.
pub struct LiveReport {
    source: Source,
    privacy: Privacy,
    engine: Engine,
    machine: Option<Machine>,
    last_frame: Option<Sample>,
    last_attempt: Option<Instant>,
}

impl LiveReport {
    pub fn new(dir: &Path, project: &Project, assets: &Assets, reader: Reader) -> Self {
        assets.enable_diagnostics();
        Self {
            source: Source::new(dir, project, reader),
            privacy: Privacy::system(),
            engine: Engine::default(),
            machine: None,
            last_frame: None,
            last_attempt: None,
        }
    }

    pub fn scripts(&mut self, errors: &[String]) {
        self.engine.scripts(&self.privacy, errors);
    }

    pub fn rendered(&mut self, report: &Report) {
        self.engine.rendered(&self.privacy, report);
    }

    pub fn frame(&mut self, assets: &Assets, gpu: &Gpu, user: &UserValues, frame: Frame) {
        self.engine.layers(&frame.scene, &frame.layers);
        if frame.outputs.is_empty() {
            return;
        }
        let now = Instant::now();
        self.engine.frame(now, frame.cpu_ms, frame.gpu_ms, true);
        self.machine
            .get_or_insert_with(|| Machine::new(gpu, Vec::new()));
        self.last_frame = Some(Sample {
            scene: frame.scene,
            layers: frame.layers,
            outputs: frame.outputs,
            screens: frame.screens,
        });
        if self
            .last_attempt
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(60))
        {
            self.finish(assets, user);
            self.engine.published(Instant::now());
        }
    }

    pub fn finish(&mut self, assets: &Assets, user: &UserValues) {
        let (Some(machine), Some(sample), Some(path)) =
            (&self.machine, &self.last_frame, cache_path(&self.source.id))
        else {
            return;
        };
        self.last_attempt = Some(Instant::now());
        let doc = DiagnosticReport::collect(
            &self.source,
            &self.privacy,
            assets,
            machine,
            sample,
            user,
            &self.engine,
        );
        if let Err(error) = doc.write(&path, false) {
            eprintln!("diagnostic report not written: {error}");
        }
    }
}

pub struct Frame {
    pub scene: Scene,
    pub layers: Layers,
    pub outputs: Vec<RenderTarget>,
    pub screens: Vec<ScreenInfo>,
    pub cpu_ms: f64,
    pub gpu_ms: Option<f64>,
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn request_shutdown(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::Relaxed);
}

/// The application loop observes the flag and flushes normally. The handler itself only sets a flag.
pub fn watch_shutdown() -> io::Result<()> {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // A zero-initialized action with the empty mask accepts only the installed function pointer.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = request_shutdown as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

pub fn shutdown_requested() -> bool {
    SHUTDOWN.load(Ordering::Relaxed)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_formats_remove_private_data_from_every_section_and_nested_key() {
        let home = "/home/private-user";
        let user = "private-user";
        let host = "private-box";
        let account = "private-account";
        let privacy = Privacy::new(Some(home), &[user], &[host], &[account]);
        let report = DiagnosticReport::from_value(
            json!({
                "schema": 1,
                "machine": {"private-box": "private-user [2001:0db8::1]:443 fe80::1%wlan0"},
                "wallora": {"settings": {"preset": "private-box PATH=/random/dir TZ=Europe/Paris"}},
                "wallpaper": {"title": "Café private-user private-box 203.0.113.5 AA:BB:CC:DD:EE:FF",
                    "properties": {"private-user": [76561198000000000_u64, "private-account", "steam account: hidden_account"]}},
                "anchors": {"objects": [{"name": "PRIVATE-USER", "effect": "C:\\Users\\private-user\\stuff"}]},
                "engine": {"errors": ["read /home/private-user/test/private-user/data at private-box",
                    "file:///opt/elsewhere/file [U:1:12345] STEAM_0:1:74200", "2001:db8:0:1:2:3:4:5"]},
            }),
            &privacy,
        );
        for output in [report.json().unwrap(), report.text()] {
            for forbidden in [
                home,
                user,
                host,
                account,
                "PRIVATE-USER",
                "hidden_account",
                "203.0.113.5",
                "AA:BB:CC:DD:EE:FF",
                "2001:0db8::1",
                "fe80::1",
                "wlan0",
                "2001:db8:0:1:2:3:4:5",
                "76561198000000000",
                "[U:1:12345]",
                "STEAM_0:1:74200",
                "/opt/elsewhere",
                "/random/dir",
                "Europe/Paris",
            ] {
                assert!(!output.contains(forbidden), "{forbidden} in {output}");
            }
            assert!(output.contains("~/test/<user>/data"), "{output}");
            assert!(output.contains("Café"));
        }
    }

    #[test]
    fn report_replaces_the_previous_file_atomically_and_privately() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wallora-report-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("diagnostic.json");
        write_atomic(&path, br#"{"schema":0}"#).unwrap();
        std::thread::scope(|scope| {
            for generation in 1..=4 {
                let path = &path;
                scope.spawn(move || {
                    let bytes =
                        json!({"schema": 1, "generation": generation, "padding": "x".repeat(8192)})
                            .to_string();
                    write_atomic(path, bytes.as_bytes()).unwrap();
                });
            }
        });
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["schema"], 1);
        assert!(
            saved["generation"]
                .as_i64()
                .is_some_and(|generation| (1..=4).contains(&generation))
        );
        assert_eq!(saved["padding"].as_str().unwrap().len(), 8192);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_settings_accept_only_the_documented_types_and_keys() {
        let settings = selected_settings(&json!({
            "preset": "high", "fps": 40, "gamescreen": "private-user",
            "showmature": true, "shadow_mode": "private-box", "playbackfocus": "pause",
            "playbackfullscreen": {"value": "pause", "token": "private-token"}
        }));
        assert_eq!(
            settings,
            json!({"preset": "high", "fps": 40, "showmature": true, "playbackfocus": "pause"})
        );
    }
}
