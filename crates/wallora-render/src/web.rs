//! Render a local Web project in a private display and network namespace.
//! Only the Web project opener can create a Page. Scene textures cannot start a browser.
use crate::layers::Image;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

pub const SIZE: (u32, u32) = (1280, 720);
pub const TEXTURE: &str = "\0wallora-web";

pub struct Page {
    root: PathBuf,
    file: String,
    initial: Mutex<Option<(Stream, Image)>>,
}

impl Page {
    pub fn open(dir: &Path, file: &str) -> io::Result<Self> {
        let root = dir.canonicalize()?;
        let valid = wallora_formats::paths::safe_join(&root, file).is_some_and(|p| {
            p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm")
            })
        });
        if !valid || root.parent().is_none() {
            return Err(io::Error::other("expected a local HTML file inside the Web wallpaper"));
        }
        // Fail before replacing the current wallpaper if the isolated renderer cannot start.
        let first = Stream::start(&root, file)?;
        Ok(Self { root, file: file.into(), initial: Mutex::new(Some(first)) })
    }

    pub fn stream(&self) -> io::Result<(Stream, Image)> {
        if let Some(first) = self.initial.lock().unwrap().take() {
            return Ok(first);
        }
        Stream::start(&self.root, &self.file)
    }
}

pub struct Stream {
    child: Child,
    frames: mpsc::Receiver<Image>,
}

impl Stream {
    fn start(dir: &Path, file: &str) -> io::Result<(Self, Image)> {
        let (w, h) = SIZE;
        // No fallback outside Bubblewrap. No user bus, cookies, audio or host display.
        let mut child = Command::new("bwrap")
            .env_clear().env("PATH", "/usr/bin:/bin")
            .args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
                "--setenv", "PATH", "/usr/bin", "--setenv", "HOME", "/tmp",
                "--setenv", "GDK_BACKEND", "x11", "--setenv", "WEBKIT_DISABLE_DMABUF_RENDERER", "1",
                "--setenv", "NO_AT_BRIDGE", "1", "--ro-bind", "/usr", "/usr",
                "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64", "--symlink", "usr/bin", "/bin",
                "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/run", "--dir", "/etc",
                "--ro-bind", "/etc/fonts", "/etc/fonts", "--chdir", "/tmp", "--ro-bind"])
            .arg(dir).args(["/project", "/usr/bin/xvfb-run", "-a", "-s", &format!("-screen 0 {w}x{h}x24 -nolisten tcp"),
                "/usr/bin/python3", "-I", "-c", include_str!("web.py"), file, &w.to_string(), &h.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
            .map_err(|e| io::Error::other(format!("Web wallpaper requires Bubblewrap: {e}")))?;
        let mut output = child.stdout.take().unwrap();
        let (send, frames) = mpsc::sync_channel(1);
        let mut stream = Self { child, frames };
        std::thread::Builder::new().name("web-frames".into()).spawn(move || {
            loop {
                let mut rgba = vec![0; (w * h * 4) as usize];
                if output.read_exact(&mut rgba).is_err() { break; }
                // Little-endian Cairo ARGB32, with an opaque WebView background.
                for pixel in rgba.as_chunks_mut::<4>().0 { pixel.swap(0, 2); }
                let image = Image { width: w, height: h, rgba, uv: [0., 0., 1., 1.], frames: Vec::new(), format: 0, clamp: true };
                if send.send(image).is_err() { break; }
            }
        })?;
        let first = stream.frames.recv_timeout(Duration::from_secs(7))
            .map_err(|_| io::Error::other("no Web frame: check Bubblewrap, Xvfb, Python GI, Cairo and WebKitGTK 4.1"))?;
        stream.request();
        Ok((stream, first))
    }

    fn request(&mut self) {
        // At most one frame in flight, even when playback is paused.
        if let Some(input) = &mut self.child.stdin { let _ = input.write_all(&[1]); }
    }

    pub fn next(&mut self) -> Option<Image> {
        let image = self.frames.try_recv().ok()?;
        self.request();
        Some(image)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
