//! Prints a model's skeleton, animations and mesh bounds. Usage: mdl-dump FILE.mdl [BONES]
use wallora_formats::mdl::Model;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("FILE.mdl");
    let shown: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(8);
    let bytes = std::fs::read(&path).expect("read");
    let m = Model::parse(&bytes).expect("parse");
    for (i, mesh) in m.meshes.iter().enumerate() {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &mesh.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v.position[k]);
                hi[k] = hi[k].max(v.position[k]);
            }
        }
        println!("mesh {i} {} vertices={} indices={} min={lo:?} max={hi:?} bounds={:?}", mesh.material, mesh.vertices.len(), mesh.indices.len(), mesh.bounds);
    }
    if let Some(s) = &m.skeleton {
        for (i, b) in s.bones.iter().enumerate().take(shown) {
            let t = &b.matrix;
            println!(
                "bone {i} parent={:?} T=[{:.2} {:.2} {:.2}] rotZ={:.3} scaleX={:.3}",
                b.parent, t[12], t[13], t[14], t[1].atan2(t[0]), (t[0] * t[0] + t[1] * t[1]).sqrt()
            );
        }
    }
    for a in &m.animations {
        println!("anim {} {:?} mode={} fps={} frames={} tracks={}", a.id, a.name, a.mode, a.fps, a.frame_count, a.tracks.len());
        for (i, tr) in a.tracks.iter().enumerate().take(shown) {
            let k0 = tr.first().copied().unwrap_or_default();
            let kn = tr.get(tr.len() / 2).copied().unwrap_or_default();
            println!("  track {i} key0={k0:.3?} mid={kn:.3?}");
        }
    }
}
