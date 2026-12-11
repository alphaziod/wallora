//! Session-independent child processes for desktops without a systemd user manager.
//! A PID alone can be reused. Check our launch token and signal through a pinned pidfd.
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wallora_desktop::marker::Marker;

pub(super) fn record(unit: &str) -> PathBuf {
    super::cache_base().join("wallora").join(format!("{unit}.pid"))
}

pub(super) fn pid(unit: &str) -> Option<u32> {
    let saved = fs::read_to_string(record(unit)).ok()?;
    let (number, token) = saved.split_once(' ')?;
    let pid = number.parse::<u32>().ok().filter(|&p| p > 1 && p <= i32::MAX as u32)?;
    let expected = format!("WALLORA_DETACHED={token}");
    let env = fs::read(format!("/proc/{pid}/environ")).ok()?;
    env.split(|&b| b == 0).any(|s| s == expected.as_bytes()).then_some(pid)
}

pub(crate) fn spawn(unit: &str, command: &mut Command, log: &Path) -> Result<(), String> {
    let mut run = || -> std::io::Result<()> {
        let marker = Marker::new();
        let file = fs::OpenOptions::new().create(true).append(true).open(log)?;
        command.env("WALLORA_DETACHED", marker.token()).stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file);
        // SAFETY: setsid is async-signal-safe and the child has no other pre-exec work.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let mut child = command.spawn()?;
        let saved = format!("{} {}", child.id(), marker.token());
        if let Err(e) = crate::atomic::write_atomic(&record(unit), saved.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        // The app may stay open through many switches. Reap children while it lives.
        std::thread::spawn(move || { let _ = child.wait(); });
        Ok(())
    };
    run().map_err(|e| e.to_string())
}

pub(super) fn stop(unit: &str) -> std::io::Result<()> {
    let Some(id) = pid(unit) else { return Ok(()) };
    // SAFETY: this syscall returns a fresh descriptor or -1. No pointers are passed.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, id as libc::pid_t, 0) };
    if fd < 0 {
        let error = std::io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error) };
    }
    // SAFETY: ownership of the returned descriptor is transferred exactly once.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    if pid(unit) != Some(id) {
        return Ok(());
    }
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        // SAFETY: a live pidfd and a null siginfo request a normal signal to this process only.
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        for _ in 0..50 {
            if pid(unit) != Some(id) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Err(std::io::ErrorKind::TimedOut.into())
}
