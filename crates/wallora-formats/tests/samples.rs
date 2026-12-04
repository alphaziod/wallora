//! Checks the readers against real files kept outside the repository.
//! Set `WALLORA_SAMPLES` to a folder containing `<id>/scene.pkg` wallpapers, and optionally
//! `WALLORA_ASSETS` to the original application's `assets/` folder. Tests are skipped when absent.

use std::path::{Path, PathBuf};
use wallora_formats::{tex::Encoding, Model, Package, Texture};

fn dir(var: &str, default: &str) -> Option<PathBuf> {
    let p = std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(default)
    });
    p.is_dir().then_some(p)
}

fn check_texture(name: &str, bytes: &[u8]) {
    let t = Texture::parse(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(!t.images.is_empty(), "{name}: no image");
    for mips in &t.images {
        for m in mips {
            let data = m.data().unwrap_or_else(|e| panic!("{name}: {e}"));
            if t.is_video() {
                assert_eq!(&data[4..8], b"ftyp", "{name}: video texture without MP4 data");
            } else if matches!(t.encoding, Encoding::FreeImage(13)) {
                assert_eq!(&data[..4], b"\x89PNG", "{name}: PNG texture without PNG data");
            } else if t.encoding == Encoding::Raw {
                let px = m.rgba(t.format).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(px.len(), (m.width * m.height * m.depth.unwrap_or(1) * 4) as usize, "{name}: pixel count");
            }
        }
    }
}

fn check_model(name: &str, bytes: &[u8]) {
    let m = Model::parse(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(m.meshes.iter().all(|x| !x.vertices.is_empty() && !x.indices.is_empty()), "{name}: empty mesh");
    if m.is_puppet() {
        assert!(!m.animations.is_empty(), "{name}: puppet without animation");
    }
}

#[test]
fn every_sample_package_and_texture() {
    let Some(root) = dir("WALLORA_SAMPLES", "Documents/reverse/wallpaper-engine/echantillons") else {
        eprintln!("samples not found, skipped");
        return;
    };
    let (mut pkgs, mut texs, mut mdls) = (0, 0, 0);
    for entry in std::fs::read_dir(&root).unwrap() {
        let pkg_path = entry.unwrap().path().join("scene.pkg");
        if !pkg_path.is_file() {
            continue;
        }
        let pkg = Package::open(&pkg_path).unwrap_or_else(|e| panic!("{}: {e}", pkg_path.display()));
        assert!(pkg.is_tightly_packed(), "{}: gaps in the archive", pkg_path.display());
        assert!(pkg.get("scene.json").is_some(), "{}: no scene.json", pkg_path.display());
        pkgs += 1;
        for e in pkg.entries().iter().filter(|e| e.path.ends_with(".tex")) {
            check_texture(&format!("{}:{}", pkg_path.display(), e.path), pkg.get(&e.path).unwrap());
            texs += 1;
        }
        for e in pkg.entries().iter().filter(|e| e.path.ends_with(".mdl")) {
            check_model(&format!("{}:{}", pkg_path.display(), e.path), pkg.get(&e.path).unwrap());
            mdls += 1;
        }
    }
    eprintln!("{pkgs} packages, {texs} textures, {mdls} models read");
    assert!(pkgs > 0);
}

#[test]
fn every_application_texture() {
    let Some(root) = dir("WALLORA_ASSETS", "Documents/reverse/wallpaper-engine/programme/assets") else {
        eprintln!("assets not found, skipped");
        return;
    };
    let (mut n, mut m) = (0, 0);
    walk(&root, &mut |p| {
        if p.extension().is_some_and(|e| e == "tex") {
            check_texture(&p.display().to_string(), &std::fs::read(p).unwrap());
            n += 1;
        } else if p.extension().is_some_and(|e| e == "mdl") {
            check_model(&p.display().to_string(), &std::fs::read(p).unwrap());
            m += 1;
        }
    });
    eprintln!("{n} textures, {m} models read");
    assert!(n > 0);
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { walk(&p, f) } else { f(&p) }
    }
}
