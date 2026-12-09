//! A disk cache of translated shaders. Translating a wallpaper's shaders takes most of the time
//! before its first frame (0.1 to 0.2 s for a wallpaper of a dozen materials) and gives the same
//! program every time: a wallpaper seen once starts without it.
//!
//! An entry is found by the shader's own text, its combos and the translator itself (the source
//! of this crate and the naga version), and it lists every file the translation included with the
//! digest of its text: an entry whose include changed is translated again. A failed translation is
//! never kept.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use crate::translate::{compile, Program};

/// What the translation is made of: a change to any of it makes every entry a stranger.
const TRANSLATOR: &[&str] = &[
    "naga 30.0.2",
    include_str!("lib.rs"),
    include_str!("preprocess.rs"),
    include_str!("translate.rs"),
    include_str!("uniforms.rs"),
    include_str!("cache.rs"),
    include_str!("../Cargo.toml"),
];

/// 128 bits from two FNV-1a passes with different starts; parts are kept apart by a separator.
fn digest(parts: &[&[u8]]) -> String {
    let pass = |mut h: u64| {
        for part in parts {
            for &b in *part {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h ^= 0xff;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    };
    format!("{:016x}{:016x}", pass(0xcbf2_9ce4_8422_2325), pass(0x8422_2325_cbf2_9ce4))
}

fn translator() -> &'static str {
    static DIGEST: OnceLock<String> = OnceLock::new();
    DIGEST.get_or_init(|| digest(&TRANSLATOR.iter().map(|s| s.as_bytes()).collect::<Vec<_>>()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    /// Every include asked for, in order, with the digest of its text (`None`: it was missing).
    includes: Vec<(String, Option<String>)>,
    program: Program,
}

fn include_digest(text: Option<&str>) -> Option<String> {
    text.map(|t| digest(&[t.as_bytes()]))
}

/// [`compile`], with the result kept in `dir` (no cache when `None`).
pub fn compile_cached(
    vertex: &str,
    fragment: &str,
    include: &dyn Fn(&str) -> Option<String>,
    combos: &BTreeMap<String, i64>,
    dir: Option<&Path>,
) -> Result<Program, String> {
    let Some(dir) = dir else { return compile(vertex, fragment, include, combos) };
    let combos_text: String = combos.iter().map(|(k, v)| format!("{k}={v};")).collect();
    let key = digest(&[translator().as_bytes(), vertex.as_bytes(), fragment.as_bytes(), combos_text.as_bytes()]);
    let file = dir.join(format!("{key}.bin"));
    if let Ok(bytes) = std::fs::read(&file)
        && let Ok(entry) = postcard::from_bytes::<Entry>(&bytes)
        && entry.includes.iter().all(|(name, d)| include_digest(include(name).as_deref()) == *d)
    {
        // Marked as used: the oldest entries are the ones dropped when the folder grows too big.
        if let Ok(f) = std::fs::File::options().append(true).open(&file) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(entry.program);
    }
    let seen = RefCell::new(Vec::new());
    let recording = |name: &str| {
        let text = include(name);
        seen.borrow_mut().push((name.to_string(), include_digest(text.as_deref())));
        text
    };
    let program = compile(vertex, fragment, &recording, combos)?;
    let entry = Entry { includes: seen.into_inner(), program };
    if std::fs::create_dir_all(dir).is_ok()
        && let Ok(bytes) = postcard::to_stdvec(&entry)
    {
        // Written whole then renamed: a player reading the same entry never sees half of it.
        let part = dir.join(format!(".{key}.{}.part", std::process::id()));
        if std::fs::write(&part, &bytes).is_ok() && std::fs::rename(&part, &file).is_err() {
            let _ = std::fs::remove_file(&part);
        }
        trim(dir, LIMIT);
    }
    Ok(entry.program)
}

/// The most the folder keeps (an entry is about 150 KB: a few hundred wallpapers' worth).
const LIMIT: u64 = 128 << 20;

/// Drops the least recently used entries until the folder holds at most three quarters of `limit`,
/// once it holds more than `limit`.
fn trim(dir: &Path, limit: u64) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = read
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".bin"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = entries.iter().map(|e| e.1).sum();
    if total <= limit {
        return;
    }
    entries.sort();
    for (_, len, path) in entries {
        if total <= limit / 4 * 3 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VS: &str = "attribute vec3 a_Position;\nuniform mat4 g_ModelViewProjectionMatrix;\nvoid main() { gl_Position = mul(vec4(a_Position, 1.0), g_ModelViewProjectionMatrix); }\n";
    const FS: &str = "uniform vec4 g_Color4;\n#include \"common.h\"\nvoid main() { gl_FragColor = g_Color4 * SCALE; }\n";

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wallora-shader-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn files(d: &Path) -> usize {
        std::fs::read_dir(d).map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".bin")).count()).unwrap_or(0)
    }

    #[test]
    fn a_kept_translation_is_the_same_program_and_a_changed_include_is_translated_again() {
        let d = dir("same");
        let scale = RefCell::new("#define SCALE 1.0\n".to_string());
        let include = |n: &str| (n == "common.h").then(|| scale.borrow().clone());
        let combos = BTreeMap::new();
        let fresh = compile_cached(VS, FS, &include, &combos, Some(&d)).unwrap();
        assert_eq!(files(&d), 1);
        let inode = || {
            use std::os::unix::fs::MetadataExt;
            let entry = std::fs::read_dir(&d).unwrap().flatten().find(|e| e.file_name().to_string_lossy().ends_with(".bin")).unwrap();
            entry.metadata().unwrap().ino()
        };
        let written = inode();
        let kept = compile_cached(VS, FS, &include, &combos, Some(&d)).unwrap();
        // A translation made again would have replaced the file (a new one, renamed over it).
        assert_eq!(inode(), written, "the kept entry was read, not translated again");
        assert_eq!(kept.fragment.glsl, fresh.fragment.glsl);
        assert_eq!(kept.vertex.glsl, fresh.vertex.glsl);
        // Source positions (only for error messages) are not kept; everything else must be.
        let module = |m: &naga::Module| {
            let text = format!("{m:?}");
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(i) = rest.find("Span { start: ") {
                out.push_str(&rest[..i]);
                rest = &rest[i..];
                rest = &rest[rest.find('}').map_or(rest.len(), |j| j + 1)..];
                out.push_str("Span");
            }
            out + rest
        };
        assert_eq!(module(&kept.fragment.module), module(&fresh.fragment.module));
        assert_eq!(module(&kept.vertex.module), module(&fresh.vertex.module));
        assert_eq!(format!("{:?}", kept.fragment.info), format!("{:?}", fresh.fragment.info));
        // The include changes: the kept entry must not be used.
        *scale.borrow_mut() = "#define SCALE 0.5\n".to_string();
        let again = compile_cached(VS, FS, &include, &combos, Some(&d)).unwrap();
        assert!(again.fragment.glsl.contains("0.5"), "{}", again.fragment.glsl);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_full_folder_drops_its_least_recently_used_entries() {
        let d = dir("trim");
        std::fs::create_dir_all(&d).unwrap();
        let now = std::time::SystemTime::now();
        for (i, age) in [30u64, 10, 20, 0].iter().enumerate() {
            let f = d.join(format!("{i}.bin"));
            std::fs::write(&f, vec![0u8; 100]).unwrap();
            let file = std::fs::File::options().append(true).open(&f).unwrap();
            file.set_modified(now - std::time::Duration::from_secs(*age)).unwrap();
        }
        trim(&d, 400);
        assert_eq!(files(&d), 4, "at the limit nothing goes");
        trim(&d, 300);
        // Down to 225 bytes at most: the two oldest (30 s and 20 s) go.
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["1.bin", "3.bin"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn combos_make_their_own_entry_and_a_failure_is_not_kept() {
        let d = dir("combos");
        let include = |n: &str| (n == "common.h").then(|| "#define SCALE 1.0\n".to_string());
        compile_cached(VS, FS, &include, &BTreeMap::new(), Some(&d)).unwrap();
        compile_cached(VS, FS, &include, &BTreeMap::from([("X".to_string(), 1)]), Some(&d)).unwrap();
        assert_eq!(files(&d), 2);
        assert!(compile_cached(VS, "void main() { nope }", &include, &BTreeMap::new(), Some(&d)).is_err());
        assert_eq!(files(&d), 2, "a failed translation is not kept");
        let _ = std::fs::remove_dir_all(&d);
    }
}
