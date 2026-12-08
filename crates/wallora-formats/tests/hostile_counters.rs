//! Counters declared by a hostile or corrupted file drive reservations and decodings: each test
//! builds a small file with a huge declared size and expects a quick, clean error, never a giant
//! allocation.
//!
//! Without the reservation bounds the unfixed parsers attempt allocations of gigabytes before
//! reading anything; run this binary under a memory cap to see the difference:
//! `ulimit -v 262144; cargo test --release -p wallora-formats --test hostile_counters`

use wallora_formats::{Model, Texture, tex::PixelFormat};

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

/// A valid MDLV0017 model with one static mesh.
/// Field offsets: mesh count at 17, vertex block size at 73, index block size at 125.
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

/// A valid texture with one raw or compressed mip.
/// Field offsets: mip width at 63, height at 67, then (TEXB0002) the LZ4 flag at 71 and the
/// declared decompressed size at 75.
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

#[test]
fn a_huge_mesh_count_is_rejected_without_reserving_the_meshes() {
    let mut mdl = model();
    mdl[17..21].copy_from_slice(&0x4000_0000_u32.to_le_bytes());
    assert!(Model::parse(&mdl).is_err());
}

#[test]
fn a_huge_vertex_block_size_is_rejected_without_reserving_the_vertices() {
    let mut mdl = model();
    // 4 294 967 280 bytes: a multiple of the 48-byte vertex stride.
    mdl[73..77].copy_from_slice(&4_294_967_280_u32.to_le_bytes());
    assert!(Model::parse(&mdl).is_err());
}

#[test]
fn a_huge_index_block_size_is_rejected_without_reserving_the_indices() {
    let mut mdl = model();
    // 4 294 967 292 bytes: a multiple of the 6 bytes of a whole triangle.
    mdl[125..129].copy_from_slice(&4_294_967_292_u32.to_le_bytes());
    assert!(Model::parse(&mdl).is_err());
}

#[test]
fn a_huge_lz4_mip_size_is_rejected_without_reserving_the_decompressed_bytes() {
    let mut tex = texture(0, 2, &[]);
    tex[75..79].copy_from_slice(&u32::MAX.to_le_bytes());
    let parsed = Texture::parse(&tex).unwrap();
    let mip = &parsed.images[0][0];
    assert!(mip.data().is_err());
    assert!(mip.rgba(PixelFormat::Rgba8).is_err());
}

#[test]
fn a_huge_block_mip_is_rejected_without_decoding_an_output_it_cannot_fill() {
    let mut tex = texture(7, 1, &[0; 8]); // one BC1 block (8 bytes) for a 1×1 mip
    tex[63..67].copy_from_slice(&65_536_u32.to_le_bytes());
    tex[67..71].copy_from_slice(&65_536_u32.to_le_bytes());
    // 65 536 × 65 536 BC1 pixels need 2 GiB of blocks: the 8 declared bytes cannot cover them,
    // and the texture asks for more than the decoded budget, so it is refused at the parse,
    // before any output is decoded.
    assert!(Texture::parse(&tex).is_err());
}

/// The mesh count stays within the input-proportional bound but a Mesh is much larger than the
/// 12 bytes the old bound credited it: with ~26 MiB of input the reservation reached 2 000 000
/// × 176 bytes, 13.5× the file. The bound is the real allocation unit now, so the reservation
/// stays within the file size.
#[test]
fn a_mesh_count_within_the_input_bound_cannot_reserve_past_the_file_size() {
    let mut mdl = model();
    mdl[17..21].copy_from_slice(&2_000_000_u32.to_le_bytes());
    mdl.resize(mdl.len() + (26 << 20), 0);
    assert!(Model::parse(&mdl).is_err());
}

/// 256 KiB of compressed data declaring 1024× its size (268 MB): the old plausibility bound
/// (1024× + 1 MiB) let the decoder reserve the whole 268 MB. LZ4's block format measured at
/// most 254×, so the bound is 256× plus a small constant.
#[test]
fn a_lz4_mip_size_within_the_old_ratio_bound_is_refused() {
    let mut tex = texture(0, 2, &vec![0; 256 << 10]);
    tex[75..79].copy_from_slice(&(268_435_456_u32).to_le_bytes());
    let parsed = Texture::parse(&tex).unwrap();
    let mip = &parsed.images[0][0];
    assert!(mip.data().is_err());
    assert!(mip.rgba(PixelFormat::Rgba8).is_err());
}
