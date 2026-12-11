//! No downloaded wallpaper or user session needed.
use std::fs;
use std::path::PathBuf;
use wallora_render::{Assets, Cache, Layers};
use wallora_scene::{Scene, UserValues};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("wallora-web-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self, file: &str) -> std::io::Result<Assets> {
        fs::write(self.0.join("project.json"), serde_json::json!({"type":"Web","file":file}).to_string())?;
        Assets::for_wallpaper(&self.0, None)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn web_entries_must_be_local_html_inside_the_project() {
    let dir = Fixture::new("paths");
    let other = Fixture::new("other");
    fs::write(other.0.join("outside.html"), "").unwrap();
    std::os::unix::fs::symlink(other.0.join("outside.html"), dir.0.join("escape.html")).unwrap();
    fs::write(dir.0.join("script.js"), "").unwrap();
    for file in ["../outside.html", "escape.html", "missing.html", "https://example.invalid/", "script.js", ""] {
        assert!(dir.open(file).is_err(), "{file}");
    }
}

#[test]
#[ignore = "requires Bubblewrap, Xvfb, Python GI, Cairo and WebKitGTK 4.1"]
fn isolated_html_loads_local_resources_and_updates_the_live_texture() {
    let dir = Fixture::new("live");
    fs::create_dir(dir.0.join("site")).unwrap();
    fs::write(dir.0.join("site/page test.html"), r#"<link rel="stylesheet" href="style.css"><body>
        <script>setTimeout(() => document.body.style.background = '#20ff10', 1000)</script>"#).unwrap();
    fs::write(dir.0.join("site/style.css"), "body{background:#ff1020}").unwrap();
    let assets = dir.open("site/page test.html").unwrap();
    let scene: Scene = serde_json::from_slice(&assets.get("scene.json").unwrap()).unwrap();
    let mut cache = Cache::live();
    let mut read = || {
        let layers = Layers::build_with(&scene, &assets, &UserValues::new(), 0.0, &mut cache);
        assert_eq!(layers.quads.len(), 1);
        assert_eq!((layers.width, layers.height), (1280, 720));
        layers.images[0].rgba[..4].to_vec()
    };
    assert_eq!(read(), [255, 16, 32, 255]);
    for _ in 0..60 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if read() == [32, 255, 16, 255] { return; }
    }
    panic!("the script did not update the live texture");
}
