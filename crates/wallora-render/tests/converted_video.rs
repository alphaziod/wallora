//! A video wallpaper where ffmpeg has no H.264 decoder: a notice first, then the VP9 copy made
//! for the screens. ffmpeg is the real one behind a script that gives openSUSE's codec lists.
//! One test: it changes the process's environment.

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};
use wallora_render::video::Stream;

const SHIM: &str = r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    -decoders) echo " V..... libopenh264 x"; echo " VFS..D vp9 x"; exit 0;;
    -encoders) echo " V....D libvpx-vp9 x"; exit 0;;
    libvpx-vp9) [ -e "$(dirname "$0")/fail" ] && { echo "no room" >&2; exit 1; };;
  esac
done
PATH="${PATH#*:}" exec ffmpeg "$@"
"#;

/// Plays until the notice is gone and a frame of the video is there.
fn after_the_notice(stream: &mut Stream) -> (u32, u32, Vec<u8>, u32) {
    let start = Instant::now();
    loop {
        let frame = stream.frame_at(5.0 + start.elapsed().as_secs_f64());
        if !stream.converting() && let Some(frame) = frame {
            return frame;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the video never came");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_notice_is_shown_then_a_copy_at_the_size_of_the_screens() {
    let base = std::env::temp_dir().join(format!("wallora-converted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("bin")).unwrap();
    let clip = base.join("clip.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=10:duration=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&clip)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        eprintln!("ffmpeg with libx264 missing, skipped");
        return;
    }
    let shim = base.join("bin/ffmpeg");
    std::fs::write(&shim, SHIM).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: the only test of this process, before any thread reads the environment.
    unsafe {
        std::env::set_var("PATH", format!("{}:{}", base.join("bin").display(), std::env::var("PATH").unwrap()));
        std::env::set_var("XDG_CACHE_HOME", base.join("cache"));
    }
    let screens = [(320, 180), (320, 180)];

    // The copy cannot be made: the original plays after the notice.
    std::fs::write(base.join("bin/fail"), "").unwrap();
    let mut stream = Stream::for_screens(clip.clone(), &screens).unwrap();
    assert!(stream.frame_at(0.0).is_some() && stream.converting());
    let (w, h, ..) = after_the_notice(&mut stream);
    assert_eq!((w, h), (640, 360), "the original");
    std::fs::remove_file(base.join("bin/fail")).unwrap();

    let mut stream = Stream::for_screens(clip.clone(), &screens).unwrap();
    assert_eq!(stream.size(), (640, 360), "the scene keeps the video's size");
    let (w, h, notice, format) = stream.frame_at(0.0).expect("the notice at once");
    assert_eq!((w, h, notice.len(), format), (320, 180, 320 * 180 * 4, 0));
    let brightest = |p: &[u8]| p.as_chunks::<4>().0.iter().map(|p| p[0]).max().unwrap();
    assert!(brightest(&notice[..320 * 4 * 10]) <= 64, "the picture is darkened");
    assert!(brightest(&notice) > 200, "the words are written on it");
    let (w, h, ..) = after_the_notice(&mut stream);
    assert_eq!((w, h), (320, 180), "the copy, at the size of the screens");
    drop(stream);

    let mut again = Stream::for_screens(clip.clone(), &screens).unwrap();
    assert!(!again.converting(), "the copy is used at once");
    assert_eq!(again.size(), (320, 180));
    assert!(again.frame_at(0.0).is_none_or(|f| f.0 == 320));

    assert_eq!(Stream::open(clip).unwrap().size(), (640, 360), "switched off: the video as it is");
    let _ = std::fs::remove_dir_all(&base);
}
