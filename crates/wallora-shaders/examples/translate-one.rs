//! Prints the GLSL 450 produced for one shader pair, or the error. Usage: translate-one FILE.vert [COMBO=VALUE…]
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let v = PathBuf::from(args.next().expect("FILE.vert"));
    let combos: BTreeMap<String, i64> = args.filter_map(|a| a.split_once('=').map(|(k, x)| (k.into(), x.parse().unwrap()))).collect();
    let shaders = v.ancestors().find(|a| a.join("shaders/common.h").is_file()).unwrap().join("shaders");
    let dir = v.parent().unwrap().to_path_buf();
    let include = |n: &str| {
        if n == "<require>LightingV1" {
            return Some(wallora_shaders::translate::REQUIRE_LIGHTING_V1.to_string());
        }
        std::fs::read_to_string(dir.join(n)).or_else(|_| std::fs::read_to_string(shaders.join(n))).ok()
    };
    let vs = std::fs::read_to_string(&v).unwrap();
    let fs = std::fs::read_to_string(v.with_extension("frag")).unwrap();
    match wallora_shaders::compile(&vs, &fs, &include, &combos) {
        Ok(p) => println!("// ---- vertex\n{}\n// ---- fragment\n{}", p.vertex.glsl, p.fragment.glsl),
        Err(e) => println!("{e}"),
    }
}
