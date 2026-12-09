//! Playing a wallpaper's own sound.
//!
//! `Capture` listens to the sound of the computer; this module plays the sound a wallpaper
//! ships. As everywhere in this crate there is no native audio library: `ffmpeg` decodes the
//! file to raw interleaved stereo `f32` samples on a pipe, and a helper process (`pw-cat`, or
//! `pacat` on a machine without PipeWire) plays what is written to its standard input. Volume
//! and mute are applied to the samples here, before the helper, so that both backends behave
//! alike and no server-side volume is touched.
//!
//! Nothing is wired into the players yet: `wallora-view` and `wallora-wayland` only analyse
//! sound today.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::RATE;

/// Decodes the sound file, as `Capture::file` already does.
pub const DECODER: &str = "ffmpeg";
pub const CHANNELS: u16 = 2;
pub const SAMPLE_BYTES: usize = 4;
/// One stereo frame: left then right, each a little-endian `f32`.
pub const FRAME_BYTES: usize = SAMPLE_BYTES * CHANNELS as usize;
/// Sound the helper may still play when a suspension takes effect (plus the pipe's own buffer).
pub const LATENCY_MS: u32 = 100;
/// Samples moved at once, in whole frames.
const CHUNK: usize = 4096;
/// How long the pump sleeps while the sound is suspended.
const PARK: Duration = Duration::from_millis(10);
/// Helper messages kept for `Output::failure`.
const ERROR_CHARS: usize = 400;

/// A helper process that plays raw samples written to its standard input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backend {
    name: &'static str,
    program: String,
    args: Vec<String>,
}

impl Backend {
    /// PipeWire's own tool: a native stream, not one going through the PulseAudio emulation.
    /// The defaults of `pw-cat` (`--media-role` Music, `--media-category` Playback) are the
    /// ones a wallpaper's sound wants.
    pub fn pipewire() -> Self {
        let mut args: Vec<String> = ["--playback", "--raw", "--format", "f32"].map(String::from).to_vec();
        args.extend(["--rate".to_string(), RATE.to_string(), "--channels".to_string(), CHANNELS.to_string()]);
        args.extend(["--latency".to_string(), format!("{LATENCY_MS}ms"), "-".to_string()]);
        Self::command("PipeWire", "pw-cat", args)
    }

    /// PulseAudio's tool, the same family as the `parec` of `Capture::system`.
    pub fn pulse() -> Self {
        Self::command("PulseAudio", "pacat", [
            "--playback".to_string(),
            "--raw".to_string(),
            "--format=float32le".to_string(),
            format!("--channels={CHANNELS}"),
            format!("--rate={RATE}"),
            format!("--latency-msec={LATENCY_MS}"),
        ])
    }

    /// Any helper reading raw samples on its standard input (tests, other sound servers).
    pub fn command<I, S>(name: &'static str, program: impl Into<String>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self { name, program: program.into(), args: args.into_iter().map(Into::into).collect() }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    fn spawn(&self) -> Result<Child, String> {
        Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: `{}` not available: {e}", self.name, self.program))
    }
}

/// The helper programs found on the `PATH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Available {
    pub pipewire: bool,
    pub pulse: bool,
    pub ffmpeg: bool,
}

impl Available {
    /// Looks at the `PATH` only: whether a sound server is running is found out by the first
    /// write to the helper, which then fails the output with the server's own message.
    pub fn probe() -> Self {
        Self { pipewire: on_path("pw-cat"), pulse: on_path("pacat"), ffmpeg: on_path(DECODER) }
    }

    /// PipeWire first, PulseAudio as fallback; what is missing is named when there is none.
    pub fn select(&self) -> Result<Backend, String> {
        let backend = if self.pipewire {
            Some(Backend::pipewire())
        } else if self.pulse {
            Some(Backend::pulse())
        } else {
            None
        };
        let mut missing = Vec::new();
        if !self.ffmpeg {
            missing.push(format!("`{DECODER}` to decode the sound file"));
        }
        if backend.is_none() {
            missing.push("`pw-cat` (PipeWire, package pipewire-utils) or `pacat` (PulseAudio, package pulseaudio-utils) to play it".to_string());
        }
        match backend {
            Some(backend) if missing.is_empty() => Ok(backend),
            _ => Err(format!("no sound output: missing {}", missing.join("; "))),
        }
    }
}

/// Whether `program` is an executable file of one of the `PATH` directories.
pub fn on_path(program: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(program);
        std::fs::metadata(&candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// The backend of this machine.
pub fn detect() -> Result<Backend, String> {
    Available::probe().select()
}

/// `ffmpeg` reading `path` as raw interleaved stereo `f32` at `RATE` on its standard output.
/// Looping is `ffmpeg`'s `-stream_loop -1`, as `Capture::file` does. Unlike it there is no
/// `-re`: the helper's pipe is what paces the sound, so the decoder never runs ahead of what
/// is heard, and it stops by itself while nothing is read (a suspended sound).
pub fn decode_args(path: &Path, looping: bool) -> Vec<String> {
    let mut args: Vec<String> = ["-v", "error", "-nostdin"].map(String::from).to_vec();
    if looping {
        args.extend(["-stream_loop", "-1"].map(String::from));
    }
    args.push("-i".to_string());
    args.push(path.to_string_lossy().into_owned());
    args.extend(["-f", "f32le", "-ac"].map(String::from));
    args.push(CHANNELS.to_string());
    args.push("-ar".to_string());
    args.push(RATE.to_string());
    args.push("-".to_string());
    args
}

/// Volume is a fraction of the file's own level, 0 to 1: a wallpaper's sound never goes above it.
pub fn clamp_volume(volume: f32) -> f32 {
    if volume.is_nan() { 1.0 } else { volume.clamp(0.0, 1.0) }
}

/// The factor applied to the samples. Mute is silence, not a stop: the sound keeps its place.
pub fn gain(volume: f32, muted: bool) -> f32 {
    if muted { 0.0 } else { clamp_volume(volume) }
}

/// Multiplies raw little-endian `f32` samples in place.
pub fn apply_gain(samples: &mut [u8], gain: f32) {
    if gain == 1.0 {
        return;
    }
    for bytes in samples.as_chunks_mut::<SAMPLE_BYTES>().0 {
        *bytes = (f32::from_le_bytes(*bytes) * gain).to_le_bytes();
    }
}

/// The part of `len` bytes that is whole stereo frames.
pub fn frame_aligned_len(len: usize) -> usize {
    len - len % FRAME_BYTES
}

/// What a sound is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Samples are being written to the helper.
    Playing,
    /// The sound holds its place; nothing is written.
    Suspended,
    /// Stopped on request: the helpers are gone, the output must be opened again to play.
    Stopped,
    /// The file ended (not looping).
    Ended,
    /// The decoder or the helper failed; `Output::failure` says why.
    Failed,
}

impl State {
    /// No helper is fed any more.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Stopped | Self::Ended | Self::Failed)
    }
}

/// What is asked of a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Starts a suspended sound; a stopped, ended or failed one has to be opened again.
    Play,
    Suspend,
    Resume,
    Stop,
    Mute,
    Unmute,
    /// The file ended.
    Ended,
    Failed,
}

/// The rules of a sound's states, without any process: what `Output` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Machine {
    state: State,
    muted: bool,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    /// Nothing playing yet.
    pub fn new() -> Self {
        Self { state: State::Stopped, muted: false }
    }

    /// Playing from the start.
    pub fn playing() -> Self {
        Self { state: State::Playing, muted: false }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Heard right now: playing, and not muted.
    pub fn audible(&self) -> bool {
        self.state == State::Playing && !self.muted
    }

    /// Applies an event and gives the state afterwards. Stopping always wins, and nothing but
    /// a stop changes a stopped, ended or failed sound; mute never changes the state.
    pub fn apply(&mut self, event: Event) -> State {
        self.state = match (self.state, event) {
            (_, Event::Stop) => State::Stopped,
            (State::Playing | State::Suspended, Event::Ended) => State::Ended,
            (State::Playing | State::Suspended, Event::Failed) => State::Failed,
            (State::Playing, Event::Suspend) => State::Suspended,
            (State::Suspended, Event::Resume | Event::Play) => State::Playing,
            (state, _) => state,
        };
        match event {
            Event::Mute => self.muted = true,
            Event::Unmute => self.muted = false,
            _ => {}
        }
        self.state
    }
}

/// How a sound is played.
#[derive(Debug, Clone)]
pub struct Options {
    /// Play the file again when it ends, as a wallpaper does.
    pub looping: bool,
    pub volume: f32,
    pub muted: bool,
    /// None: what this machine has (PipeWire, else PulseAudio).
    pub backend: Option<Backend>,
}

impl Default for Options {
    fn default() -> Self {
        Self { looping: true, volume: 1.0, muted: false, backend: None }
    }
}

struct Shared {
    machine: Mutex<Machine>,
    volume: AtomicU32,
    stop: AtomicBool,
    bytes: AtomicU64,
    frames: AtomicU64,
    message: Mutex<Option<String>>,
    /// What the helpers wrote on their standard error.
    errors: Arc<Mutex<String>>,
}

impl Shared {
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    fn fail(&self, children: &Mutex<Children>, message: String) {
        // A stop in progress has already killed the helpers: that is not a failure.
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        *lock(&self.message) = Some(message);
        lock(&self.machine).apply(Event::Failed);
        lock(children).kill();
    }
}

/// The two helper processes. Killing whatever is left is its `Drop`, so no early return of
/// `Output::open` can leave a decoder or a player behind.
struct Children {
    decoder: Option<Child>,
    sink: Option<Child>,
}

impl Children {
    fn kill(&mut self) {
        for child in [self.decoder.as_mut(), self.sink.as_mut()].into_iter().flatten() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.decoder = None;
        self.sink = None;
    }

    fn pid(&self) -> Option<u32> {
        self.sink.as_ref().map(|child| child.id())
    }
}

impl Drop for Children {
    fn drop(&mut self) {
        self.kill();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps the last lines a helper wrote on its standard error, for `Output::failure`.
fn collect(errors: Option<impl Read + Send + 'static>, into: Arc<Mutex<String>>) {
    let Some(mut errors) = errors else { return };
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = errors.read_to_string(&mut text);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let tail: String = text.chars().rev().take(ERROR_CHARS).collect::<Vec<_>>().into_iter().rev().collect();
        let mut kept = lock(&into);
        if !kept.is_empty() {
            kept.push_str("; ");
        }
        kept.push_str(&tail);
    });
}

/// Moves decoded samples to the helper: `samples` is the decoder's output, `feed` the
/// helper's input.
fn feed(mut samples: impl Read, mut feed: impl Write, shared: &Shared, children: &Mutex<Children>, name: &'static str) {
    let mut buf = [0u8; CHUNK];
    let mut carry: Vec<u8> = Vec::with_capacity(FRAME_BYTES);
    while !shared.stop.load(Ordering::Relaxed) {
        let machine = *lock(&shared.machine);
        if machine.state.is_terminal() {
            break;
        }
        if machine.state != State::Playing {
            // Suspended: nothing is read, so the decoder's pipe fills up and it waits with it.
            std::thread::sleep(PARK);
            continue;
        }
        let read = match samples.read(&mut buf) {
            Ok(0) => {
                lock(&shared.machine).apply(Event::Ended);
                break;
            }
            Ok(read) => read,
            Err(e) => {
                shared.fail(children, format!("reading the sound failed: {e}"));
                break;
            }
        };
        carry.extend_from_slice(&buf[..read]);
        let whole = frame_aligned_len(carry.len());
        if whole == 0 {
            continue;
        }
        let mut chunk: Vec<u8> = carry.drain(..whole).collect();
        apply_gain(&mut chunk, gain(shared.volume(), machine.muted));
        if let Err(e) = feed.write_all(&chunk) {
            shared.fail(children, format!("{name} stopped playing: {e}"));
            break;
        }
        shared.bytes.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        shared.frames.fetch_add((whole / FRAME_BYTES) as u64, Ordering::Relaxed);
    }
    // Closing this end lets the helper finish what it was given.
    let _ = feed.flush();
}

/// The sound of a wallpaper, playing on the machine's default output.
pub struct Output {
    backend: Backend,
    source: PathBuf,
    shared: Arc<Shared>,
    children: Arc<Mutex<Children>>,
    pump: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Output {
    /// Opens the sound: `ffmpeg` decodes `source`, the backend plays it, and playing starts at
    /// once. Everything that can be checked without a sound server is: a missing file, a
    /// missing backend (`detect`, unless `options.backend` names one).
    pub fn open(source: &Path, options: Options) -> Result<Self, String> {
        if !source.is_file() {
            return Err(format!("sound file not found: {}", source.display()));
        }
        let backend = match options.backend {
            Some(backend) => backend,
            None => detect()?,
        };
        let decoder = Command::new(DECODER)
            .args(decode_args(source, options.looping))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{DECODER} not available: {e}"))?;
        let mut children = Children { decoder: Some(decoder), sink: None };
        let samples = children.decoder.as_mut().and_then(|d| d.stdout.take()).ok_or("ffmpeg: no output")?;
        let decoder_errors = children.decoder.as_mut().and_then(|d| d.stderr.take());
        let sink = backend.spawn()?;
        children.sink = Some(sink);
        let input = children.sink.as_mut().and_then(|s| s.stdin.take()).ok_or("no audio input")?;
        let sink_errors = children.sink.as_mut().and_then(|s| s.stderr.take());
        let children = Arc::new(Mutex::new(children));

        let mut machine = Machine::playing();
        if options.muted {
            machine.apply(Event::Mute);
        }
        let errors = Arc::new(Mutex::new(String::new()));
        let shared = Arc::new(Shared {
            machine: Mutex::new(machine),
            volume: AtomicU32::new(clamp_volume(options.volume).to_bits()),
            stop: AtomicBool::new(false),
            bytes: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            message: Mutex::new(None),
            errors: errors.clone(),
        });
        collect(decoder_errors, errors.clone());
        collect(sink_errors, errors);

        let pump = {
            let (shared, children) = (shared.clone(), children.clone());
            let name = backend.name();
            std::thread::Builder::new()
                .name("wallora-audio-output".to_string())
                .spawn(move || feed(samples, input, &shared, &children, name))
                .map_err(|e| format!("no thread for the sound: {e}"))?
        };
        Ok(Self { backend, source: source.to_path_buf(), shared, children, pump: Mutex::new(Some(pump)) })
    }

    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn state(&self) -> State {
        lock(&self.shared.machine).state()
    }

    pub fn is_muted(&self) -> bool {
        lock(&self.shared.machine).muted()
    }

    /// Playing and not muted.
    pub fn is_audible(&self) -> bool {
        lock(&self.shared.machine).audible()
    }

    pub fn volume(&self) -> f32 {
        self.shared.volume()
    }

    /// Clamped to 0..1 (`clamp_volume`); takes effect on the next samples.
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(clamp_volume(volume).to_bits(), Ordering::Relaxed);
    }

    /// Silence without losing the sound's place.
    pub fn set_muted(&self, muted: bool) {
        lock(&self.shared.machine).apply(if muted { Event::Mute } else { Event::Unmute });
    }

    /// Holds the sound where it is: nothing is written, and the decoder waits.
    pub fn suspend(&self) {
        lock(&self.shared.machine).apply(Event::Suspend);
    }

    pub fn resume(&self) {
        lock(&self.shared.machine).apply(Event::Resume);
    }

    /// Resumes a suspended sound. A stopped, ended or failed one has to be opened again.
    pub fn play(&self) -> Result<(), String> {
        let mut machine = lock(&self.shared.machine);
        if machine.state().is_terminal() {
            return Err(format!("the sound is {}: open it again", format!("{:?}", machine.state()).to_lowercase()));
        }
        machine.apply(Event::Play);
        Ok(())
    }

    /// Stops for good: kills both helpers and waits for the pump. Does nothing the second time.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        lock(&self.shared.machine).apply(Event::Stop);
        lock(&self.children).kill();
        if let Some(pump) = lock(&self.pump).take() {
            let _ = pump.join();
        }
    }

    /// Raw bytes written to the helper so far.
    pub fn bytes_written(&self) -> u64 {
        self.shared.bytes.load(Ordering::Relaxed)
    }

    /// Stereo frames written to the helper so far.
    pub fn frames_written(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    pub fn seconds_written(&self) -> f32 {
        self.frames_written() as f32 / RATE as f32
    }

    /// The process playing the sound, while it runs.
    pub fn pid(&self) -> Option<u32> {
        lock(&self.children).pid()
    }

    /// Why the sound failed, with what the helpers wrote, or None while it did not.
    pub fn failure(&self) -> Option<String> {
        let message = lock(&self.shared.message).clone()?;
        let errors = lock(&self.shared.errors).trim().to_string();
        Some(if errors.is_empty() { message } else { format!("{message} ({errors})") })
    }
}

impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output")
            .field("backend", &self.backend.name())
            .field("source", &self.source)
            .field("state", &self.state())
            .field("muted", &self.is_muted())
            .field("volume", &self.volume())
            .field("frames", &self.frames_written())
            .finish()
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A silent sound file, removed when the guard goes away. It is only ever played into a fake
    /// helper, so nothing reaches a sound card.
    struct SilentSound(PathBuf);

    impl SilentSound {
        fn new(name: &str, seconds: f32) -> Self {
            let path = std::env::temp_dir().join(format!("wallora-audio-{name}-{}.wav", std::process::id()));
            let mut args: Vec<String> = ["-v", "error", "-nostdin", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo"].map(String::from).to_vec();
            args.extend(["-t".to_string(), seconds.to_string()]);
            let made = Command::new(DECODER)
                .args(&args)
                .arg(&path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("ffmpeg");
            assert!(made.success(), "ffmpeg could not write {}", path.display());
            Self(path)
        }
    }

    impl Drop for SilentSound {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A helper that is not a sound server: it reads the tube, or not, and never plays.
    fn fake(program: &str, args: &[&str]) -> Backend {
        Backend::command("test", program, args.iter().copied())
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    fn samples(bytes: &[u8]) -> Vec<f32> {
        bytes.as_chunks::<SAMPLE_BYTES>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    #[test]
    fn pipewire_is_chosen_then_pulse_and_what_is_missing_is_named() {
        let all = Available { pipewire: true, pulse: true, ffmpeg: true };
        assert_eq!(all.select(), Ok(Backend::pipewire()));
        assert_eq!(Available { pipewire: false, ..all }.select(), Ok(Backend::pulse()));
        let why = Available { pipewire: false, pulse: false, ..all }.select().unwrap_err();
        assert!(why.contains("pw-cat") && why.contains("pacat") && !why.contains("ffmpeg"), "{why}");
        assert!(Available { ffmpeg: false, ..all }.select().unwrap_err().contains("ffmpeg"));
        let why = Available::default().select().unwrap_err();
        assert!(why.contains("ffmpeg") && why.contains("pw-cat"), "{why}");
    }

    #[test]
    fn the_commands_carry_the_sample_format() {
        let looping: Vec<String> = ["-v", "error", "-nostdin", "-stream_loop", "-1", "-i", "/media/song.ogg", "-f", "f32le", "-ac", "2", "-ar", "44100", "-"].map(String::from).to_vec();
        assert_eq!(decode_args(Path::new("/media/song.ogg"), true), looping);
        let once: Vec<String> = ["-v", "error", "-nostdin", "-i", "/media/song.ogg", "-f", "f32le", "-ac", "2", "-ar", "44100", "-"].map(String::from).to_vec();
        assert_eq!(decode_args(Path::new("/media/song.ogg"), false), once);

        assert_eq!(RATE, 44_100);
        let pipewire: Vec<String> = ["--playback", "--raw", "--format", "f32", "--rate", "44100", "--channels", "2", "--latency", "100ms", "-"].map(String::from).to_vec();
        assert_eq!(Backend::pipewire().args(), pipewire.as_slice());
        assert_eq!(Backend::pipewire().program(), "pw-cat");
        let pulse: Vec<String> = ["--playback", "--raw", "--format=float32le", "--channels=2", "--rate=44100", "--latency-msec=100"].map(String::from).to_vec();
        assert_eq!(Backend::pulse().args(), pulse.as_slice());
        assert_eq!(Backend::pulse().program(), "pacat");
    }

    #[test]
    fn volume_is_a_fraction_of_the_file_and_mute_is_silence() {
        assert_eq!(gain(1.0, false), 1.0);
        assert_eq!(gain(0.25, false), 0.25);
        assert_eq!(gain(7.0, false), 1.0);
        assert_eq!(gain(-1.0, false), 0.0);
        assert_eq!(gain(f32::NAN, false), 1.0);
        assert_eq!(gain(0.8, true), 0.0);

        let raw: Vec<u8> = [0.5f32, -0.25, 1.0, 0.0].iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut half = raw.clone();
        apply_gain(&mut half, 0.5);
        assert_eq!(samples(&half), [0.25, -0.125, 0.5, 0.0]);
        let mut silent = raw.clone();
        apply_gain(&mut silent, gain(0.9, true));
        assert_eq!(samples(&silent), [0.0; 4]);
        let mut same = raw.clone();
        apply_gain(&mut same, 1.0);
        assert_eq!(same, raw, "full volume leaves the samples alone");

        // Only whole stereo frames are ever moved.
        assert_eq!(frame_aligned_len(0), 0);
        assert_eq!(frame_aligned_len(7), 0);
        assert_eq!(frame_aligned_len(8), 8);
        assert_eq!(frame_aligned_len(15), 8);
        assert_eq!(frame_aligned_len(16), 16);
    }

    #[test]
    fn the_states_follow_the_events() {
        let mut stopped = Machine::new();
        assert_eq!(stopped.state(), State::Stopped);
        assert_eq!(stopped.apply(Event::Play), State::Stopped, "a stopped sound must be opened again");
        assert_eq!(stopped.apply(Event::Suspend), State::Stopped);

        let mut m = Machine::playing();
        assert!(m.audible());
        m.apply(Event::Mute);
        assert_eq!(m.state(), State::Playing, "mute does not stop the sound");
        assert!(m.muted() && !m.audible());
        m.apply(Event::Unmute);
        assert!(m.audible());
        m.apply(Event::Suspend);
        assert_eq!(m.state(), State::Suspended);
        assert!(!m.audible());
        assert_eq!(m.apply(Event::Suspend), State::Suspended, "suspending twice changes nothing");
        assert_eq!(m.apply(Event::Resume), State::Playing);
        assert_eq!(m.apply(Event::Resume), State::Playing, "resuming twice changes nothing");
        m.apply(Event::Ended);
        assert_eq!(m.state(), State::Ended);
        assert_eq!(m.apply(Event::Play), State::Ended, "an ended sound must be opened again");
        assert_eq!(m.apply(Event::Stop), State::Stopped);

        let mut failed = Machine::playing();
        failed.apply(Event::Failed);
        assert_eq!(failed.state(), State::Failed);
        assert!(failed.state().is_terminal() && State::Ended.is_terminal() && State::Stopped.is_terminal());
        assert!(!State::Playing.is_terminal() && !State::Suspended.is_terminal());

        // A stop wins over a failure that arrives late.
        let mut late = Machine::playing();
        late.apply(Event::Stop);
        late.apply(Event::Failed);
        assert_eq!(late.state(), State::Stopped);

        let mut held = Machine::playing();
        held.apply(Event::Suspend);
        held.apply(Event::Ended);
        assert_eq!(held.state(), State::Ended, "a suspended sound still ends");
    }

    #[test]
    fn detection_looks_at_the_path_and_nothing_else() {
        let found = Available::probe();
        assert_eq!(found.ffmpeg, on_path(DECODER));
        assert!(!on_path("wallora-no-such-helper"));
        if (found.pipewire || found.pulse) && found.ffmpeg {
            assert!(detect().is_ok());
        } else {
            assert!(detect().is_err());
        }
    }

    #[test]
    fn a_missing_file_or_helper_is_reported_before_anything_plays() {
        let why = Output::open(Path::new("/nonexistent/wallora/sound.ogg"), Options::default()).unwrap_err();
        assert!(why.contains("not found"), "{why}");
        let sound = SilentSound::new("nohelper", 0.1);
        let why = Output::open(&sound.0, Options { backend: Some(fake("wallora-no-such-helper", &[])), ..Default::default() }).unwrap_err();
        assert!(why.contains("wallora-no-such-helper"), "{why}");
    }

    #[test]
    fn the_tube_is_fed_until_the_sound_ends() {
        let sound = SilentSound::new("ends", 0.2);
        let out = Output::open(&sound.0, Options { looping: false, backend: Some(fake("wc", &["-c"])), ..Default::default() }).unwrap();
        wait_for("the sound to end", || out.state() == State::Ended);
        assert!(out.frames_written() > 0, "samples reached the helper");
        assert_eq!(out.bytes_written(), out.frames_written() * FRAME_BYTES as u64);
        assert!(out.failure().is_none());
    }

    #[test]
    fn a_suspended_sound_holds_and_a_loop_keeps_playing() {
        let sound = SilentSound::new("loop", 0.1);
        let out = Output::open(&sound.0, Options { backend: Some(fake("cat", &[])), ..Default::default() }).unwrap();
        wait_for("the first samples", || out.bytes_written() > 0);
        out.suspend();
        assert_eq!(out.state(), State::Suspended);
        assert!(!out.is_audible());
        // A chunk already on its way may still land: let the counter settle.
        std::thread::sleep(Duration::from_millis(100));
        let held = out.bytes_written();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(out.bytes_written(), held, "nothing is fed while suspended");
        out.resume();
        assert_eq!(out.state(), State::Playing);
        let file_frames = (0.1 * RATE as f32) as u64;
        wait_for("the loop to pass the length of the file", || out.frames_written() > 2 * file_frames);
        assert_eq!(out.state(), State::Playing);
    }

    #[test]
    fn volume_and_mute_are_readable_and_a_stopped_sound_must_be_opened_again() {
        let sound = SilentSound::new("again", 0.1);
        let out = Output::open(&sound.0, Options { backend: Some(fake("cat", &[])), ..Default::default() }).unwrap();
        out.set_volume(3.0);
        assert_eq!(out.volume(), 1.0);
        out.set_volume(0.5);
        assert_eq!(out.volume(), 0.5);
        out.set_muted(true);
        assert!(out.is_muted() && !out.is_audible());
        out.set_muted(false);
        assert!(out.is_audible());
        out.suspend();
        assert!(out.play().is_ok());
        assert_eq!(out.state(), State::Playing);
        out.stop();
        assert_eq!(out.state(), State::Stopped);
        assert!(out.play().is_err(), "the helpers are gone");
        assert!(out.failure().is_none(), "a stop is not a failure: {:?}", out.failure());
    }

    #[test]
    fn stopping_kills_the_helper() {
        let sound = SilentSound::new("stop", 0.1);
        // `sleep` never reads the tube: the pump blocks on a full pipe until the stop.
        let out = Output::open(&sound.0, Options { backend: Some(fake("sleep", &["600"])), ..Default::default() }).unwrap();
        let pid = out.pid().expect("the helper runs");
        out.stop();
        assert_eq!(out.state(), State::Stopped);
        assert!(out.pid().is_none());
        assert!(out.failure().is_none(), "a stop is not a failure: {:?}", out.failure());
        assert!(std::fs::metadata(format!("/proc/{pid}")).is_err(), "helper {pid} is still running");
    }

    #[test]
    fn dropping_kills_the_helper() {
        let sound = SilentSound::new("drop", 0.1);
        let pid = {
            let out = Output::open(&sound.0, Options { backend: Some(fake("sleep", &["600"])), ..Default::default() }).unwrap();
            out.pid().expect("the helper runs")
        };
        assert!(std::fs::metadata(format!("/proc/{pid}")).is_err(), "helper {pid} is still running");
    }

    #[test]
    fn a_helper_that_dies_fails_the_sound_with_its_reason() {
        let sound = SilentSound::new("dies", 1.0);
        let out = Output::open(&sound.0, Options { backend: Some(fake("sh", &["-c", "exit 3"])), ..Default::default() }).unwrap();
        wait_for("the failure", || out.state() == State::Failed);
        let why = out.failure().expect("a reason");
        assert!(why.contains("test stopped playing"), "{why}");
        assert!(out.pid().is_none(), "the helpers are gone");
        assert!(!out.is_audible());
    }
}
