//! `wallora-inspect FILE` — prints what Wallora reads in a `.pkg` archive or a `.tex` texture.

use std::process::ExitCode;
use wallora_formats::{Package, Texture};

fn describe_texture(name: &str, bytes: &[u8]) -> Result<(), wallora_formats::Error> {
    let t = Texture::parse(bytes)?;
    let first = &t.images[0][0];
    println!(
        "{name}: {:?} {:?} image {}×{} (texture {}×{}), {} image(s) × {} mip(s){}{}{}",
        t.format,
        t.encoding,
        t.image_size.0,
        t.image_size.1,
        t.texture_size.0,
        t.texture_size.1,
        t.images.len(),
        t.images[0].len(),
        if first.is_compressed() { ", LZ4" } else { "" },
        if t.is_video() { ", MP4 video" } else { "" },
        t.animation.as_ref().map(|a| format!(", {} animation frame(s)", a.frames.len())).unwrap_or_default(),
    );
    Ok(())
}

fn run(path: &str) -> Result<(), wallora_formats::Error> {
    if path.ends_with(".tex") {
        return describe_texture(path, &std::fs::read(path)?);
    }
    let pkg = Package::open(path)?;
    println!("{path}: PKGV{:04}, {} files", pkg.version, pkg.entries().len());
    for e in pkg.entries() {
        if e.path.ends_with(".tex") {
            describe_texture(&format!("  {}", e.path), pkg.get(&e.path).unwrap())?;
        } else {
            println!("  {} ({} bytes)", e.path, e.size);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        eprintln!("usage: wallora-inspect FILE.pkg|FILE.tex…");
        return ExitCode::from(2);
    }
    let mut code = ExitCode::SUCCESS;
    for a in &args {
        if let Err(e) = run(a) {
            eprintln!("{a}: {e}");
            code = ExitCode::FAILURE;
        }
    }
    code
}
