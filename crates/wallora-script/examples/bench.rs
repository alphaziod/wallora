//! cargo run --release -p wallora-script --example bench SCENE.json [FRAMES]
//! Times the scripts of a scene, frame by frame (start-up, then each step).
use std::time::Instant;
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scene: wallora_scene::Scene = wallora_scene::from_slice(&std::fs::read(&args[0]).expect("scene")).expect("scene.json");
    let frames: usize = args.get(1).and_then(|f| f.parse().ok()).unwrap_or(120);
    let opts = wallora_script::Options { width: 1920, height: 1080, ..Default::default() };
    let t = Instant::now();
    let mut host = wallora_script::Host::new(&scene, &Default::default(), &opts).expect("host").expect("no script");
    host.budget = std::time::Duration::from_secs(10);
    println!("init {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let mut times = Vec::new();
    for f in 0..frames {
        let mut s = scene.clone();
        let t = Instant::now();
        let out = host.step(&mut s, 1.0 / 60.0);
        times.push(t.elapsed().as_secs_f64() * 1e3);
        if f + 1 == frames {
            for l in &s.script_layers {
                let sh: Vec<String> = l.shapes.iter().map(|x| format!("{} {:?} v{} i{}", x.material, x.format, x.vertices.len(), x.indices.len())).collect();
                println!("layer {} before {:?} parent {:?} visible {} {:?}", l.name, l.before, l.parent, l.visible, sh);
            }
        }
        for l in out.log.iter().filter(|l| l.starts_with("PROFILE")) {
            println!("{l}");
        }
        if f < 2 && !out.errors.is_empty() {
            println!("errors: {:?}", out.errors.iter().map(|e| e.chars().take(200).collect::<String>()).collect::<Vec<_>>());
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    println!("step ms: median {:.1}, p90 {:.1}, max {:.1}", times[times.len() / 2], times[times.len() * 9 / 10], times[times.len() - 1]);
}
