//! Compiles every vertex/fragment pair shipped with the original application (default combos),
//! from `WALLORA_ASSETS` (default `~/Documents/reverse/wallpaper-engine/programme/assets`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn assets() -> Option<PathBuf> {
    let p = std::env::var_os("WALLORA_ASSETS").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Documents/reverse/wallpaper-engine/programme/assets")
    });
    p.is_dir().then_some(p)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out)
        } else if p.extension().is_some_and(|e| e == "vert") {
            out.push(p)
        }
    }
}

#[test]
fn every_application_shader() {
    let Some(root) = assets() else { return };
    let shaders = root.join("shaders");
    let mut verts = Vec::new();
    walk(&root, &mut verts);
    verts.sort();
    let (mut ok, mut failures) = (0, BTreeMap::<String, Vec<String>>::new());
    for v in &verts {
        let f = v.with_extension("frag");
        let Ok(fs) = std::fs::read_to_string(&f) else { continue };
        if v.components().any(|c| c.as_os_str() == "HLSL") {
            continue; // HLSL sources for the original renderer, not the shared dialect
        }
        let vs = std::fs::read_to_string(v).unwrap();
        let dir = v.parent().unwrap().to_path_buf();
        let include = |n: &str| {
            if n == "<require>LightingV1" {
                return Some(wallora_shaders::translate::REQUIRE_LIGHTING_V1.to_string());
            }
            std::fs::read_to_string(dir.join(n)).or_else(|_| std::fs::read_to_string(shaders.join(n))).ok()
        };
        match wallora_shaders::compile(&vs, &fs, &include, &BTreeMap::new()) {
            Ok(_) => ok += 1,
            Err(e) => {
                let first = e.lines().find(|l| l.contains("error") || l.contains("rror")).unwrap_or(e.lines().next().unwrap_or("")).trim().to_string();
                let key = first.chars().take(110).collect::<String>();
                failures.entry(key).or_default().push(v.strip_prefix(&root).unwrap().display().to_string());
            }
        }
    }
    let total = ok + failures.values().map(Vec::len).sum::<usize>();
    let mut groups: Vec<_> = failures.into_iter().collect();
    groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (msg, files) in groups.iter().take(25) {
        eprintln!("{:3} × {msg}\n      {}", files.len(), files.join("  "));
    }
    eprintln!("{ok}/{total} shader pairs compile");
    if std::env::var_os("WALLORA_SHADERS_STRICT").is_some() {
        assert_eq!(ok, total);
    }
}
