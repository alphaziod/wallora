//! Updates from Wallora's GitHub releases.
//!
//! The releases are read from GitHub's public API (no account, nothing about the user sent).
//! When one is newer than this version and carries the AppImage, it can be downloaded next to
//! the AppImage that runs, checked (its size, and its SHA-256 when GitHub gives one), then put
//! in its place in one rename. The version replaced is kept beside it (`….previous`): one click
//! goes back to it. Only an AppImage updates itself; elsewhere the release page is given.

use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// This version of Wallora, as its release is tagged (`v0.12a`).
pub const VERSION: &str = "0.12a";
/// The page where every release can be downloaded by hand.
pub const RELEASES_PAGE: &str = "https://github.com/alphaziod/wallora/releases";
/// The five latest releases: enough to find a newer one, and a small answer.
const API: &str = "https://api.github.com/repos/alphaziod/wallora/releases?per_page=5";
/// The file a release must carry.
pub const ASSET: &str = "Wallora-x86_64.AppImage";
/// The setting: look for a new version when Wallora starts.
pub const CHECK_KEY: &str = "updatecheck";
/// An AppImage bigger than this is not one of ours.
const MAX_ASSET: u64 = 512 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// A release newer than this version.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// `0.12a`.
    pub version: String,
    /// What it brings, as its author wrote it (Markdown).
    pub notes: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex, when GitHub gives it.
    pub sha256: Option<String>,
}

/// `v0.11a` → (0, 11, "a"): numbers compared as numbers, then the letters.
fn parse_version(tag: &str) -> Option<(u32, u32, String)> {
    let t = tag.trim().trim_start_matches(['v', 'V']);
    let (major, rest) = t.split_once('.')?;
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let (minor, letters) = rest.split_at(digits);
    if !letters.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((major.parse().ok()?, minor.parse().ok()?, letters.to_ascii_lowercase()))
}

/// `tag` is a later version than `current`.
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (parse_version(tag), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// The newest release in GitHub's answer that is newer than `current` and carries the
/// AppImage (drafts left out; the alphas are pre-releases, they count).
fn pick(answer: &Value, current: &str) -> Option<Release> {
    answer
        .as_array()?
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            if !is_newer(tag, current) {
                return None;
            }
            let asset = r["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(ASSET))?;
            let url = asset["browser_download_url"].as_str()?.to_owned();
            let size = asset["size"].as_u64().filter(|&s| s > 0 && s <= MAX_ASSET)?;
            let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_ascii_lowercase);
            let version = tag.trim_start_matches(['v', 'V']).to_owned();
            Some((parse_version(tag)?, Release { version, notes: r["body"].as_str().unwrap_or("").to_owned(), url, size, sha256 }))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
}

/// Hosts the requests may go to: GitHub's API, its pages, and where it keeps release files.
fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host == "api.github.com" || host == "github.com" || host.ends_with(".githubusercontent.com")
}

pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).https_only(true).max_redirects(0).user_agent("Wallora").tls_config(tls).build().into()
}

/// GETs `url`, following redirects only to GitHub's hosts.
fn get(agent: &ureq::Agent, url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    get_if(agent, url, None)
}

/// GETs `url`; with `etag`, GitHub answers 304 and no body when nothing changed since.
fn get_if(agent: &ureq::Agent, url: &str, etag: Option<&str>) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut url = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        if !allowed(&url) {
            return Err(format!("refused address: {url}"));
        }
        let mut request = agent.get(&url).header("Accept", "application/vnd.github+json, application/octet-stream");
        if let Some(tag) = etag {
            request = request.header("If-None-Match", tag);
        }
        let answer = request.call().map_err(|e| e.to_string())?;
        if answer.status() == 304 {
            return Ok(answer);
        }
        if answer.status().is_redirection() {
            url = answer.headers().get("location").and_then(|l| l.to_str().ok()).ok_or("redirect without an address")?.to_owned();
            continue;
        }
        return Ok(answer);
    }
    Err("too many redirects".into())
}

/// Where GitHub's last answer is kept, with its tag: the next question sends the tag, and an
/// answer that did not change comes back without a body (about 1 KB of headers instead of
/// about 15 KB, measured). It still counts in GitHub's 60 questions an hour.
fn cache_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let base = base.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache"))).unwrap_or_default();
    base.join("wallora/releases.json")
}

/// The answer kept, and its tag.
fn cached() -> Option<(String, Value)> {
    let v: Value = serde_json::from_slice(&std::fs::read(cache_path()).ok()?).ok()?;
    Some((v["etag"].as_str()?.to_owned(), v["releases"].clone()))
}

/// GitHub's list of the latest releases, asked only when it changed since the last time.
/// Blocking.
fn releases() -> Result<Value, String> {
    let kept = cached();
    let mut answer = get_if(&agent(), API, kept.as_ref().map(|(tag, _)| tag.as_str()))?;
    if answer.status() == 304
        && let Some((_, releases)) = kept
    {
        return Ok(releases);
    }
    let etag = answer.headers().get("etag").and_then(|t| t.to_str().ok()).map(str::to_owned);
    let bytes = answer.body_mut().with_config().limit(4 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if let Some(etag) = etag {
        let path = cache_path();
        let text = serde_json::json!({ "etag": etag, "releases": json }).to_string();
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| crate::atomic::write_atomic(&path, text.as_bytes()));
    }
    Ok(json)
}

/// The version compared with GitHub's: this one, or `WALLORA_UPDATE_AS` (to try an update by
/// hand).
fn current() -> String {
    std::env::var("WALLORA_UPDATE_AS").ok().filter(|v| parse_version(v).is_some()).unwrap_or_else(|| VERSION.to_owned())
}

/// Asks GitHub for a release newer than this one. Blocking: call it off the main thread.
pub fn check() -> Result<Option<Release>, String> {
    Ok(pick(&releases()?, &current()))
}

/// What the releases bring, newest first, from this version on: (version, notes). Read from
/// the answer kept when there is one, else asked. Blocking.
pub fn notes() -> Result<Vec<(String, String)>, String> {
    let releases = match cached() {
        Some((_, r)) => r,
        None => releases()?,
    };
    Ok(notes_from(&releases, &current()))
}

fn notes_from(releases: &Value, current: &str) -> Vec<(String, String)> {
    let mut out: Vec<((u32, u32, String), String, String)> = releases
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let v = parse_version(tag)?;
            (v >= parse_version(current)?).then(|| (v, tag.trim_start_matches(['v', 'V']).to_owned(), r["body"].as_str().unwrap_or("").trim().to_owned()))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, v, n)| (v, n)).collect()
}

/// The AppImage that runs, when Wallora runs from one.
pub fn appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file())
}

/// Where the version replaced is kept: beside the AppImage.
pub fn previous_of(appimage: &Path) -> PathBuf {
    let mut name = appimage.file_name().unwrap_or_default().to_os_string();
    name.push(".previous");
    appimage.with_file_name(name)
}

fn download_of(appimage: &Path) -> PathBuf {
    let mut name = appimage.file_name().unwrap_or_default().to_os_string();
    name.push(".download");
    appimage.with_file_name(name)
}

/// Downloads `release` next to `appimage` (`….download`), counting the bytes in `done`, and
/// checks it; gives the file, ready to be installed. A download that fails leaves nothing.
pub fn download(release: &Release, appimage: &Path, done: &AtomicU64) -> Result<PathBuf, String> {
    crate::journal::info(format!("update: downloading {}", release.version));
    let result = download_logged(release, appimage, done);
    match &result {
        Ok(_) => crate::journal::info(format!("update: {} downloaded, checksum good", release.version)),
        Err(e) => crate::journal::error(format!("update: {} not downloaded: {e}", release.version)),
    }
    result
}

fn download_logged(release: &Release, appimage: &Path, done: &AtomicU64) -> Result<PathBuf, String> {
    let path = download_of(appimage);
    let result = download_to(release, &path, done);
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    result.map(|()| path)
}

fn download_to(release: &Release, path: &Path, done: &AtomicU64) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut answer = get(&agent(), &release.url)?;
    if !answer.status().is_success() {
        return Err(format!("GitHub answered {}", answer.status()));
    }
    let mut reader = answer.body_mut().with_config().limit(MAX_ASSET).reader();
    let mut file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        total += n as u64;
        done.store(total, Ordering::Relaxed);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if total != release.size {
        return Err(format!("incomplete download ({total} of {} bytes)", release.size));
    }
    if let Some(want) = &release.sha256 {
        let got = sha256_of(path)?;
        if &got != want {
            return Err("the file does not match GitHub's checksum".into());
        }
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    Ok(())
}

/// The SHA-256 of a file, by `sha256sum` (coreutils).
pub(crate) fn sha256_of(path: &Path) -> Result<String, String> {
    let out = std::process::Command::new("sha256sum").arg("--").arg(path).output().map_err(|e| format!("sha256sum: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().next().filter(|h| h.len() == 64).map(str::to_ascii_lowercase).ok_or_else(|| "sha256sum gave no checksum".into())
}

/// Puts `downloaded` in the place of `appimage`; the AppImage it replaces is kept as the
/// previous version (one previous version: an older one is dropped). Two renames in the same
/// folder: the running Wallora keeps its own file open and goes on.
pub fn install(appimage: &Path, downloaded: &Path) -> std::io::Result<()> {
    let result = install_logged(appimage, downloaded);
    match &result {
        Ok(()) => crate::journal::info(format!("update: installed into {}, previous version kept", appimage.display())),
        Err(e) => crate::journal::error(format!("update: not installed: {e}")),
    }
    result
}

fn install_logged(appimage: &Path, downloaded: &Path) -> std::io::Result<()> {
    std::fs::rename(appimage, previous_of(appimage))?;
    if let Err(e) = std::fs::rename(downloaded, appimage) {
        // Never left without an AppImage.
        let _ = std::fs::rename(previous_of(appimage), appimage);
        return Err(e);
    }
    Ok(())
}

/// Goes back to the previous version: it and the current one change places, so a second click
/// comes back again.
pub fn roll_back(appimage: &Path) -> std::io::Result<()> {
    let result = roll_back_logged(appimage);
    match &result {
        Ok(()) => crate::journal::info("update: went back to the previous version"),
        Err(e) => crate::journal::error(format!("update: could not go back: {e}")),
    }
    result
}

fn roll_back_logged(appimage: &Path) -> std::io::Result<()> {
    let previous = previous_of(appimage);
    if !previous.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no previous version"));
    }
    let mut name = appimage.file_name().unwrap_or_default().to_os_string();
    name.push(".swap");
    let swap = appimage.with_file_name(name);
    std::fs::rename(appimage, &swap)?;
    std::fs::rename(&previous, appimage)?;
    std::fs::rename(&swap, &previous)
}

/// Starts the AppImage again, on its own: the caller then quits.
pub fn restart(appimage: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(appimage);
    // Its own session: it does not die with this one.
    command.process_group(0).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    command.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_go_from_this_version_to_the_newest() {
        let answer = serde_json::json!([
            {"tag_name": "v0.13a", "body": "new"},
            {"tag_name": "v0.12a", "body": " this one \n"},
            {"tag_name": "v0.11a", "body": "old"},
            {"tag_name": "v0.14a", "body": "draft", "draft": true},
        ]);
        assert_eq!(notes_from(&answer, "0.12a"), vec![("0.13a".into(), "new".into()), ("0.12a".into(), "this one".into())]);
    }
    use serde_json::json;

    #[test]
    fn versions_compare_as_numbers_then_letters() {
        assert!(is_newer("v0.11a", "0.01a"));
        assert!(is_newer("v0.12a", "0.11a"));
        assert!(is_newer("v1.0", "0.11a"));
        assert!(is_newer("v0.11b", "0.11a"));
        assert!(!is_newer("v0.11a", "0.11a"));
        assert!(!is_newer("v0.01a", "0.11a"));
        assert!(!is_newer("nightly", "0.11a"));
        assert!(!is_newer("v0.11a-rc", "0.10a"), "an odd tag is never offered");
    }

    fn asset(size: u64, digest: Option<&str>) -> Value {
        json!({"name": ASSET, "browser_download_url": "https://github.com/alphaziod/wallora/releases/download/x/Wallora-x86_64.AppImage", "size": size, "digest": digest})
    }

    #[test]
    fn the_newest_release_with_the_appimage_is_offered() {
        let hex = "ab".repeat(32);
        let answer = json!([
            {"tag_name": "v0.13a", "draft": true, "body": "draft", "assets": [asset(10, None)]},
            {"tag_name": "v0.12b", "draft": false, "body": "no file", "assets": []},
            {"tag_name": "v0.12a", "draft": false, "prerelease": true, "body": "## New\n- x", "assets": [asset(52_000_000, Some(&format!("sha256:{}", hex.to_uppercase())))]},
            {"tag_name": "v0.11a", "draft": false, "body": "this one", "assets": [asset(10, None)]},
        ]);
        let r = pick(&answer, "0.11a").expect("0.12a is newer");
        assert_eq!((r.version.as_str(), r.size, r.notes.as_str()), ("0.12a", 52_000_000, "## New\n- x"));
        assert_eq!(r.sha256.as_deref(), Some(hex.as_str()));
        assert_eq!(pick(&answer, "0.12a"), None, "nothing newer than 0.12a has the file");
        assert_eq!(pick(&json!({"message": "rate limit"}), "0.11a"), None);
    }

    #[test]
    fn only_github_is_asked() {
        assert!(allowed("https://api.github.com/repos/alphaziod/wallora/releases"));
        assert!(allowed("https://release-assets.githubusercontent.com/x?y=1"));
        assert!(!allowed("http://github.com/x"), "plain http");
        assert!(!allowed("https://github.com.evil.example/x"));
        assert!(!allowed("https://evil.example/githubusercontent.com"));
    }

    #[test]
    fn install_keeps_the_previous_version_and_roll_back_swaps_them() {
        let dir = std::env::temp_dir().join(format!("wallora-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join(ASSET);
        std::fs::write(&app, b"old").unwrap();
        let new = download_of(&app);
        std::fs::write(&new, b"new").unwrap();
        install(&app, &new).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), b"new");
        assert_eq!(std::fs::read(previous_of(&app)).unwrap(), b"old");
        assert!(!new.exists());
        roll_back(&app).unwrap();
        assert_eq!((std::fs::read(&app).unwrap(), std::fs::read(previous_of(&app)).unwrap()), (b"old".to_vec(), b"new".to_vec()));
        roll_back(&app).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), b"new");
        // A download that is not there leaves the AppImage as it was.
        assert!(install(&app, &dir.join("missing")).is_err());
        assert_eq!(std::fs::read(&app).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_checksum_is_read() {
        let dir = std::env::temp_dir().join(format!("wallora-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_of(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
