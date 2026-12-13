//! puppetbounds WALLPAPER_DIR [SECONDS] [WE_ASSETS]: for each puppet layer, how far its posed mesh reaches
//! against the layer's own size, over time (a mesh past the layer's edges is cut when flattened).
use wallora_render::{Assets, Layers};
use wallora_scene::{Project, Scene};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&args[1]);
    let seconds: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let assets = Assets::for_wallpaper(&dir, args.get(3).map(std::path::PathBuf::from)).expect("assets");
    let project: Project = serde_json::from_slice(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    let mut scene: Scene = serde_json::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    wallora_render::scene3d::attach_model_materials(&mut scene, &assets);
    let user = project.default_values();
    let mut worst: std::collections::BTreeMap<String, (f32, [f32; 2])> = Default::default();
    let mut t = 0.0;
    while t <= seconds {
        let layers = Layers::build(&scene, &assets, &user, t);
        for q in &layers.quads {
            let Some(m) = &q.puppet else { continue };
            let (hw, hh) = (q.size[0] / 2.0, q.size[1] / 2.0);
            let over = m.positions.iter().map(|p| (p[0].abs() / hw).max(p[1].abs() / hh)).fold(0.0f32, f32::max);
            let e = worst.entry(format!("{} ({}×{})", q.name, q.size[0], q.size[1])).or_insert((0.0, [0.0, 0.0]));
            if over > e.0 {
                *e = (over, [t, over]);
            }
        }
        t += 0.1;
    }
    for (name, (over, at)) in worst {
        println!("{name}: mesh reaches {:.2}× the half-size (at t={:.1}s){}", over, at[0], if over > 1.001 { "  ← past the edges" } else { "" });
    }
}
