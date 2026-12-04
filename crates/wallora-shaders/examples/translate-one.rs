//! Prints the GLSL 450 produced for one shader pair, or the error. Usage: translate-one FILE.vert [COMBO=VALUE…]
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let v = PathBuf::from(args.next().expect("FILE.vert"));
    let combos: BTreeMap<String, i64> = args.filter_map(|a| a.split_once('=').map(|(k, x)| (k.into(), x.parse().unwrap()))).collect();
    // Engine shaders: next to the file, or in `$WALLORA_ASSETS` (the program's `assets` folder).
    let shaders = v
        .ancestors()
        .find(|a| a.join("shaders/common.h").is_file())
        .map(|a| a.join("shaders"))
        .or_else(|| std::env::var_os("WALLORA_ASSETS").map(|a| PathBuf::from(a).join("shaders")))
        .expect("engine shaders not found: set WALLORA_ASSETS");
    let dir = v.parent().unwrap().to_path_buf();
    let root = v.ancestors().find(|a| a.file_name().is_some_and(|n| n == "shaders")).map(PathBuf::from);
    let include = |n: &str| {
        if n == "<require>LightingV1" {
            return Some(wallora_shaders::translate::REQUIRE_LIGHTING_V1.to_string());
        }
        std::fs::read_to_string(dir.join(n))
            .or_else(|_| root.as_ref().map_or(Err(std::io::ErrorKind::NotFound.into()), |r| std::fs::read_to_string(r.join(n))))
            .or_else(|_| std::fs::read_to_string(shaders.join(n)))
            .ok()
    };
    let vs = std::fs::read_to_string(&v).unwrap();
    let fs = std::fs::read_to_string(v.with_extension("frag")).unwrap();
    match wallora_shaders::compile(&vs, &fs, &include, &combos) {
        Ok(p) => println!("// ---- vertex\n{}\n// ---- fragment\n{}", p.vertex.glsl, p.fragment.glsl),
        Err(e) => println!("{e}"),
    }
}
