//! Writing a file in one step: the bytes land in a temporary file of their own, then that
//! file is renamed over the target. A file cut short by a crash is read as no file at all, and
//! a link left where the temporary file goes is never written through.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The counter in the temporary files' names.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Writes `path` in one step: the bytes go to a temporary file created exclusively (which
/// never follows a link and never truncates) and renamed over the target (which replaces a
/// link instead of writing through it). The file is created for the user only: some of them
/// hold the Steam account name.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "the file has no name"))?;
    std::fs::create_dir_all(parent)?;
    let mut taken = None;
    for _ in 0..256 {
        let temporary = temporary_name(path, name, SEQUENCE.fetch_add(1, Ordering::Relaxed));
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary) {
            Ok(file) => {
                taken = Some((temporary, file));
                break;
            }
            // The name is taken (a link left there by someone else): the next one is used.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    // The names are tried a few times only: a folder where every name is taken is not written to.
    let (temporary, mut file) = taken.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free temporary name"))?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    // rename replaces a link at `path` instead of writing through it.
    let done = written.and_then(|_| std::fs::rename(&temporary, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&temporary);
    } else if let Ok(folder) = std::fs::File::open(parent) {
        // The rename is made durable too: without this the folder could still name the old
        // file after a crash.
        let _ = folder.sync_all();
    }
    done
}

/// The name of the temporary file a write takes first: it holds the process and a counter, so
/// that the name is not predictable and a link left there is never written through.
fn temporary_name(path: &Path, name: &std::ffi::OsStr, sequence: u64) -> PathBuf {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut temporary = std::ffi::OsString::from(".");
    temporary.push(name);
    temporary.push(format!(".{}-{sequence}.tmp", std::process::id()));
    parent.join(temporary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wallora-atomic-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_is_written_in_one_step_and_for_the_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("step");
        let path = dir.join("config.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        write_atomic(&path, b"{\"a\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
        // Some of these files hold the Steam account name: nobody else needs to read them.
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        // Overwriting keeps one file, and leaves no temporary behind.
        write_atomic(&path, b"{}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.iter().filter(|n| n.ends_with(".tmp")).count(), 0, "{names:?}");
        // A link where the file is must not be written through.
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "the file a link pointed at is untouched");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_left_where_the_temporary_file_goes_is_not_written_through() {
        // The temporary file's name is not predictable: whatever name it takes, a link left
        // there is left alone.
        let dir = scratch("link");
        let path = dir.join("bugs.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        let name = path.file_name().unwrap();
        // From the counter as it is now: the names this write will try first (other tests
        // running at the same time move it a little, the links cover far more than that).
        let next = SEQUENCE.load(Ordering::Relaxed);
        for sequence in next..next + 64 {
            std::os::unix::fs::symlink(&victim, temporary_name(&path, name, sequence)).unwrap();
        }
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "the file a link pointed at is untouched");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        // The taken names were really met and stepped over.
        assert!(SEQUENCE.load(Ordering::Relaxed) > next + 1, "the write did not meet the links");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
