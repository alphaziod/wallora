//! `perspective: true` layers of an orthogonal scene. Wallpaper Engine draws such a layer
//! through a perspective camera fitted to the canvas: a layer that lies in the canvas plane
//! (no rotation about X or Y, no depth) lands exactly where the flat pass draws it, and one
//! that leaves the plane is seen in perspective — nearer is bigger. Wallora keeps the first
//! kind in the flat pass (effects and all) and draws the second kind in the perspective pass,
//! among the flat layers, in the scene's order.
//!
//! Every real wallpaper of the corpus has `perspective: true` layers in the canvas plane only,
//! so the camera itself is checked here on synthetic scenes against what the geometry predicts:
//! a canvas of 16×16 seen at 90° puts the camera 8 units in front of the canvas centre.

use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use wallora_render::{gpu_or_skip, Assets, Layers, Renderer};
use wallora_scene::{Scene, UserValues};

const SIZE: usize = 16;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A minimal raw 1×1 RGBA8 texture (`TEXV0005` + `TEXB0001`).
fn tex(pixel: [u8; 4]) -> Vec<u8> {
    let mut t = b"TEXV0005\0TEXI0001\0".to_vec();
    for word in [0u32, 0, 1, 1, 1, 1, 0] {
        t.extend(word.to_le_bytes());
    }
    t.extend(b"TEXB0001\0");
    for word in [1u32, 1, 1, 1, 4] {
        t.extend(word.to_le_bytes());
    }
    t.extend(pixel);
    t
}

/// A wallpaper of 16×16 whose objects are `objects`; every image layer named `red` or `blue`
/// (materials `models/red.json`, `models/blue.json`) goes through one shader that both the flat
/// pass and the perspective pass can drive.
fn wallpaper(root: &Path, name: &str, objects: &str, general: &str) -> Scene {
    scene_wallpaper(root, name, "", objects, general)
}

/// The same, with `top` between the scene's top-level fields (its camera, for one).
fn scene_wallpaper(root: &Path, name: &str, top: &str, objects: &str, general: &str) -> Scene {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("shaders")).unwrap();
    fs::create_dir_all(dir.join("materials")).unwrap();
    fs::create_dir_all(dir.join("models")).unwrap();
    for (file, data) in [
        ("models/red.json", r#"{"material":"materials/red.json"}"#.to_string()),
        ("models/blue.json", r#"{"material":"materials/blue.json"}"#.to_string()),
        ("materials/red.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["red"]}]}"#.to_string()),
        ("materials/blue.json", r#"{"passes":[{"blending":"normal","shader":"img","textures":["blue"]}]}"#.to_string()),
        ("shaders/img.vert", "
uniform mat4 g_ModelViewProjectionMatrix;
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
void main() { uv = a_TexCoord; gl_Position = mul(vec4(a_Position, 1.0), g_ModelViewProjectionMatrix); }
".to_string()),
        ("shaders/img.frag", "
varying vec2 uv;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv); }
".to_string()),
        // An effect of one pass that paints its own texture over the layer (effects are drawn
        // in clip space, with their own shaders).
        ("effect.json", r#"{"passes":[{"material":"fx.json"}]}"#.to_string()),
        ("fx.json", r#"{"passes":[{"blending":"normal","shader":"fx","textures":["blue"]}]}"#.to_string()),
        ("shaders/fx.vert", "
attribute vec3 a_Position;
attribute vec2 a_TexCoord;
varying vec2 uv;
void main() { uv = a_TexCoord; gl_Position = vec4(a_Position, 1.0); }
".to_string()),
        ("shaders/fx.frag", "
varying vec2 uv;
uniform sampler2D g_Texture0;
void main() { gl_FragColor = texSample2D(g_Texture0, uv); }
".to_string()),
    ] {
        fs::write(dir.join(file), data).unwrap();
    }
    fs::write(dir.join("materials/red.tex"), tex(RED)).unwrap();
    fs::write(dir.join("materials/blue.tex"), tex(BLUE)).unwrap();
    fs::write(dir.join("scene.json"), format!(r#"{{{top}"general":{{"orthogonalprojection":{{"width":16,"height":16}},"clearcolor":"0 0 0"{general}}},"objects":[{objects}]}}"#)).unwrap();
    serde_json::from_slice(&fs::read(dir.join("scene.json")).unwrap()).unwrap()
}

/// The frame of the wallpaper at the canvas size, and what the renderer thought of it.
fn frame(gpu: &wallora_render::Gpu, root: &Path, name: &str, scene: &Scene) -> Vec<u8> {
    let assets = Assets::open(root.join(name), None).unwrap();
    let layers = Layers::build(scene, &assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(gpu, Some(&assets));
    let (_, report) = renderer.render(&layers, SIZE as u32, SIZE as u32, 0.0);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.shader_refusals.is_empty(), "{:?}", report.shader_refusals);
    gpu.read_target(&renderer)
}

fn px(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
    let at = 4 * (y * SIZE + x);
    <[u8; 4]>::try_from(&frame[at..at + 4]).unwrap()
}

/// What the layer list reports as skipped: (name, reason) of each.
fn said(layers: &Layers) -> Vec<(&str, &str)> {
    layers.skipped.iter().map(|(name, why)| (name.as_str(), *why)).collect()
}

fn scratch(tag: &str) -> Scratch {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("wallora-persp-{tag}-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    Scratch(root)
}

/// A red layer of `size`×`size` centred on `origin` (space separated), with the extra fields.
fn layer(id: i64, origin: &str, size: usize, extra: &str) -> String {
    format!(r#"{{"id":{id},"image":"models/red.json","origin":"{origin}","size":"{size} {size}"{extra}}}"#)
}

#[test]
fn a_layer_in_the_canvas_plane_is_a_flat_layer() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("plane");
    // The same 8×8 layer in the middle, with and without the flag: the flag alone changes
    // nothing — every real wallpaper's `perspective: true` layer is of this kind.
    let plain = wallpaper(&root.0, "plain", &layer(1, "8 8 0", 8, ""), "");
    let flagged = wallpaper(&root.0, "flagged", &layer(1, "8 8 0", 8, r#","perspective":true"#), "");
    let (a, b) = (frame(&gpu, &root.0, "plain", &plain), frame(&gpu, &root.0, "flagged", &flagged));
    assert_eq!(a, b, "the flag alone must not move a pixel");
    assert_eq!(px(&a, 7, 7), RED);
    assert_eq!(px(&a, 0, 0), BLACK);
    // Off centre, turned about Z (a turn that stays in the plane), scaled: still a flat layer.
    let turned = wallpaper(&root.0, "turned", &layer(1, "5 11 0", 8, r#","angles":"0 0 1.5707963","scale":"0.5 1 1","perspective":true"#), "");
    let flat = wallpaper(&root.0, "flat", &layer(1, "5 11 0", 8, r#","angles":"0 0 1.5707963","scale":"0.5 1 1""#), "");
    assert_eq!(frame(&gpu, &root.0, "turned", &turned), frame(&gpu, &root.0, "flat", &flat));
    // A parent carrying the flag, its child in the plane: the child stays flat too.
    let parent = r#"{"id":2,"name":"group","perspective":true,"origin":"0 0 0"},"#;
    let under = wallpaper(&root.0, "under", &format!(r#"{parent}{}"#, layer(1, "8 8 0", 8, r#","parent":2"#)), "");
    assert_eq!(frame(&gpu, &root.0, "under", &under), a, "a child in the plane under a flagged parent");
}

#[test]
fn a_layer_out_of_the_canvas_plane_is_seen_in_perspective() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("depth");
    // Camera 8 units in front of the canvas (90° over 16). A layer 4 units nearer is seen
    // twice as large: the 8×8 layer covers the canvas.
    let near = wallpaper(&root.0, "near", &layer(1, "8 8 4", 8, r#","perspective":true"#), "");
    let f = frame(&gpu, &root.0, "near", &near);
    for y in 0..SIZE {
        for x in 0..SIZE {
            assert_eq!(px(&f, x, y), RED, "nearer, pixel ({x},{y})");
        }
    }
    // 8 units behind the canvas plane (twice as far): half the size, 4×4 in the middle.
    let far = wallpaper(&root.0, "far", &layer(1, "8 8 -8", 8, r#","perspective":true"#), "");
    let f = frame(&gpu, &root.0, "far", &far);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if (6..10).contains(&x) && (6..10).contains(&y) { RED } else { BLACK };
            assert_eq!(px(&f, x, y), expected, "farther, pixel ({x},{y})");
        }
    }
    // Nearer and off centre: the picture grows away from the canvas centre, which stays put —
    // a layer centred 4 units left of it has its centre twice as far left when it comes nearer
    // (on the canvas's left edge) and is twice as wide: it covers the canvas's left half.
    let aside = wallpaper(&root.0, "aside", &layer(1, "4 8 4", 8, r#","perspective":true"#), "");
    let f = frame(&gpu, &root.0, "aside", &aside);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if x < 8 { RED } else { BLACK };
            assert_eq!(px(&f, x, y), expected, "nearer aside, pixel ({x},{y})");
        }
    }
    // The depth may come from a parent: the flagged child moves with it.
    let under = wallpaper(&root.0, "under", &format!(r#"{{"id":2,"name":"group","perspective":true,"origin":"0 0 4"}},{}"#, layer(1, "8 8 0", 8, r#","parent":2"#)), "");
    assert_eq!(frame(&gpu, &root.0, "under", &under), frame(&gpu, &root.0, "near", &near));
    // Without the flag the same depth is ignored: the flat pass knows no Z.
    let unflagged = wallpaper(&root.0, "unflagged", &layer(1, "8 8 4", 8, ""), "");
    let f = frame(&gpu, &root.0, "unflagged", &unflagged);
    assert_eq!(px(&f, 7, 7), RED);
    assert_eq!(px(&f, 0, 0), BLACK, "a layer the engine would draw in perspective stays flat without the flag");
}

#[test]
fn the_camera_follows_the_fields_of_view() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("fov");
    // 60° over 16: the camera is 8 / tan 30° = 13.856 units in front, so 4 units nearer the
    // layer is 13.856 / 9.856 = 1.406 times as large (5.62 either side of the centre, over
    // 2.38..13.62: the pixels 2..13) — where the 90° camera makes it twice as large, filling
    // the canvas.
    let near = wallpaper(&root.0, "near", &layer(1, "8 8 4", 8, r#","perspective":true"#), r#","perspectiveoverridefov":60.0"#);
    let f = frame(&gpu, &root.0, "near", &near);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let expected = if (2..=13).contains(&x) && (2..=13).contains(&y) { RED } else { BLACK };
            assert_eq!(px(&f, x, y), expected, "60°, pixel ({x},{y})");
        }
    }
    // The scene's own camera and zoom do not move it: the flat pass draws the canvas as it
    // is, and a perspective layer of the same scene has to land on the same canvas.
    let eye = scene_wallpaper(&root.0, "eye", r#""camera":{"eye":"0 -80 0","center":"0 -80 -1","up":"0 1 0"},"#, &layer(1, "8 8 0", 8, r#","perspective":true"#), r#","zoom":2.0"#);
    let plain = wallpaper(&root.0, "plain", &layer(1, "8 8 0", 8, ""), "");
    assert_eq!(frame(&gpu, &root.0, "eye", &eye), frame(&gpu, &root.0, "plain", &plain));
}

/// The lowest and the highest row holding any red pixel.
fn red_rows(f: &[u8]) -> (usize, usize) {
    let rows: Vec<usize> = (0..SIZE).filter(|&y| (0..SIZE).any(|x| px(f, x, y) == RED)).collect();
    (*rows.first().unwrap(), *rows.last().unwrap())
}

/// The engine shaders (`shaders/genericimage4.*`) come from the Wallpaper Engine assets.
fn we_assets() -> Option<PathBuf> {
    let path = std::env::var_os("WALLORA_ASSETS").map(PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".local/share/wallora/assets")));
    path.filter(|p| p.join("shaders/genericimage4.vert").is_file())
}

/// The material every `perspective: true` image layer of the corpus uses: the engine's own
/// image shader, translucent, no depth test.
const ENGINE_MATERIAL: &str = r#"{"passes":[{"blending":"translucent","combos":{},"cullmode":"nocull","depthtest":"disabled","depthwrite":"disabled","shader":"genericimage4","textures":["red"]}]}"#;

/// The frame of the wallpaper `name` with the engine's image material on its red layer.
fn engine_frame(root: &Path, gpu: &wallora_render::Gpu, shared: &Path, name: &str, scene: &Scene) -> Vec<u8> {
    fs::write(root.join(name).join("materials/red.json"), ENGINE_MATERIAL).unwrap();
    let assets = Assets::open(root.join(name), Some(shared.to_path_buf())).unwrap();
    let layers = Layers::build(scene, &assets, &UserValues::new(), 0.0);
    let mut renderer = Renderer::new(gpu, Some(&assets));
    let (_, report) = renderer.render(&layers, SIZE as u32, SIZE as u32, 0.0);
    let (errors, refusals) = (report.errors.clone(), report.shader_refusals.clone());
    let f = gpu.read_target(&renderer);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(refusals.is_empty(), "{refusals:?}");
    f
}

#[test]
fn the_engines_own_image_material_draws_a_perspective_layer() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let Some(shared) = we_assets() else {
        eprintln!("skipping: Wallpaper Engine assets are unavailable (need shaders/genericimage4.*)");
        return;
    };
    let root = scratch("engine");
    // The engine's image shader takes the layer's tint from `g_Color4`: the 3D pass used not
    // to give it, and a layer it drew with this material was transparent.
    let scene = wallpaper(&root.0, "engine", &layer(1, "8 8 4", 8, r#","perspective":true"#), "");
    let f = engine_frame(&root.0, &gpu, &shared, "engine", &scene);
    for y in 0..SIZE {
        for x in 0..SIZE {
            assert_eq!(px(&f, x, y), RED, "the engine's material, pixel ({x},{y})");
        }
    }
}

#[test]
fn an_image_layer_of_a_3d_scene_is_drawn_with_the_engines_image_material() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let Some(shared) = we_assets() else {
        eprintln!("skipping: Wallpaper Engine assets are unavailable (need shaders/genericimage4.*)");
        return;
    };
    let root = scratch("engine3d");
    // A 3D scene (no orthogonal projection): a camera 8 units in front of the canvas centre
    // at 90° sees 16 units of the canvas plane in height, so the 8×8 layer on it covers the
    // middle half of the height.
    scene_wallpaper(&root.0, "scene3d", r#""camera":{"eye":"8 8 8","center":"8 8 0","up":"0 1 0"},"#, &layer(1, "8 8 0", 8, ""), r#","fov":90.0"#);
    // No orthogonal projection: the general block only holds the field of view.
    let file = root.0.join("scene3d/scene.json");
    fs::write(&file, fs::read_to_string(&file).unwrap().replace("\"orthogonalprojection\":{\"width\":16,\"height\":16},", "")).unwrap();
    let scene: Scene = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let f = engine_frame(&root.0, &gpu, &shared, "scene3d", &scene);
    // The layer's width follows the camera's aspect, which a scene without orthogonal
    // projection takes from the 1920×1080 fallback canvas (not checked against the engine): it
    // is only required to be one run of pixels centred on the canvas.
    for y in 0..SIZE {
        let xs: Vec<usize> = (0..SIZE).filter(|&x| px(&f, x, y) != BLACK).collect();
        if (4..12).contains(&y) {
            assert!(xs.len() >= 2, "3D scene, row {y} shows nothing of the layer");
            assert!(xs.iter().all(|&x| px(&f, x, y) == RED), "3D scene, row {y} is not purely red");
            assert_eq!(xs[xs.len() - 1] - xs[0] + 1, xs.len(), "3D scene, row {y} is not one run: {xs:?}");
            assert_eq!(xs[0] + xs[xs.len() - 1], SIZE - 1, "3D scene, row {y} is not centred: {xs:?}");
        } else {
            assert!(xs.is_empty(), "3D scene, row {y} shows {xs:?} outside the layer");
        }
    }
}

/// The red layer's row at the bottom of its picture and at its top, as (leftmost, rightmost) red
/// columns of the lowest and the highest row holding any.
fn bottom_and_top_rows(f: &[u8]) -> ((usize, usize), (usize, usize)) {
    let span = |y: usize| {
        let xs: Vec<usize> = (0..SIZE).filter(|&x| px(f, x, y) == RED).collect();
        (*xs.first().unwrap(), *xs.last().unwrap())
    };
    let rows: Vec<usize> = (0..SIZE).filter(|&y| (0..SIZE).any(|x| px(f, x, y) == RED)).collect();
    (span(*rows.last().unwrap()), span(*rows.first().unwrap()))
}

#[test]
fn a_layer_turned_out_of_the_plane_is_foreshortened() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("turn");
    // A 16×16 layer turned 35° about X: the edge that left the canvas plane away from the
    // camera is seen shorter than the one that came nearer, and the picture is lower than
    // the square the flat pass would draw. Which edge narrows follows the sign of the turn.
    // The sign pinned here is the right-handed one the engine side already turns its models
    // with (`scene3d::rotation`): Wallpaper Engine's own is not verified — no wallpaper of
    // the corpus turns a `perspective` layer.
    let shot = |name: &str, angle: &str| {
        let s = wallpaper(&root.0, name, &layer(1, "8 8 0", 16, &format!(r#","angles":"{angle} 0 0","perspective":true"#)), "");
        frame(&gpu, &root.0, name, &s)
    };
    let flat = wallpaper(&root.0, "flat", &layer(1, "8 8 0", 16, ""), "");
    assert_eq!(px(&frame(&gpu, &root.0, "flat", &flat), 0, 0), RED, "unturned, the layer covers the canvas");
    let (positive, negative) = (shot("positive", "0.6109"), shot("negative", "-0.6109"));
    assert_ne!(positive, negative);
    let width = |r: (usize, usize)| r.1 - r.0;
    // Rows count from the top of the frame. Turned +35°, the layer's low edge went away from
    // the camera: it sits 3.84 above the canvas's bottom (8 − 8 cos 35° × 8 / (8 + 8 sin 35°)),
    // rows 0..11 in the frame, and is seen 0.636 times as wide; the high edge came nearer,
    // beyond the canvas (23.4), and fills the frame's top.
    let ((p_low, p_high), (n_low, n_high)) = (bottom_and_top_rows(&positive), bottom_and_top_rows(&negative));
    assert!(width(p_low) + 2 < width(p_high), "turned +35°: the low edge {p_low:?} is shorter than the high one {p_high:?}");
    assert!(width(n_high) + 2 < width(n_low), "turned −35°: the high edge {n_high:?} is shorter than the low one {n_low:?}");
    assert_eq!(red_rows(&positive), (0, 11), "turned +35°: the red rows");
    assert_eq!(red_rows(&negative), (4, 15), "turned −35°: the red rows");
    assert_eq!((width(p_low), width(p_high)), (width(n_high), width(n_low)), "both turns foreshorten alike");
    // The centre of the layer does not move: the middle column is red on the middle row.
    assert_eq!(px(&positive, 8, 8), RED);
    assert_eq!(px(&negative, 8, 8), RED);
}

#[test]
fn perspective_layers_stand_among_the_flat_ones_in_the_scene_order() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("order");
    let red_near = layer(1, "8 8 4", 8, r#","perspective":true"#);
    let blue_flat = r#"{"id":2,"image":"models/blue.json","origin":"8 8 0","size":"4 4"}"#;
    // The flat blue layer comes after the perspective red one in the scene: it is drawn over
    // it, as any later layer is.
    let over = wallpaper(&root.0, "over", &format!("{red_near},{blue_flat}"), "");
    let f = frame(&gpu, &root.0, "over", &over);
    assert_eq!(px(&f, 8, 8), BLUE, "the later flat layer covers the perspective one");
    assert_eq!(px(&f, 0, 0), RED, "the perspective one still covers its part of the canvas");
    // And before it: the perspective red layer, drawn later, covers the flat blue one.
    let under = wallpaper(&root.0, "under", &format!("{blue_flat},{red_near}"), "");
    assert_eq!(px(&frame(&gpu, &root.0, "under", &under), 8, 8), RED);
}

#[test]
fn a_far_perspective_layer_drawn_later_stays_behind_a_near_one() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("slices");
    // Two perspective layers cut into two slices by a flat layer between them: the near red one
    // is drawn first, the far blue one after the flat layer. Each slice used to start from a
    // cleared depth buffer, so the far one drew over the near one.
    let red_near = layer(1, "8 8 4", 8, r#","perspective":true"#);
    let blue_flat = r#"{"id":2,"image":"models/blue.json","origin":"8 8 0","size":"2 2"}"#;
    let blue_far = r#"{"id":3,"image":"models/blue.json","origin":"2 14 -8","size":"4 4","perspective":true}"#;
    let scene = wallpaper(&root.0, "slices", &format!("{red_near},{blue_flat},{blue_far}"), "");
    let f = frame(&gpu, &root.0, "slices", &scene);
    for y in 0..SIZE {
        for x in 0..SIZE {
            // The near red layer covers the canvas; only the flat blue layer, drawn over it in
            // the flat pass, shows.
            let on_flat = (7..9).contains(&x) && (7..9).contains(&y);
            let expected = if on_flat { BLUE } else { RED };
            assert_eq!(px(&f, x, y), expected, "far layer over the near one, pixel ({x},{y})");
        }
    }
}

#[test]
fn a_translucent_perspective_layer_keeps_its_place_too() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("translucent");
    // The engine's image materials are translucent (`genericimage4`): a perspective layer's
    // place among the others must not depend on how it is blended.
    let red_near = layer(1, "8 8 4", 8, r#","perspective":true"#);
    let blue_flat = r#"{"id":2,"image":"models/blue.json","origin":"8 8 0","size":"2 2"}"#;
    // Far from the camera, so half its size, towards the top-left corner: away from the flat
    // layer. Opaque, while the red one is translucent.
    let blue_far = r#"{"id":3,"image":"models/blue.json","origin":"2 14 -8","size":"4 4","perspective":true}"#;
    let scene = wallpaper(&root.0, "translucent", &format!("{red_near},{blue_flat},{blue_far}"), "");
    fs::write(root.0.join("translucent/materials/red.json"), r#"{"passes":[{"blending":"translucent","shader":"img","textures":["red"]}]}"#).unwrap();
    let f = frame(&gpu, &root.0, "translucent", &scene);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let on = |x0: usize, y0: usize| (x0..x0 + 2).contains(&x) && (y0..y0 + 2).contains(&y);
            let expected = if on(7, 7) || on(4, 4) { BLUE } else { RED };
            assert_eq!(px(&f, x, y), expected, "translucent perspective layer, pixel ({x},{y})");
        }
    }
}

#[test]
fn a_perspective_layer_the_pass_cannot_draw_stays_a_flat_layer() {
    // No image model to draw: the perspective pass cannot take the layer, so it must not leave
    // the flat pass either — it is reported there, as any layer is. (Checked without a GPU:
    // only the layer list matters.)
    let root = scratch("missing");
    let scene = wallpaper(&root.0, "missing", r#"{"id":1,"image":"models/missing.json","origin":"8 8 4","size":"8 8","perspective":true}"#, "");
    let assets = Assets::open(root.0.join("missing"), None).unwrap();
    let layers = Layers::build(&scene, &assets, &UserValues::new(), 0.0);
    assert_eq!(said(&layers), vec![("", "image model missing")], "the layer is reported, not dropped in silence");
    assert!(layers.scene3d.is_none(), "nothing went to the perspective pass");
    // Without the flag the flat pass says the same thing about it.
    let plain = wallpaper(&root.0, "plain", r#"{"id":1,"image":"models/missing.json","origin":"8 8 4","size":"8 8"}"#, "");
    let assets = Assets::open(root.0.join("plain"), None).unwrap();
    assert_eq!(said(&Layers::build(&plain, &assets, &UserValues::new(), 0.0)), said(&layers));
}

#[test]
fn a_perspective_layer_with_effects_keeps_its_flat_rendering() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let root = scratch("effects");
    // The perspective pass draws raw textures: a layer out of the plane whose effects the
    // flat pass applies is left to the flat pass (drawn flat, effects on), never dropped.
    let effects = r#","effects":[{"file":"effect.json"}]"#;
    let with = wallpaper(&root.0, "with", &layer(1, "8 8 4", 8, &format!(r#","perspective":true{effects}"#)), "");
    let same = wallpaper(&root.0, "same", &layer(1, "8 8 4", 8, effects), "");
    let f = frame(&gpu, &root.0, "with", &with);
    assert_eq!(f, frame(&gpu, &root.0, "same", &same), "with effects, the flag changes nothing");
    assert_eq!(px(&f, 7, 7), BLUE, "the layer is drawn, with its effect");
    assert_eq!(px(&f, 0, 0), BLACK);
}
