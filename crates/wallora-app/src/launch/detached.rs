//! Two forks: the launcher starts a session leader, which starts and reaps the player.
//! The leader survives the app and stays in charge during the delay between attempts.
use crate::i18n::{tr, trf};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wallora_desktop::marker::Marker;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn record(unit: &str) -> Option<PathBuf> {
    Some(super::lock_dir()?.join(format!("{unit}.pid")))
}

fn valid(pid: u32, token: &str) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 || token.is_empty() { return false; }
    let expected = format!("WALLORA_DETACHED={token}");
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| env.split(|&b| b == 0).any(|s| s == expected.as_bytes()))
}

// Also recognise a pre-supervisor player left behind by an earlier release.
fn running(unit: &str) -> Option<(u32, Option<u32>)> {
    let legacy = super::cache_base().join("wallora").join(format!("{unit}.pid"));
    [record(unit), Some(legacy)].into_iter().flatten().find_map(|path| {
        let saved = fs::read_to_string(path).ok()?;
        let mut fields = saved.split_whitespace();
        let player = fields.next()?.parse().ok()?;
        let token = fields.next()?;
        let owner = fields.next().map_or(Some(player), |s| s.parse().ok())?;
        valid(owner, token).then(|| (owner, valid(player, token).then_some(player)))
    })
}

pub(super) fn active(unit: &str) -> bool {
    running(unit).is_some()
}

pub(super) fn pid(unit: &str) -> Option<u32> {
    running(unit)?.1
}

pub(crate) fn spawn(unit: &str, command: &Command, log: &Path) -> Result<(), String> {
    let launch = || -> io::Result<()> {
        let marker = Marker::new();
        let file = fs::OpenOptions::new().create(true).append(true).open(log)?;
        let mut leader = Command::new(crate::update_install::own_exe()?);
        let args = std::iter::once(command.get_program()).chain(command.get_args());
        #[cfg(not(test))]
        leader.arg("--supervise").arg(unit).args(args);
        #[cfg(test)]
        leader.args(["--exact", "launch::detached::tests::supervisor_process", "--nocapture"])
            .env("WALLORA_TEST_UNIT", unit)
            .env("WALLORA_TEST_ARGS", serde_json::to_string(&args.map(|s| s.to_str().unwrap()).collect::<Vec<_>>())?);
        leader.envs(command.get_envs().filter_map(|(k, v)| Some((k, v?))))
            .env("WALLORA_DETACHED", marker.token()).stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file);
        // SAFETY: setsid is async-signal-safe. No GTK or allocation after fork.
        unsafe {
            leader.pre_exec(|| {
                if libc::setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let mut child = leader.spawn()?;
        let start = Instant::now();
        while running(unit).is_none_or(|(pid, _)| pid != child.id()) {
            if let Some(status) = child.try_wait()? {
                return Err(io::Error::other(status.to_string()));
            }
            if start.elapsed() >= Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::spawn(move || { let _ = child.wait(); });
        Ok(())
    };
    launch().map_err(|e| trf("Impossible de lancer {0} en arrière-plan ({1}).", &[unit, &e.to_string()]))
}

fn may_start(starts: &mut VecDeque<Instant>, now: Instant) -> bool {
    while starts.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(240)) {
        starts.pop_front();
    }
    if starts.len() >= 10 { return false; }
    starts.push_back(now);
    true
}

pub(crate) fn supervise(mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let unit = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let unit = unit.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if !super::UNITS.contains(&unit) && unit != "wallora-rotation" {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let token = std::env::var("WALLORA_DETACHED").map_err(|_| io::ErrorKind::InvalidInput)?;
    let path = record(unit).ok_or(io::ErrorKind::NotFound)?;
    let guard = super::open_lock(&path.with_extension("lock"))?;
    guard.try_lock()?;
    let owner = std::process::id();
    let mut command = Command::new(args.next().ok_or(io::ErrorKind::InvalidInput)?);
    command.args(args);
    // SAFETY: the handler only sets an atomic. The second child requests termination if
    // this supervisor dies abruptly and checks for a death just before prctl.
    unsafe {
        if libc::signal(libc::SIGTERM, request_stop as *const () as libc::sighandler_t) == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != owner as i32 { return Err(io::ErrorKind::Interrupted.into()); }
            Ok(())
        });
    }
    let mut starts = VecDeque::new();
    while !STOP.load(Ordering::Relaxed) {
        if !may_start(&mut starts, Instant::now()) {
            problem!("{}", tr("Trop de redémarrages en quatre minutes. Relance le fond pour réessayer."));
            break;
        }
        let mut child = command.spawn()?;
        let saved = format!("{} {token} {owner}", child.id());
        if let Err(e) = crate::atomic::write_atomic(&path, saved.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        let status = loop {
            if let Some(status) = child.try_wait()? { break status; }
            if STOP.load(Ordering::Relaxed) {
                // SAFETY: our own unreaped child cannot have its PID reused.
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM); }
                for _ in 0..30 {
                    if child.try_wait()?.is_some() { break; }
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = child.kill();
                break child.wait()?;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if STOP.load(Ordering::Relaxed) || status.success() || status.code() == Some(wallora_desktop::failure::EXIT) { break; }
        problem!("{unit}: {status}");
        let delay = if unit == "wallora-rotation" { 5 } else { 3 };
        for _ in 0..delay * 10 {
            if STOP.load(Ordering::Relaxed) { break; }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = fs::remove_file(path);
    Ok(())
}

pub(super) fn stop(unit: &str) -> io::Result<()> {
    let Some((id, _)) = running(unit) else { return Ok(()) };
    // SAFETY: this syscall returns a fresh descriptor or -1. No pointers are passed.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, id as libc::pid_t, 0) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error) };
    }
    // SAFETY: ownership of the returned descriptor is transferred exactly once.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    if running(unit).is_none_or(|(pid, _)| pid != id) { return Ok(()); }
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        // SAFETY: the descriptor pins the verified leader, including across player restarts.
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) { return Err(error); }
        }
        let mut poll = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid descriptor. Waiting for exit also waits for the slot lock to close.
        if unsafe { libc::poll(&mut poll, 1, 1500) } > 0 { return Ok(()); }
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervisor_process() {
        let Ok(unit) = std::env::var("WALLORA_TEST_UNIT") else { return };
        let args: Vec<String> = serde_json::from_str(&std::env::var("WALLORA_TEST_ARGS").unwrap()).unwrap();
        supervise(std::iter::once(unit).chain(args).map(OsString::from)).unwrap();
    }

    #[test]
    fn restart_limit_is_a_sliding_four_minute_window() {
        let start = Instant::now();
        let mut times = VecDeque::new();
        for n in 0..10 { assert!(may_start(&mut times, start + Duration::from_secs(n * 3))); }
        assert!(!may_start(&mut times, start + Duration::from_secs(239)));
        assert!(may_start(&mut times, start + Duration::from_secs(240)));
        assert!(!may_start(&mut times, start + Duration::from_secs(241)));
    }
}
