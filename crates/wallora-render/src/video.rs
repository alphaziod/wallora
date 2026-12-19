//! Video frames through the `ffmpeg` / `ffprobe` programs (no linking: any build of ffmpeg works and
//! hardware decoding comes for free later). Videos loop: a time past the end wraps around.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};

/// Highest frame rate decoded for a streamed video (what the players can show).
const MAX_FPS: f64 = 60.0;

/// A video file on disk; bytes held in memory (e.g. inside a package) are written to the cache once.
pub struct Video {
    path: PathBuf,
    duration: Option<f64>,
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("wallora").join("videos")
}

/// FNV-1a, enough to name cached copies.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

impl Video {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let duration = probe_duration(&path);
        Self { path, duration }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let dir = cache_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{:016x}.mp4", hash(bytes)));
        if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(bytes.len()) {
            let tmp = path.with_extension("part");
            std::fs::File::create(&tmp).and_then(|mut f| f.write_all(bytes)).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        }
        Ok(Self::open(path))
    }

    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// RGBA frame shown at `time` seconds (looping).
    pub fn frame_at(&self, time: f64) -> Result<(u32, u32, Vec<u8>), String> {
        let t = match self.duration {
            Some(d) if d > 0.0 => time.rem_euclid(d),
            _ => time.max(0.0),
        };
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", &format!("{t:.3}"), "-i"])
            .arg(&self.path)
            .args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("ffmpeg not available: {e}"))?;
        if !out.status.success() || out.stdout.is_empty() {
            return Err(format!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("no frame")));
        }
        let img = image::load_from_memory(&out.stdout).map_err(|e| e.to_string())?.to_rgba8();
        Ok((img.width(), img.height(), img.into_raw()))
    }
}

fn probe_duration(path: &Path) -> Option<f64> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(path)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Whether H.264 is better watched as a VP9 copy, from ffmpeg's own lists. Some distributions
/// (openSUSE, Fedora) leave out its H.264 decoder for patent reasons: what is left is
/// libopenh264, which never uses the graphics card and is slower than real time in 4K
/// (GTX 1070, 2026-12-19: 17 s of processor for 10 s of video). They all keep VP9.
fn wants_vp9(decoders: &str, encoders: &str) -> bool {
    let has = |list: &str, name: &str| list.lines().any(|l| l.split_whitespace().nth(1) == Some(name));
    !has(decoders, "h264") && has(decoders, "libopenh264") && has(decoders, "vp9") && has(encoders, "libvpx-vp9")
}

fn h264_is_slow() -> bool {
    static SLOW: OnceLock<bool> = OnceLock::new();
    *SLOW.get_or_init(|| {
        let list = |what| Command::new("ffmpeg").args(["-v", "error", "-nostdin", what]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        wants_vp9(&list("-decoders"), &list("-encoders"))
    })
}

/// The picture size the screens need from a `video`: it still covers each of them, never larger
/// than it is. None: its own size (no screen known, or one as large as the video).
fn fit(video: (u32, u32), screens: &[(u32, u32)]) -> Option<(u32, u32)> {
    let (w, h) = (video.0.max(1) as f64, video.1.max(1) as f64);
    let scale = screens.iter().map(|s| (s.0 as f64 / w).max(s.1 as f64 / h)).fold(0.0, f64::max);
    let even = |x: f64| ((x / 2.0).ceil() as u32 * 2).max(2);
    (scale > 0.0 && scale < 1.0).then(|| (even(w * scale), even(h * scale))).filter(|s| s.0 < video.0 && s.1 < video.1)
}

/// Where the VP9 copy of `path` is kept: another name as soon as the file changes.
fn vp9_path(path: &Path, size: Option<(u32, u32)>) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    let size = size.map(|(w, h)| format!("|{w}x{h}")).unwrap_or_default();
    let key = format!("{}|{}|{}.{}{size}", path.display(), m.len(), m.mtime(), m.mtime_nsec());
    Some(cache_dir().join(format!("{:016x}-vp9.mp4", hash(key.as_bytes()))))
}

/// Copies `path` to `copy` in VP9, in the background: lowest priority, half the processor.
/// One copy at a time, whatever the number of players; a copy cut short leaves no `copy`.
/// The receiver is disconnected when the copy could not be made.
fn convert(path: PathBuf, copy: PathBuf, size: Option<(u32, u32)>) -> mpsc::Receiver<PathBuf> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || match convert_now(&path, &copy, size) {
        Ok(()) => {
            println!("video copied to VP9: lighter to play from now on");
            let _ = tx.send(copy);
        }
        Err(e) => eprintln!("video not copied to VP9: {e}"),
    });
    rx
}

fn convert_now(path: &Path, copy: &Path, size: Option<(u32, u32)>) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let text = |e: std::io::Error| e.to_string();
    let dir = copy.parent().ok_or("no cache folder")?;
    std::fs::create_dir_all(dir).map_err(text)?;
    // Let go when the process ends, however it ends.
    let lock = std::fs::File::create(dir.join("vp9.lock")).map_err(text)?;
    lock.lock().map_err(text)?;
    if copy.is_file() {
        return Ok(());
    }
    // One name for all: what a killed copy left is written over by the next one.
    let part = dir.join("vp9.part");
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)).min(16).to_string();
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(path)
        .args(size.map(|(w, h)| ["-vf".to_string(), format!("scale={w}:{h}")]).into_iter().flatten())
        .args(["-map", "0:v:0", "-c:v", "libvpx-vp9", "-crf", "24", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "7"])
        .args(["-row-mt", "1", "-tile-columns", "2", "-g", "120", "-threads", &threads, "-f", "mp4"])
        .arg(&part).stdout(Stdio::null());
    // SAFETY: both calls are async-signal-safe. The copy ends with the player that started it.
    unsafe {
        ffmpeg.pre_exec(|| {
            libc::nice(19);
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let out = ffmpeg.output().map_err(text)?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("ffmpeg failed").to_string());
    }
    std::fs::rename(&part, copy).map_err(text)
}

/// What the screens show while a video wallpaper is converted: its first picture, darkened, and
/// a few words in French and in English. It does not move: the player draws it once.
fn notice(path: &Path, size: (u32, u32), screens: &[(u32, u32)]) -> Vec<u8> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"]).arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stderr(Stdio::null())
        .output();
    let mut rgba = out.map(|o| o.stdout).unwrap_or_default();
    rgba.resize(w * h * 4, 0);
    for p in rgba.as_chunks_mut::<4>().0 {
        *p = [p[0] / 4, p[1] / 4, p[2] / 4, 255];
    }
    // The part every screen shows (a vertical one shows a strip of the video): the words fit in it.
    let (mut seen_w, mut seen_h) = (w as f32, h as f32);
    for s in screens.iter().filter(|s| s.0 > 0 && s.1 > 0) {
        let cover = (s.0 as f32 / w as f32).max(s.1 as f32 / h as f32);
        (seen_w, seen_h) = (seen_w.min(s.0 as f32 / cover), seen_h.min(s.1 as f32 / cover));
    }
    let Some(font) = crate::text::load_font(None, "systemfont_sans-serif") else { return rgba };
    let (tw, th, text) = crate::text::render(&font, &crate::text::Layout {
        text: NOTICE,
        points: seen_w.min(seen_h) / 24.0 / crate::text::PIXELS_PER_POINT,
        size: [0.0, 0.0],
        padding: 0.0,
        halign: crate::text::Align::Center,
        valign: crate::text::Align::Center,
        shadow: None,
        fit: true,
        max_width: Some(seen_w * 0.85),
        max_rows: None,
        ellipsis: false,
    });
    let (tw, th) = (tw as usize, th as usize);
    let (left, top) = (w as i64 / 2 - tw as i64 / 2, h as i64 / 2 - th as i64 / 2);
    for (i, t) in text.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (left + (i % tw) as i64, top + (i / tw) as i64);
        if (0..w as i64).contains(&x) && (0..h as i64).contains(&y) {
            let at = (y as usize * w + x as usize) * 4;
            for c in &mut rgba[at..at + 3] {
                *c += ((255 - *c) as u32 * t[3] as u32 / 255) as u8;
            }
        }
    }
    rgba
}

const NOTICE: &str = "Conversion du fond en cours…\nIl s'affichera tout seul dès qu'il sera prêt.\n\nConverting the wallpaper…\nIt will appear by itself when it is ready.";

/// A video decoded continuously by one `ffmpeg` process (looping), for live playback.
pub struct Stream {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: f64,
    /// The video's own pixel format, when ffprobe gave one.
    pix_fmt: Option<String>,
    /// `Image::format` of the frames handed out: a `yuv::YUV_*` code when the graphics card
    /// converts them (planar 4:2:0 as ffmpeg decodes it), 0 for RGBA converted by ffmpeg.
    format: u32,
    frames: Option<mpsc::Receiver<Vec<u8>>>,
    child: Option<std::process::Child>,
    /// Index of the last frame handed out.
    shown: Option<u64>,
    /// The index `shown` counts from: not 0 once the VP9 copy took over.
    base: u64,
    /// The VP9 copy to make when this video plays, then the one being made.
    copy: Option<PathBuf>,
    copying: Option<mpsc::Receiver<PathBuf>>,
    /// The size of that copy, when the screens need less than the video's own.
    copy_size: Option<(u32, u32)>,
    /// A video wallpaper whose copy is not ready: a still notice is shown (these are the
    /// screens it is written for), and the original is not decoded for nothing.
    waiting: Option<Vec<(u32, u32)>>,
}

/// A pixel format name as ffmpeg writes them (`yuv420p`, `yuv420p10le`, `nv12`…).
fn is_pix_fmt(name: &str) -> bool {
    !name.is_empty() && name.len() < 32 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// ffmpeg's arguments before and after the input, to decode a video whose pixel format is
/// `pix_fmt`. With it, the graphics card decodes (`-hwaccel auto`: VA-API, Vulkan…, and the
/// processor when none works): a 4K H.264 video took two cores, 1.3 with it. The decoded picture
/// is the same (decoding is exact), but the card hands it over in its own layout (`nv12`), and
/// converting that to RGBA rounds the colours differently: it is first put back in the video's own
/// format, so the frames are the very ones the processor gives (checked frame by frame).
/// Without a known format, the processor decodes, as before.
fn decode_args(pix_fmt: Option<&str>) -> (Vec<String>, Vec<String>) {
    match pix_fmt {
        Some(f) if is_pix_fmt(f) => (vec!["-hwaccel".into(), "auto".into()], vec!["-vf".into(), format!("format={f}")]),
        _ => (Vec::new(), Vec::new()),
    }
}

impl Stream {
    /// A video held in memory (a scene's texture). `light`: its VP9 copy is played, once made.
    pub fn from_bytes(bytes: &[u8], light: bool) -> Result<Self, String> {
        let v = Video::from_bytes(bytes)?;
        if light { Self::lighter(v.path, None) } else { Self::open(v.path) }
    }

    /// The video as it is.
    pub fn open(path: PathBuf) -> Result<Self, String> {
        Self::probe(path).map(|(stream, _)| stream)
    }

    /// A video wallpaper for these screens: where ffmpeg is slow with it, its VP9 copy at the
    /// size they need, after a still notice the first time.
    pub fn for_screens(path: PathBuf, screens: &[(u32, u32)]) -> Result<Self, String> {
        Self::lighter(path, Some(screens))
    }

    fn lighter(path: PathBuf, screens: Option<&[(u32, u32)]>) -> Result<Self, String> {
        let (mut stream, codec) = Self::probe(path)?;
        if codec == "h264" && h264_is_slow() {
            stream.copy_size = screens.and_then(|s| fit(stream.size(), s));
            stream.copy = vp9_path(&stream.path, stream.copy_size);
            stream.waiting = screens.filter(|_| stream.copy.is_some()).map(<[_]>::to_vec);
            if let Some(copy) = stream.copy.as_ref().filter(|c| c.is_file())
                && let Ok((light, _)) = Self::probe(copy.clone())
            {
                return Ok(light);
            }
        }
        Ok(stream)
    }

    fn probe(path: PathBuf) -> Result<(Self, String), String> {
        let out = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_name,width,height,avg_frame_rate,pix_fmt,color_space,color_range", "-of", "default=noprint_wrappers=1"])
            .arg(&path)
            .output()
            .map_err(|e| format!("ffprobe not available: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        // `key=value` lines: ffprobe writes the fields in its own order, not the one asked.
        let field = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='));
        let (width, height) = (field("width").and_then(|x| x.parse().ok()).ok_or("no video stream")?, field("height").and_then(|x| x.parse().ok()).ok_or("no video stream")?);
        let pix_fmt = field("pix_fmt").filter(|f| is_pix_fmt(f)).map(str::to_string);
        // `WALLORA_VIDEO_RGBA=1`: ffmpeg converts every frame, as before (to compare).
        let cpu = std::env::var_os("WALLORA_VIDEO_RGBA").is_some_and(|v| v == "1");
        let format = match &pix_fmt {
            // Odd sizes are rare, and ffmpeg interpolates their colour samples differently.
            Some(f) if !cpu && width % 2 == 0 && height % 2 == 0 => crate::yuv::code(f, field("color_space"), field("color_range")).unwrap_or(0),
            _ => 0,
        };
        let fps = field("avg_frame_rate")
            .and_then(|r| {
                let (a, b) = r.split_once('/')?;
                Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?.max(1.0))
            })
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or(30.0)
            // The players show at most 60 frames a second: decoding more (3843147764 is a
            // 3000×1800 video at 120 fps) only fills the pipe.
            .min(MAX_FPS);
        let codec = field("codec_name").unwrap_or_default().to_string();
        Ok((Self { path, width, height, fps, pix_fmt, format, frames: None, child: None, shown: None, base: 0, copy: None, copying: None, copy_size: None, waiting: None }, codec))
    }

    /// Picture size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn start(&mut self) {
        self.stop();
        if let Some(copy) = self.copy.take() {
            println!("{}", wallora_desktop::failure::CONVERTING);
            self.copying = Some(convert(self.path.clone(), copy, None));
        }
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin"])
            .args(decode_args(self.pix_fmt.as_deref()).0)
            .args(["-stream_loop", "-1", "-i"])
            .arg(&self.path)
            .args(decode_args(self.pix_fmt.as_deref()).1)
            .args(["-r", &format!("{}", self.fps), "-f", "rawvideo", "-pix_fmt", self.out_pix_fmt(), "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let size = if crate::yuv::is_yuv(self.format) { crate::yuv::frame_bytes(self.width, self.height) } else { self.width as usize * self.height as usize * 4 };
        let (tx, rx) = std::sync::mpsc::sync_channel(3);
        std::thread::spawn(move || {
            use std::io::Read;
            loop {
                let mut buf = vec![0u8; size];
                if out.read_exact(&mut buf).is_err() || tx.send(buf).is_err() {
                    break;
                }
            }
        });
        self.frames = Some(rx);
        self.child = Some(child);
        self.shown = None;
    }

    fn stop(&mut self) {
        self.frames = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// The layout ffmpeg writes: the video's own planar YUV when the card converts it.
    fn out_pix_fmt(&self) -> &str {
        match &self.pix_fmt {
            Some(f) if crate::yuv::is_yuv(self.format) => f,
            _ => "rgba",
        }
    }

    /// Goes on with the VP9 copy once it is made, from the video's start.
    fn take_copy(&mut self, time: f64) {
        let Some(copy) = self.copying.as_ref().and_then(|c| c.try_recv().ok()) else { return };
        self.copying = None;
        // Another layout would change the texture under the scene: the next start takes it.
        if let Ok((light, _)) = Self::probe(copy)
            && (light.width, light.height, light.format) == (self.width, self.height, self.format)
        {
            *self = light;
            self.base = (time.max(0.0) * self.fps).floor() as u64;
        }
    }

    /// Whether the notice is on screen instead of the video.
    pub fn converting(&self) -> bool {
        self.waiting.is_some()
    }

    /// While the copy is made: the notice, once. Then the copy plays from its start, or the
    /// original when the copy could not be made.
    fn wait(&mut self, time: f64) -> Option<(u32, u32, Vec<u8>, u32)> {
        if let Some(copy) = self.copy.take() {
            println!("{}", wallora_desktop::failure::CONVERTING);
            let (w, h) = self.copy_size.unwrap_or((self.width, self.height));
            let picture = notice(&self.path, (w, h), self.waiting.as_deref().unwrap_or_default());
            self.copying = Some(convert(self.path.clone(), copy, self.copy_size));
            return Some((w, h, picture, 0));
        }
        let made = match self.copying.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Err(mpsc::TryRecvError::Empty)) => return None,
            Some(Ok(copy)) => Self::probe(copy).ok(),
            _ => None,
        };
        self.waiting = None;
        self.copying = None;
        if let Some((light, _)) = made {
            // Version 0.23a made its copies at the video's own size.
            if self.copy_size.is_some() && let Some(old) = vp9_path(&self.path, None) {
                let _ = std::fs::remove_file(old);
            }
            *self = light;
        }
        self.base = (time.max(0.0) * self.fps).floor() as u64;
        None
    }

    /// The frame for `time` seconds if it differs from the last one returned. Never waits for the
    /// decoder: when it is behind, the newest frame ready is shown (or none yet), so a video
    /// slower to decode than real time slows itself, not the whole scene.
    /// The last value is the frame's `Image::format`.
    pub fn frame_at(&mut self, time: f64) -> Option<(u32, u32, Vec<u8>, u32)> {
        if self.waiting.is_some() {
            return self.wait(time);
        }
        self.take_copy(time);
        let mut want = (time.max(0.0) * self.fps).floor() as u64;
        if want < self.base {
            self.base = 0;
            self.frames = None;
        }
        want -= self.base;
        if self.frames.is_none() || self.shown.is_some_and(|s| want < s) {
            self.start();
        }
        let rx = self.frames.as_ref()?;
        let mut latest = None;
        let mut next = self.shown.map_or(0, |s| s + 1);
        // Frames between the last one shown and the wanted one are read and dropped.
        while next <= want {
            match rx.try_recv() {
                Ok(f) => latest = Some(f),
                Err(_) => break,
            }
            self.shown = Some(next);
            next += 1;
        }
        latest.map(|data| (self.width, self.height, data, self.format))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_ffmpeg_without_its_h264_decoder_wants_a_copy() {
        let suse = " V..... libopenh264          OpenH264 (codec h264)\n VFS..D vp9                  Google VP9\n";
        let full = format!("{suse} VFS..D h264                 H.264 / AVC\n");
        let encoders = " V....D libvpx-vp9           libvpx VP9 (codec vp9)\n";
        assert!(wants_vp9(suse, encoders));
        assert!(!wants_vp9(&full, encoders));
        assert!(!wants_vp9(suse, ""), "nothing to make the copy with");
        assert!(!wants_vp9("", encoders), "no ffmpeg at all");
    }

    #[test]
    fn the_copy_covers_every_screen_and_is_never_larger_than_the_video() {
        let uhd = (3840, 2160);
        assert_eq!(fit(uhd, &[(1920, 1080), (1920, 1080)]), Some((1920, 1080)));
        assert_eq!(fit(uhd, &[(1920, 1080), (2560, 1440)]), Some((2560, 1440)), "the largest screen");
        assert_eq!(fit(uhd, &[(1080, 1920)]), Some((3414, 1920)), "a vertical screen is covered in height");
        assert_eq!(fit(uhd, &[uhd]), None);
        assert_eq!(fit((1280, 720), &[(1920, 1080)]), None);
        assert_eq!(fit(uhd, &[]), None, "no screen known");
    }

    #[test]
    fn the_card_decodes_only_with_the_video_s_own_format_given_back() {
        let (before, after) = decode_args(Some("yuv420p"));
        assert_eq!(before, ["-hwaccel", "auto"]);
        assert_eq!(after, ["-vf", "format=yuv420p"]);
        assert_eq!(decode_args(None), (Vec::<String>::new(), Vec::<String>::new()));
        // A name that is not a pixel format is never put into a filter.
        assert_eq!(decode_args(Some("yuv420p,scale=1:1")), (Vec::<String>::new(), Vec::<String>::new()));
        assert!(is_pix_fmt("yuv420p10le") && !is_pix_fmt("") && !is_pix_fmt("NV12"));
    }
}
