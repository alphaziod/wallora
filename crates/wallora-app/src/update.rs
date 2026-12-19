//! Updates from Wallora's GitHub releases.
//!
//! The releases are read from GitHub's public API (no account, nothing about the user sent).
//! Every installation uses a verified AppImage in Wallora's data folder.

use crate::i18n::{tr, trf};
use crate::update_install::{Install, destination};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// This version of Wallora, as its release is tagged (`v0.13a`).
pub const VERSION: &str = "0.23a";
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

/// Where the version replaced is kept.
pub fn previous_of(appimage: &Path) -> PathBuf {
    let mut name = appimage.file_name().unwrap_or_default().to_os_string();
    name.push(".previous");
    appimage.with_file_name(name)
}

pub fn install(release: &Release, done: &AtomicU64) -> Result<PathBuf, String> {
    let path = destination();
    let install = Install::new(path.clone()).map_err(|e| e.to_string())?;
    crate::journal::info(format!("update: downloading {}", release.version));
    let digest = release.sha256.as_deref().ok_or_else(|| tr("GitHub ne fournit pas de somme SHA-256 valide."))?;
    let mut answer = get(&agent(), &release.url).map_err(|e| trf("Échec du téléchargement : {0}", &[&e]))?;
    let reader = answer.body_mut().with_config().limit(MAX_ASSET).reader();
    verified(reader, &install.download(), release.size, digest, done)?;
    install.finish(appimage(), false).map_err(|e| e.to_string())?;
    crate::journal::info(format!("update: installed {}, previous version kept", release.version));
    Ok(path)
}

fn verified(mut reader: impl Read, path: &Path, size: u64, digest: &str, done: &AtomicU64) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if total + n as u64 > size { return Err(tr("Taille du fichier téléchargé incorrecte.")); }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        total += n as u64;
        done.store(total, Ordering::Relaxed);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if total != size {
        return Err(tr("Taille du fichier téléchargé incorrecte."));
    }
    if sha256_of(path)? != digest {
        return Err(tr("La somme SHA-256 du fichier diffère de celle de GitHub."));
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

pub fn rollback_target() -> Option<PathBuf> {
    let app = appimage().unwrap_or_else(destination);
    previous_of(&app).is_file().then_some(app)
}

pub fn roll_back(app: PathBuf) -> Result<PathBuf, String> {
    let install = Install::new(app.clone()).map_err(|e| e.to_string())?;
    install.finish(appimage(), true).map_err(|e| e.to_string())?;
    crate::journal::info("update: went back to the previous version");
    Ok(app)
}

/// Replace this process, releasing the GApplication bus name before the new GTK instance
/// registers. Do not pass an old AppImage's mount or libraries to the next version.
pub fn restart(app: &Path) -> String {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(app);
    if let Some(root) = std::env::var_os("APPDIR").filter(|p| !p.is_empty()) {
        for (key, value) in std::env::vars_os() {
            if std::env::split_paths(&value).any(|p| p.starts_with(&root)) {
                let paths: Vec<_> = std::env::split_paths(&value).filter(|p| !p.starts_with(&root)).collect();
                command.env_remove(&key);
                if !paths.is_empty() && let Ok(clean) = std::env::join_paths(paths) {
                    command.env(key, clean);
                }
            }
        }
    }
    for key in ["APPIMAGE", "APPDIR", "ARGV0", "OWD", "WALLORA_UPDATE_AS"] {
        command.env_remove(key);
    }
    let error = command.exec();
    trf("Redémarrage impossible : {0}", &[&error.to_string()])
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
        assert!(is_newer("v0.20a", "0.16a"));
        assert!(!is_newer("v0.2a", "0.16a"), "0.2a reads as 0.02a: the release after 0.16a is 0.20a");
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
    fn download_requires_the_exact_size_and_digest() {
        let dir = std::env::temp_dir().join(format!("wallora-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        for (i, (size, want, ok)) in [(3, digest, true), (3, "bad", false), (2, digest, false), (4, digest, false)].into_iter().enumerate() {
            let path = dir.join(i.to_string());
            assert_eq!(verified(&b"abc"[..], &path, size, want, &AtomicU64::new(0)).is_ok(), ok);
        }
        std::fs::remove_dir_all(dir).unwrap();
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
