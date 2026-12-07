//! Parser boundaries: truncations, random buffers and declared sizes larger than the input
//! must end as clean errors, quickly. Ported from the codex audit (chantier 2, D1).

use std::time::{Duration, Instant};
use wallora_formats::{Model, Package, Texture, tex::PixelFormat};

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn package() -> Vec<u8> {
    let path = "fixture/".to_owned() + &"x".repeat(72);
    let mut bytes = 8_u32.to_le_bytes().to_vec();
    bytes.extend(b"PKGV0024");
    words(&mut bytes, &[1, u32::try_from(path.len()).unwrap()]);
    bytes.extend(path.as_bytes());
    words(&mut bytes, &[0, 4]);
    bytes.extend(b"test");
    bytes
}

fn texture(format: u32, version: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"TEXV0005\0TEXI0001\0".to_vec();
    words(&mut bytes, &[format, 0, 1, 1, 1, 1, 0]);
    bytes.extend(format!("TEXB{version:04}\0").as_bytes());
    words(&mut bytes, &[1, 1, 1, 1]);
    if version == 2 {
        words(&mut bytes, &[1, 8]);
    }
    words(&mut bytes, &[u32::try_from(payload.len()).unwrap()]);
    bytes.extend(payload);
    bytes
}

fn model() -> Vec<u8> {
    let mut bytes = b"MDLV0017\0".to_vec();
    words(&mut bytes, &[0x0000_000F, 1, 1]);
    bytes.extend(b"materials/test.json\0");
    words(&mut bytes, &[0, 0, 0, 0, 0, 0, 0, 0x0000_000F, 48]);
    bytes.extend([0; 48]);
    words(&mut bytes, &[0]);
    bytes.push(0);
    bytes
}

fn rejects(reader: &str, data: &[u8], parse: impl FnOnce(&[u8]) -> bool) {
    let start = Instant::now();
    assert!(parse(data), "{reader} accepted {} malformed bytes", data.len());
    assert!(start.elapsed() < Duration::from_secs(2), "{reader} exceeded the per-case time bound");
}

#[test]
fn empty_and_each_of_the_first_64_prefixes_are_rejected() {
    let pkg = package();
    let tex = texture(0, 1, &[1, 2, 3, 255]);
    let mdl = model();
    assert!(Package::from_bytes(pkg.clone()).is_ok());
    assert!(Texture::parse(&tex).is_ok());
    assert!(Model::parse(&mdl).is_ok());
    for end in 0..=64 {
        rejects("package", &pkg[..end], |b| Package::from_bytes(b.to_vec()).is_err());
        rejects("texture", &tex[..end], |b| Texture::parse(b).is_err());
        rejects("model", &mdl[..end], |b| Model::parse(b).is_err());
    }
}

#[test]
fn all_three_parsers_reject_ten_thousand_seeded_random_buffers() {
    let mut state = 0x5eed_2026_d154_u64;
    let mut next = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (state >> 40) as u8
    };
    for _ in 0..10_000 {
        let data: Vec<_> = (0..next()).map(|_| next()).collect();
        rejects("package", &data, |b| Package::from_bytes(b.to_vec()).is_err());
        rejects("texture", &data, |b| Texture::parse(b).is_err());
        rejects("model", &data, |b| Model::parse(b).is_err());
    }
}

#[test]
fn large_declared_lengths_for_borrowed_sections_are_rejected() {
    let mut pkg = package();
    let path_length = 16;
    pkg[path_length..path_length + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    rejects("package", &pkg, |b| Package::from_bytes(b.to_vec()).is_err());

    let mut tex = texture(0, 1, &[1, 2, 3, 255]);
    let size = tex.len() - 8;
    tex[size..size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    rejects("texture", &tex, |b| Texture::parse(b).is_err());
}

#[test]
fn mip_decoding_rejects_bad_small_payloads() {
    let raw = texture(0, 1, &[0, 0, 0]);
    let parsed = Texture::parse(&raw).unwrap();
    let mip = &parsed.images[0][0];
    assert!(mip.rgba(PixelFormat::Rgba8).is_err());
    let compressed = texture(0, 2, &[]);
    let parsed = Texture::parse(&compressed).unwrap();
    assert!(parsed.images[0][0].data().is_err());
    assert!(parsed.images[0][0].rgba(PixelFormat::Rgba8).is_err());
}

#[test]
fn file_open_returns_io_or_format_errors_for_synthetic_entries() {
    let root = std::env::temp_dir().join(format!("wallora-pkg-boundaries-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("fixture.pkg");
    assert!(Package::open(&path).is_err());
    std::fs::write(&path, []).unwrap();
    assert!(Package::open(&path).is_err());
    std::fs::write(&path, package()).unwrap();
    assert_eq!(Package::open(&path).unwrap().entries().len(), 1);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}

/// The inspector and the renderer read `images[0][0]`: a texture must always have a first image
/// with a first mip, or the parser must refuse it (codex audit, « première image avec mip »).
#[test]
fn textures_without_images_or_mips_are_rejected() {
    let words = |bytes: &mut Vec<u8>, values: &[u32]| bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    let mut no_images = b"TEXV0005\0TEXI0001\0".to_vec();
    words(&mut no_images, &[0, 0, 1, 1, 1, 1, 0]);
    no_images.extend(b"TEXB0001\0");
    words(&mut no_images, &[0]); // no image at all
    rejects("texture", &no_images, |b| Texture::parse(b).is_err());

    let mut no_mips = b"TEXV0005\0TEXI0001\0".to_vec();
    words(&mut no_mips, &[0, 0, 1, 1, 1, 1, 0]);
    no_mips.extend(b"TEXB0001\0");
    words(&mut no_mips, &[1, 0]); // one image, no mip in it
    rejects("texture", &no_mips, |b| Texture::parse(b).is_err());
}
