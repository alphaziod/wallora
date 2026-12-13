//! Prints one or more files from a Wallpaper Engine `.pkg` to stdout:
//! `pkgcat FILE.pkg scene.json [models/x.json …]` (no file = list entries).
//! A `--mdl PATH` form prints a model summary instead of raw bytes.
use std::process::exit;

fn main() {
    let mut a = std::env::args().skip(1);
    let Some(pkg_path) = a.next() else { eprintln!("usage: pkgcat FILE.pkg [--mdl file] [file…]"); exit(2) };
    let pkg = wallora_formats::pkg::Package::open(&pkg_path).unwrap_or_else(|e| { eprintln!("{e}"); exit(1) });
    let wanted: Vec<String> = a.collect();
    if wanted.is_empty() {
        for e in pkg.entries() { println!("{} ({} bytes)", e.path, e.size); }
        return;
    }
    let mdl = wanted.iter().position(|w| w == "--mdl").map(|p| wanted[p + 1].clone());
    let wanted: Vec<String> = wanted.into_iter().filter(|w| w != "--mdl").collect();
    if let Some(m) = mdl {
        let d = pkg.get(&m).unwrap_or_else(|| { eprintln!("not found: {m}"); exit(1) });
        let model = wallora_formats::mdl::Model::parse(d).unwrap_or_else(|e| { eprintln!("parse: {e}"); exit(1) });
        println!("MDLV{:04} meshes={} puppet={}", model.version, model.meshes.len(), model.is_puppet());
        if let Some(s) = &model.skeleton {
            let roots = s.bones.iter().filter(|b| b.parent.is_none()).count();
            println!("bones={} roots={} targets={}", s.bones.len(), roots, s.targets.len());
            for b in s.bones.iter().take(12) { println!("  bone {:?} parent={:?}", b.name, b.parent); }
        }
        for an in &model.animations {
            println!("animation {:?} {:?} fps={} frames={} tracks={} morphs={}", an.id, an.name, an.fps, an.frame_count, an.tracks.len(), an.morph_groups.len());
            // Per track: each key part's range, and its biggest step from one frame to the next.
            for (t, track) in an.tracks.iter().enumerate() {
                let parts: Vec<String> = (0..9).map(|c| {
                    let (lo, hi) = track.iter().fold((f32::MAX, f32::MIN), |(lo, hi), k| (lo.min(k[c]), hi.max(k[c])));
                    let step = track.windows(2).map(|w| (w[1][c] - w[0][c]).abs()).fold(0.0f32, f32::max);
                    format!("{lo:.3}..{hi:.3} (step {step:.3})")
                }).collect();
                println!("  track {t}: t=[{}, {}, {}] r=[{}, {}, {}] s=[{}, {}, {}]", parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6], parts[7], parts[8]);
            }
        }
        for m in &model.meshes {
            let v = m.vertices.first();
            println!("mesh material={} vertices={} indices={} format={:?} bone_ranges={} first_bones={:?}", m.material, m.vertices.len(), m.indices.len(), m.format, m.bone_ranges.len(), v.map(|v| v.bones));
        }
        return;
    }
    for w in &wanted {
        match pkg.get(w) {
            Some(d) => println!("{}", String::from_utf8_lossy(d)),
            None => { eprintln!("not found: {w}"); exit(1); }
        }
    }
}
