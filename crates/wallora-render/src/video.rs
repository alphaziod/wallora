//! Video frames through the `ffmpeg` / `ffprobe` programs (no linking: any build of ffmpeg works and
//! hardware decoding comes for free later). Videos loop: a time past the end wraps around.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
