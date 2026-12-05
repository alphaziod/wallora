//! Video frames through the `ffmpeg` / `ffprobe` programs (no linking: any build of ffmpeg works and
//! hardware decoding comes for free later). Videos loop: a time past the end wraps around.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

/// A video decoded continuously by one `ffmpeg` process (looping), for live playback.
pub struct Stream {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: f64,
    frames: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    child: Option<std::process::Child>,
    /// Index of the last frame handed out.
    shown: Option<u64>,
}

impl Stream {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let v = Video::from_bytes(bytes)?;
        Self::open(v.path)
    }

    pub fn open(path: PathBuf) -> Result<Self, String> {
        let out = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,avg_frame_rate", "-of", "csv=p=0"])
            .arg(&path)
            .output()
            .map_err(|e| format!("ffprobe not available: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let f: Vec<&str> = text.trim().split(',').collect();
        let (width, height) = (f.first().and_then(|x| x.parse().ok()).ok_or("no video stream")?, f.get(1).and_then(|x| x.parse().ok()).ok_or("no video stream")?);
        let fps = f
            .get(2)
            .and_then(|r| {
                let (a, b) = r.split_once('/')?;
                Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?.max(1.0))
            })
            .filter(|x| x.is_finite() && *x > 0.0)
            .unwrap_or(30.0)
            // The players show at most 60 frames a second: decoding more (3843147764 is a
            // 3000×1800 video at 120 fps) only fills the pipe.
            .min(MAX_FPS);
        Ok(Self { path, width, height, fps, frames: None, child: None, shown: None })
    }

    /// Picture size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn start(&mut self) {
        self.stop();
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-stream_loop", "-1", "-i"])
            .arg(&self.path)
            .args(["-r", &format!("{}", self.fps), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let size = self.width as usize * self.height as usize * 4;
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

    /// The frame for `time` seconds if it differs from the last one returned. Never waits for the
    /// decoder: when it is behind, the newest frame ready is shown (or none yet), so a video
    /// slower to decode than real time slows itself, not the whole scene.
    pub fn frame_at(&mut self, time: f64) -> Option<(u32, u32, Vec<u8>)> {
        let want = (time.max(0.0) * self.fps).floor() as u64;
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
        latest.map(|rgba| (self.width, self.height, rgba))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}
