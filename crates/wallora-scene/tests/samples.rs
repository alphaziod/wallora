//! Parses every real scene and project kept outside the repository (skipped when absent).
//! `WALLORA_SAMPLES`: folder of `<id>/{project.json,scene.pkg}`; `WALLORA_ASSETS`: original `assets/`.

use std::path::{Path, PathBuf};
use wallora_formats::Package;
use wallora_scene::{from_slice, live::UserBinding, Live, ObjectKind, Project, Scene};

fn dir(var: &str, default: &str) -> Option<PathBuf> {
    let p = std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(default));
    p.is_dir().then_some(p)
}

/// Every live value of a scene, for global checks.
fn lives(scene: &Scene) -> Vec<&Live> {
    let mut v: Vec<&Live> = scene.general.values().collect();
    for o in &scene.objects {
        v.extend(
            [&o.origin, &o.angles, &o.scale, &o.size, &o.visible, &o.alpha, &o.color, &o.brightness, &o.text]
                .into_iter()
                .flatten(),
        );
        for e in &o.effects {
            v.extend(e.visible.iter());
            for p in &e.passes {
                v.extend(p.constantshadervalues.values());
            }
        }
        for l in &o.animationlayers {
            v.extend(l.visible.iter());
        }
    }
    v
}

#[test]
fn every_sample_scene() {
    let Some(root) = dir("WALLORA_SAMPLES", "Documents/reverse/wallpaper-engine/echantillons") else {
        eprintln!("samples not found, skipped");
        return;
    };
    let assets = dir("WALLORA_ASSETS", "Documents/reverse/wallpaper-engine/programme/assets");
    let (mut scenes, mut objects, mut bound, mut scripted, mut animated, mut orphans) = (0, 0, 0, 0, 0, 0);
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&root).unwrap() {
        let d = entry.unwrap().path();
        let Ok(pkg) = Package::open(d.join("scene.pkg")) else { continue };
        let name = d.display().to_string();
        let project: Project = from_slice(&std::fs::read(d.join("project.json")).unwrap())
            .unwrap_or_else(|e| panic!("{name}/project.json: {e}"));
        let scene: Scene = from_slice(pkg.get("scene.json").unwrap()).unwrap_or_else(|e| panic!("{name}/scene.json: {e}"));
        assert!(project.kind.eq_ignore_ascii_case("scene"), "{name}: type {}", project.kind);
        scenes += 1;
        objects += scene.objects.len();

        // Every value resolves; a binding to a property that no longer exists keeps the base value.
        let user = project.default_values();
        for l in lives(&scene) {
            match &l.user {
                Some(UserBinding::Property(p)) | Some(UserBinding::Condition { name: p, .. }) => {
                    bound += 1;
                    if !project.general.properties.contains_key(p) {
                        orphans += 1;
                        assert_eq!(l.resolve(&user), l.value, "{name}: orphan binding `{p}` must keep its value");
                    }
                }
                None => {}
            }
            scripted += l.script.is_some() as usize;
            animated += l.animation.is_some() as usize;
            let _ = l.resolve(&user);
        }

        // Every referenced file is in the package or in the application's assets.
        let exists = |p: &str| pkg.get(p).is_some() || assets.as_ref().is_some_and(|a| a.join(p).is_file());
        for o in &scene.objects {
            let refs = [&o.image, &o.particle, &o.model].into_iter().flatten();
            for r in refs.chain(o.effects.iter().map(|e| &e.file)) {
                if !exists(r) {
                    missing.push(format!("{name}: {r} ({:?})", o.kind()));
                }
            }
            if o.kind() == ObjectKind::Image {
                assert!(o.image.as_deref().unwrap().ends_with(".json"), "{name}: image is not a model json");
            }
        }
    }
    eprintln!("{scenes} scenes, {objects} objects, {bound} bound ({orphans} orphans), {scripted} scripted, {animated} animated values");
    for m in &missing {
        eprintln!("missing: {m}");
    }
    assert!(scenes > 0);
    assert!(missing.is_empty(), "{} missing references", missing.len());
}

#[test]
fn every_application_scene() {
    let Some(root) = dir("WALLORA_ASSETS", "Documents/reverse/wallpaper-engine/programme/assets") else {
        eprintln!("assets not found, skipped");
        return;
    };
    let mut n = 0;
    walk(&root, &mut |p| {
        if p.file_name().is_some_and(|f| f == "scene.json") {
            from_slice::<Scene>(&std::fs::read(p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            n += 1;
        }
    });
    eprintln!("{n} application scenes");
    assert!(n > 0);
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { walk(&p, f) } else { f(&p) }
    }
}
