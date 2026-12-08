fn main() {
    let p = std::env::args().nth(1).unwrap();
    let d = std::fs::read(&p).unwrap();
    match wallora_formats::mdl::Model::parse(&d) {
        Ok(m) => println!("OK meshes={} bones={:?}", m.meshes.len(), m.skeleton.as_ref().map(|s| s.bones.len())),
        Err(e) => println!("ERR: {e}"),
    }
}
