//! The colour picker: a window with the wallpaper's picture, where a click takes a colour.
//!
//! Opened from a colour setting of a wallpaper (the theme colour, for one): the picture is the
//! one the player saved of the whole scene, else the wallpaper's own still. The colour under
//! the pointer is shown while it moves; a click gives it to the setting and closes the window.
//! A mature wallpaper whose previews are blurred is shown blurred here too.

use crate::i18n::tr;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Longest side of the picture kept in memory: enough to aim at a detail, light to decode.
const MAX_SIDE: u32 = 2560;

/// Opens the picker over `parent`; `on_pick` is given the colour clicked on.
pub fn open(parent: Option<gtk::Window>, wallpaper: &Path, preview: Option<PathBuf>, blur: bool, on_pick: impl Fn(gdk::RGBA) + 'static) {
    let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
    picture.set_cursor_from_name(Some("crosshair"));
    let swatch = gtk::DrawingArea::builder().content_width(28).content_height(28).valign(gtk::Align::Center).build();
    let hex = gtk::Label::builder().label("").width_chars(8).xalign(0.0).css_classes(["monospace"]).build();
    let hint = gtk::Label::builder().label(tr("Chargement de l'image…")).xalign(0.0).hexpand(true).css_classes(["dim-label"]).build();
    let bottom = gtk::Box::builder().spacing(10).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
    bottom.append(&hint);
    bottom.append(&swatch);
    bottom.append(&hex);

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    body.append(&picture);
    body.append(&bottom);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&body));
    let window = adw::Window::builder().title(tr("Pipette")).default_width(960).default_height(620).modal(true).content(&toolbar).build();
    window.set_transient_for(parent.as_ref());

    // The colour under the pointer, drawn in the swatch.
    let shown = Rc::new(std::cell::Cell::new(None::<[u8; 3]>));
    let s = shown.clone();
    swatch.set_draw_func(move |_, cr, w, h| {
        let Some([r, g, b]) = s.get() else { return };
        cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
        cr.rectangle(0.0, 0.0, w as f64, h as f64);
        let _ = cr.fill();
    });

    // Esc closes the window without a colour.
    let keys = gtk::EventControllerKey::new();
    let w = window.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.present();

    // The picture, once loaded, and a click made before it was there: it is not lost, the
    // colour is taken as soon as the picture shows.
    type Loaded = Rc<std::cell::RefCell<Option<(Rc<image::RgbaImage>, (u32, u32))>>>;
    let loaded: Loaded = Rc::default();
    let pending = Rc::new(std::cell::Cell::new(None::<(f64, f64)>));
    let on_pick = Rc::new(on_pick);
    // The colour is taken on the press itself, not on the release: a release that never comes
    // (a pen lifted aside, the window manager taking the click to focus) cannot lose it.
    let pick = {
        let (loaded, picture, window, on_pick) = (loaded.clone(), picture.clone(), window.clone(), on_pick.clone());
        Rc::new(move |x: f64, y: f64| -> bool {
            let Some((image, size)) = loaded.borrow().clone() else { return false };
            let Some([r, g, b]) = colour_at(&image, size, (picture.width() as f64, picture.height() as f64), (x, y)) else { return false };
            on_pick(gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0));
            // Closed once the press is handled: its release does not reach the window below.
            let w = window.clone();
            glib::idle_add_local_once(move || w.close());
            true
        })
    };

    let motion = gtk::EventControllerMotion::new();
    let (l, pic, sw, lbl, sh) = (loaded.clone(), picture.clone(), swatch.clone(), hex.clone(), shown.clone());
    motion.connect_motion(move |_, x, y| {
        let Some((image, size)) = l.borrow().clone() else { return };
        let colour = colour_at(&image, size, (pic.width() as f64, pic.height() as f64), (x, y));
        sh.set(colour);
        lbl.set_label(&colour.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or_default());
        sw.queue_draw();
    });
    picture.add_controller(motion);

    let click = gtk::GestureClick::new();
    let (p, l, pend, h) = (pick.clone(), loaded.clone(), pending.clone(), hint.clone());
    click.connect_pressed(move |_, _, x, y| {
        if l.borrow().is_none() {
            pend.set(Some((x, y)));
            h.set_label(&tr("Chargement de l'image…"));
            return;
        }
        p(x, y);
    });
    picture.add_controller(click);

    let wallpaper = wallpaper.to_path_buf();
    glib::spawn_future_local(async move {
        let decoded = gio::spawn_blocking(move || load(&wallpaper, preview.as_deref(), blur)).await.ok().flatten();
        let Some(image) = decoded else {
            hint.set_label(&tr("Aperçu indisponible"));
            return;
        };
        hint.set_label(&tr("Clique sur l'image pour prendre sa couleur. Échap pour annuler."));
        let size = image.dimensions();
        picture.set_paintable(Some(&texture(&image)));
        *loaded.borrow_mut() = Some((Rc::new(image), size));
        if let Some((x, y)) = pending.take() {
            // The picture's place is known once it has been laid out.
            let pick = pick.clone();
            glib::idle_add_local_once(move || {
                pick(x, y);
            });
        }
    });
}

/// The picture to pick from: the scene the player saved, else the wallpaper's still; blurred
/// like the library's previews when asked. Decoded off the main thread.
fn load(wallpaper: &Path, preview: Option<&Path>, blur: bool) -> Option<image::RgbaImage> {
    let scene = wallora_desktop::scene_still::folder().and_then(|folder| wallora_desktop::scene_still::find_in(&folder, wallpaper)).map(|(path, _)| path);
    let image = [scene.as_deref(), preview].into_iter().flatten().find_map(|path| image::open(path).ok())?;
    let image = if image.width().max(image.height()) > MAX_SIDE { image.thumbnail(MAX_SIDE, MAX_SIDE) } else { image };
    let image = image.to_rgba8();
    Some(if blur { blurred(&image) } else { image })
}

/// The same blur as the library's previews: nothing of the picture can be made out, its
/// colours stay.
fn blurred(image: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    let side = 48;
    let (sw, sh) = if w >= h { (side, (side * h / w.max(1)).max(1)) } else { ((side * w / h.max(1)).max(1), side) };
    let soft = image::imageops::blur(&image::imageops::thumbnail(image, sw, sh), 3.5);
    image::imageops::resize(&soft, w, h, image::imageops::FilterType::Triangle)
}

fn texture(image: &image::RgbaImage) -> gdk::Texture {
    let (w, h) = image.dimensions();
    let bytes = glib::Bytes::from(image.as_raw().as_slice());
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4).upcast()
}

/// The colour of the picture under `at` (the widget's pixels), or None outside the picture.
fn colour_at(image: &image::RgbaImage, size: (u32, u32), area: (f64, f64), at: (f64, f64)) -> Option<[u8; 3]> {
    let (x, y) = pixel_at(area, size, at)?;
    let p = image.get_pixel(x, y).0;
    Some([p[0], p[1], p[2]])
}

/// The picture's pixel under `at`, the picture drawn as GTK's `ContentFit::Contain` draws it
/// (whole, proportions kept, centred); None in the bands around it.
fn pixel_at(area: (f64, f64), picture: (u32, u32), at: (f64, f64)) -> Option<(u32, u32)> {
    let [x0, y0, w, h] = crate::framing::shown_picture(area, picture);
    let (fx, fy) = ((at.0 - x0) / w, (at.1 - y0) / h);
    if !(0.0..1.0).contains(&fx) || !(0.0..1.0).contains(&fy) {
        return None;
    }
    let x = ((fx * picture.0 as f64) as u32).min(picture.0 - 1);
    let y = ((fy * picture.1 as f64) as u32).min(picture.1 - 1);
    Some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_lands_on_the_pixel_drawn_under_it() {
        // A 200×100 picture in a 400×400 area: drawn 400×200, 100 px of band above and below.
        assert_eq!(pixel_at((400.0, 400.0), (200, 100), (0.0, 100.0)), Some((0, 0)));
        assert_eq!(pixel_at((400.0, 400.0), (200, 100), (399.9, 299.9)), Some((199, 99)));
        assert_eq!(pixel_at((400.0, 400.0), (200, 100), (201.0, 200.0)), Some((100, 50)));
        assert_eq!(pixel_at((400.0, 400.0), (200, 100), (200.0, 50.0)), None, "the band above");
        assert_eq!(pixel_at((400.0, 400.0), (200, 100), (200.0, 350.0)), None, "the band below");
        // A portrait picture: bands left and right.
        assert_eq!(pixel_at((400.0, 200.0), (100, 200), (50.0, 100.0)), None);
        assert_eq!(pixel_at((400.0, 200.0), (100, 200), (150.0, 0.0)), Some((0, 0)));
    }

    #[test]
    fn the_colour_is_the_pixel_s_own() {
        let mut image = image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]));
        image.put_pixel(1, 0, image::Rgba([200, 100, 50, 255]));
        assert_eq!(colour_at(&image, (2, 1), (200.0, 100.0), (10.0, 50.0)), Some([10, 20, 30]));
        assert_eq!(colour_at(&image, (2, 1), (200.0, 100.0), (190.0, 50.0)), Some([200, 100, 50]));
    }

    #[test]
    fn a_blurred_picture_keeps_its_size_and_colours() {
        let image = image::RgbaImage::from_pixel(300, 200, image::Rgba([40, 160, 90, 255]));
        let soft = blurred(&image);
        assert_eq!(soft.dimensions(), (300, 200));
        let p = soft.get_pixel(150, 100).0;
        assert!(p[0].abs_diff(40) <= 2 && p[1].abs_diff(160) <= 2 && p[2].abs_diff(90) <= 2, "{p:?}");
    }
}
