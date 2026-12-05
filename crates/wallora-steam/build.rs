//! Puts Valve's `libsteam_api.so` next to the program and makes the program look for it there.
//!
//! `steamworks-sys` copies the library into its own build folder and links against it, but
//! nothing tells the finished program where to find it at run time.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    // OUT_DIR = target/<profile>/build/wallora-steam-<hash>/out, or …/build/wallora-steam/<hash>/out
    // with newer cargo versions: the `build` folder is found by name.
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let Some(build) = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")) else { return };
    let Some(profile) = build.parent() else { return };
    let Some(library) = newest_library(build) else {
        println!("cargo:warning=libsteam_api.so not found under {}: wallora-steam will need LD_LIBRARY_PATH", build.display());
        return;
    };
    if let Err(e) = std::fs::copy(&library, profile.join("libsteam_api.so")) {
        println!("cargo:warning=libsteam_api.so not copied to {}: {e}", profile.display());
    }
}

/// The library as left by the most recent `steamworks-sys` build (`steamworks-sys-<hash>/out` or
/// `steamworks-sys/<hash>/out`).
fn newest_library(build: &Path) -> Option<PathBuf> {
    let folders = |dir: &Path| -> Vec<PathBuf> { std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default() };
    let mut found = Vec::new();
    for package in folders(build) {
        if !package.file_name().is_some_and(|n| n.to_string_lossy().starts_with("steamworks-sys")) {
            continue;
        }
        found.push(package.join("out/libsteam_api.so"));
        found.extend(folders(&package).into_iter().map(|hash| hash.join("out/libsteam_api.so")));
    }
    found.into_iter().filter(|p| p.is_file()).max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}
