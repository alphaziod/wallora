//! The framing view: the part of a wallpaper's picture that a screen shows.
//!
//! One image of the whole wallpaper is shown (the first one of the `wallora-play` stream:
//! the preview process then stops, so that it does not take the GPU from the wallpaper
//! playing) and the zone the screen really shows is drawn on top of it: the user moves it and
//! resizes it with the mouse, and the caller is told about every change.
//!
//! What a frame may show is `wallora_scene::framing`'s business (the screen's proportions
//! kept, the picture never left, never bigger than the largest rectangle, never smaller than
//! a `MAX_ZOOM` one). This module only does the geometry of the interface — pixels and
//! fractions, handles, dragging, resizing — and always goes through `fit`, `frame_of` and
//! `crop` for the rules themselves.

use adw::prelude::*;
use crate::i18n::{tr, trf};
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use wallora_scene::framing::{Frame, crop, fit, frame_of, largest};

/// The application's dark background (see the palette in `main.rs`).
const BACKDROP: (f64, f64, f64) = (0.047, 0.051, 0.063);
/// The application's accent colour.
const ACCENT: (f64, f64, f64) = (0.353, 0.690, 0.949);
/// How dark the veil over what the screen does not show is.
const VEIL: f64 = 0.55;
/// The size of a handle, in pixels: how close the pointer has to be to take hold of it.
const GRIP: f64 = 12.0;
/// How far the pointer has to move before a press becomes a drag.
const DRAG_START: f64 = 2.0;
/// How much one step of the wheel zooms.
const WHEEL: f32 = 1.1;
/// The width of the streamed frames: enough to see, small enough to stay cheap.
const STREAM_WIDTH: u32 = 640;
/// How many frames a second the preview asks for.
const STREAM_FPS: u32 = 20;
/// The images shown before the preview stops: one second of the wallpaper.
const SHOWN_IMAGES: u32 = STREAM_FPS;
/// How long the picture of the scene the player is saving is waited for before a preview of our
/// own is started.
const SCENE_WAIT: Duration = Duration::from_secs(3);
/// How often the main thread looks at the image the reader thread is waiting with.
const TICK: Duration = Duration::from_millis(25);
/// The most bytes a streamed frame may take: a stream that asks for more is not one that can
/// be shown (a header is not to be trusted with the size of an allocation).
const MAX_FRAME: usize = 64 << 20;

/// A rectangle in the widget's pixels: left, top, width, height.
type Pixels = [f64; 4];
/// A rectangle in the picture's fractions: left, top, width, height.
type Fractions = [f32; 4];

// ---------- the geometry, without any widget ----------

/// Where the picture is drawn in the widget, in pixels: the whole picture, never cut, its
/// proportions kept and centred.
///
/// The same computation as GTK's `ContentFit::Contain`, so that the zone drawn on top sits
/// exactly on the picture.
pub(crate) fn shown_picture(area: (f64, f64), picture: (u32, u32)) -> Pixels {
    let (w, h) = (area.0.max(1.0), area.1.max(1.0));
    let (pw, ph) = (picture.0.max(1) as f64, picture.1.max(1) as f64);
    let ratio = pw / ph;
    let (dw, dh) = if ratio > w / h { (w, w / ratio) } else { (h * ratio, h) };
    // GTK rounds the drawn size up and the offsets down.
    let (dw, dh) = (dw.ceil(), dh.ceil());
    [((w - dw) / 2.0).floor(), ((h - dh) / 2.0).floor(), dw, dh]
}

/// A rectangle of the picture, in the widget's pixels.
fn to_pixels(rect: Fractions, image: Pixels) -> Pixels {
    [
        image[0] + rect[0] as f64 * image[2],
        image[1] + rect[1] as f64 * image[3],
        rect[2] as f64 * image[2],
        rect[3] as f64 * image[3],
    ]
}

/// A rectangle of the widget, in the picture's fractions.
fn to_fractions(rect: Pixels, image: Pixels) -> Fractions {
    [
        ((rect[0] - image[0]) / image[2]) as f32,
        ((rect[1] - image[1]) / image[3]) as f32,
        (rect[2] / image[2]) as f32,
        (rect[3] / image[3]) as f32,
    ]
}

/// The eight handles of the zone: the four corners and the four middles of the sides.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Handle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

/// The handles, in the order they are looked for: the corners come first, so that a pointer
/// on a corner takes the corner and not one of the two sides.
const HANDLES: [Handle; 8] = [Handle::Nw, Handle::Ne, Handle::Se, Handle::Sw, Handle::N, Handle::E, Handle::S, Handle::W];

/// Where a handle sits on the zone, in the widget's pixels.
fn handle_at(zone: Pixels, handle: Handle) -> (f64, f64) {
    let [x, y, w, h] = zone;
    match handle {
        Handle::Nw => (x, y),
        Handle::N => (x + w / 2.0, y),
        Handle::Ne => (x + w, y),
        Handle::E => (x + w, y + h / 2.0),
        Handle::Se => (x + w, y + h),
        Handle::S => (x + w / 2.0, y + h),
        Handle::Sw => (x, y + h),
        Handle::W => (x, y + h / 2.0),
    }
}

/// What the pointer takes hold of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    /// A handle: the zone is resized.
    Handle(Handle),
    /// The zone itself: it is moved.
    Move,
    /// Nothing: the pointer is outside the zone.
    Outside,
}

/// What the pointer at `pointer` (the widget's pixels) takes hold of.
///
/// The border of the zone belongs to the zone: a pointer on it, away from the handles, moves
/// the zone.
fn hit(zone: Pixels, pointer: (f64, f64)) -> Hit {
    for handle in HANDLES {
        let (hx, hy) = handle_at(zone, handle);
        if (pointer.0 - hx).abs() <= GRIP / 2.0 && (pointer.1 - hy).abs() <= GRIP / 2.0 {
            return Hit::Handle(handle);
        }
    }
    let [x, y, w, h] = zone;
    if pointer.0 >= x && pointer.0 <= x + w && pointer.1 >= y && pointer.1 <= y + h {
        Hit::Move
    } else {
        Hit::Outside
    }
}

/// Whether a press becomes a drag: the pointer has to move at least `DRAG_START` away from
/// where it was pressed, so that a hand that shakes does not move the zone.
fn starts_dragging(press: (f64, f64), at: (f64, f64)) -> bool {
    (at.0 - press.0).abs() >= DRAG_START || (at.1 - press.1).abs() >= DRAG_START
}

/// How far from the middle a zone may be and still be the centred one: the rounding of the
/// fractions, nothing a user can see.
const CENTRED: f32 = 1e-6;

/// The frame a zone gives.
///
/// The centred frame itself when the zone is the centred one: a zone the user put back in the
/// middle must not be kept as a framing. It has to be looked at on the zone and not on the frame
/// `frame_of` gives: `fit` rounds the zone by one unit in the last place, and `frame_of` turns
/// that into a frame that is not the default one (a zone as wide as the picture gives `x = 0`).
fn frame_for(picture: (u32, u32), screen: (u32, u32), rect: Fractions) -> Frame {
    let centred = crop(picture, screen, Frame::CENTRED);
    let is_centred = rect.iter().zip(centred.iter()).all(|(a, b)| (a - b).abs() <= CENTRED);
    if is_centred { Frame::CENTRED } else { frame_of(picture, screen, rect) }
}

/// The zone after the pointer moved: it follows the pointer and stays in the picture.
fn dragged(picture: (u32, u32), screen: (u32, u32), start: Fractions, delta: (f64, f64)) -> Fractions {
    let [l, t, w, h] = start;
    let l = (l as f64 + delta.0).clamp(0.0, (1.0 - w as f64).max(0.0));
    let t = (t as f64 + delta.1).clamp(0.0, (1.0 - h as f64).max(0.0));
    fit(picture, screen, [l as f32, t as f32, w, h])
}

/// The zone after a handle was dragged: the screen's proportions are kept, and the corner or
/// the side opposite the handle stays where it was.
fn resized(picture: (u32, u32), screen: (u32, u32), start: Fractions, handle: Handle, pointer: (f64, f64)) -> Fractions {
    let (lw, lh) = largest(picture, screen);
    // The width of a unit of height: the screen's proportions, in the picture's fractions.
    let k = lw as f64 / lh as f64;
    let [l, t, w, h] = start.map(|v| v as f64);
    // The point that does not move: the opposite corner, or the middle of the opposite side.
    let (ax, ay) = match handle {
        Handle::Nw => (l + w, t + h),
        Handle::N => (l + w / 2.0, t + h),
        Handle::Ne => (l, t + h),
        Handle::E => (l, t + h / 2.0),
        Handle::Se => (l, t),
        Handle::S => (l + w / 2.0, t),
        Handle::Sw => (l + w, t),
        Handle::W => (l + w, t + h / 2.0),
    };
    let rect = match handle {
        Handle::Nw | Handle::Ne | Handle::Se | Handle::Sw => {
            // A corner: the far corner follows the pointer, on the line the screen's
            // proportions draw (the width is k times the height).
            let (sx, sy) = match handle {
                Handle::Nw => (-1.0, -1.0),
                Handle::Ne => (1.0, -1.0),
                Handle::Se => (1.0, 1.0),
                _ => (-1.0, 1.0),
            };
            let (dx, dy) = (sx * k, sy);
            let (vx, vy) = (pointer.0 - ax, pointer.1 - ay);
            let s = (vx * dx + vy * dy) / (dx * dx + dy * dy);
            let (qx, qy) = (ax + s * dx, ay + s * dy);
            [ax.min(qx), ay.min(qy), (qx - ax).abs(), (qy - ay).abs()]
        }
        Handle::E | Handle::W => {
            // A side: the pointer gives the new width, the height follows.
            let w2 = (pointer.0 - ax).abs();
            let h2 = w2 / k;
            [ax.min(pointer.0), ay - h2 / 2.0, w2, h2]
        }
        Handle::N | Handle::S => {
            let h2 = (pointer.1 - ay).abs();
            let w2 = h2 * k;
            [ax - w2 / 2.0, ay.min(pointer.1), w2, h2]
        }
    };
    fit(picture, screen, rect.map(|v| v as f32))
}

/// The zone after the wheel: the point under the pointer stays under the pointer.
fn zoomed(picture: (u32, u32), screen: (u32, u32), start: Fractions, pointer: (f64, f64), factor: f32) -> Fractions {
    let (lw, lh) = largest(picture, screen);
    let [l, t, w, h] = start;
    let zoom = ((lw / w) * factor).clamp(1.0, Frame::MAX_ZOOM);
    let (w2, h2) = (lw / zoom, lh / zoom);
    // Where the pointer is in the zone, so that it stays there.
    let rx = ((pointer.0 - l as f64) / w as f64).clamp(0.0, 1.0);
    let ry = ((pointer.1 - t as f64) / h as f64).clamp(0.0, 1.0);
    fit(picture, screen, [(pointer.0 - rx * w2 as f64) as f32, (pointer.1 - ry * h2 as f64) as f32, w2, h2])
}

// ---------- the view ----------

/// The framing view: the live wallpaper and the zone the screen shows.
pub struct FramingView {
    inner: Rc<Inner>,
}

impl FramingView {
    /// `wallpaper`: the wallpaper's own folder; `screen`: the screen's real pixels, as it
    /// shows them (the zone keeps their proportions); `frame`: what the screen shows now;
    /// `on_change`: called on the main thread with the new framing every time the user
    /// moves or resizes the zone.
    pub fn new(wallpaper: &Path, screen: (u32, u32), frame: Frame, on_change: impl Fn(Frame) + 'static) -> Self {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .build();
        let area = gtk::DrawingArea::builder().halign(gtk::Align::Fill).valign(gtk::Align::Fill).build();
        // The overlay takes its size from its main child: an empty box, because the picture's
        // own size is the whole picture and would blow the layout up.
        let spacer = gtk::Box::builder().halign(gtk::Align::Fill).valign(gtk::Align::Fill).build();
        spacer.set_size_request(360, 520);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&spacer));
        overlay.add_overlay(&picture);
        // The zone is drawn over the picture: it is the last child of the overlay.
        overlay.add_overlay(&area);

        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, Frame::MAX_ZOOM as f64, 0.1);
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        scale.set_hexpand(true);
        scale.set_value(frame.zoom as f64);
        scale.set_tooltip_text(Some(&tr("Zoom : la taille de la zone")));
        let reset = gtk::Button::builder().label(tr("Réinitialiser")).css_classes(["flat"]).build();
        let info = gtk::Label::builder().xalign(0.0).css_classes(["dim-label", "caption"]).build();

        let controls = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(8).build();
        controls.append(&gtk::Label::builder().label(tr("Zoom")).css_classes(["dim-label"]).build());
        controls.append(&scale);
        controls.append(&reset);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(8).margin_bottom(8).margin_start(8).margin_end(8).build();
        root.append(&overlay);
        root.append(&controls);
        root.append(&info);

        let inner = Rc::new(Inner {
            wallpaper: wallpaper.to_path_buf(),
            screen,
            state: RefCell::new(State { frame: frame.usable(), picture: None, pointer: (0.0, 0.0), press: None, drag: None, quiet: false }),
            ui: Ui { root, picture, area, scale, reset, info },
            on_change: Box::new(on_change),
            pipe: Arc::new(Pipe::new()),
            child: RefCell::new(None),
            fallback: Cell::new(false),
            shown: Cell::new(0),
            tick: RefCell::new(None),
            waiting: Cell::new(None),
        });
        connect(&inner);
        inner.information();
        // The picture of the whole scene the player saved is shown at once. The player may be
        // loading this very wallpaper now (it was just applied): its picture is waited for a
        // moment before a preview of our own is started — a second player loading the same
        // scene took two seconds to show anything, and slowed the real one down.
        if !inner.show_scene() {
            inner.waiting.set(Some(Instant::now()));
        }

        // The timer that brings the waiting image to the screen, and the still picture when
        // the stream cannot be read. The reader thread never touches a widget: it leaves the
        // image in the shared place and waits for the main thread to take it.
        let weak = Rc::downgrade(&inner);
        let tick = glib::timeout_add_local(TICK, move || {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            inner.tick();
            glib::ControlFlow::Continue
        });
        *inner.tick.borrow_mut() = Some(tick);

        FramingView { inner }
    }

    /// The whole view (the preview and the commands), to be put in a page or a window.
    pub fn widget(&self) -> gtk::Widget {
        self.inner.ui.root.clone().upcast()
    }

    /// The framing as it is now.
    pub fn frame(&self) -> Frame {
        self.inner.state.borrow().frame
    }

    /// Stops the preview (the widget being destroyed does it too).
    pub fn stop(&self) {
        self.inner.stop();
    }
}

/// What the view knows.
struct State {
    /// The framing now shown.
    frame: Frame,
    /// The size of the picture, once known.
    picture: Option<(u32, u32)>,
    /// The pointer's last known place, in the widget's pixels.
    pointer: (f64, f64),
    /// What the last press took hold of, and where it was pressed.
    press: Option<Press>,
    /// The drag in progress.
    drag: Option<Drag>,
    /// The zoom cursor is being moved by the view itself: the user's move must not come back.
    quiet: bool,
}

/// A press on the zone.
#[derive(Clone, Copy)]
struct Press {
    /// What the pointer took hold of.
    hit: Hit,
    /// Where the pointer was pressed, in the widget's pixels.
    at: (f64, f64),
    /// Where the pointer was pressed, in the picture's fractions.
    fraction: (f64, f64),
}

/// The drag in progress.
#[derive(Clone, Copy)]
enum Drag {
    /// The zone follows the pointer.
    Move {
        /// The zone when the drag started.
        start: Fractions,
        /// Where the pointer was pressed, in the picture's fractions.
        from: (f64, f64),
    },
    /// A handle changes the zone's size.
    Resize {
        /// The zone when the drag started.
        start: Fractions,
        /// The handle that was taken hold of.
        handle: Handle,
    },
}

/// The widgets of the view.
struct Ui {
    root: gtk::Box,
    picture: gtk::Picture,
    area: gtk::DrawingArea,
    scale: gtk::Scale,
    reset: gtk::Button,
    info: gtk::Label,
}

/// The view itself.
struct Inner {
    /// The wallpaper's own folder.
    wallpaper: PathBuf,
    /// The screen's real pixels.
    screen: (u32, u32),
    /// What the view knows.
    state: RefCell<State>,
    /// The widgets.
    ui: Ui,
    /// Told about every change of the framing.
    on_change: Box<dyn Fn(Frame)>,
    /// The image waiting for the main thread, and what the reader thread knows.
    pipe: Arc<Pipe>,
    /// The preview process.
    child: RefCell<Option<std::process::Child>>,
    /// The wallpaper's own still picture was already looked for.
    fallback: Cell<bool>,
    /// The images of the stream shown: at `SHOWN_IMAGES` the preview is stopped, and its end
    /// is no failure.
    shown: Cell<u32>,
    /// The timer that brings the waiting image to the screen.
    tick: RefCell<Option<glib::SourceId>>,
    /// Since when the player's picture of the scene is waited for (`None`: not waited for).
    waiting: Cell<Option<Instant>>,
}

impl Inner {
    /// Where the picture is drawn in the widget, in pixels.
    fn image(&self, picture: (u32, u32)) -> Pixels {
        shown_picture((self.ui.area.width() as f64, self.ui.area.height() as f64), picture)
    }

    /// The zone as it is drawn, in the widget's pixels.
    fn zone(&self, picture: (u32, u32), frame: Frame) -> Pixels {
        to_pixels(crop(picture, self.screen, frame), self.image(picture))
    }

    /// Where the pointer is, in the picture's fractions.
    fn pointer(&self, picture: (u32, u32), at: (f64, f64)) -> (f64, f64) {
        let at = to_fractions([at.0, at.1, 0.0, 0.0], self.image(picture));
        (at[0] as f64, at[1] as f64)
    }

    /// Shows a framing: the zone, the zoom cursor and the information line follow it.
    fn show(&self, frame: Frame) {
        {
            let mut state = self.state.borrow_mut();
            state.frame = frame;
            state.quiet = true;
        }
        // The cursor follows the zone: the change it makes must not come back as a change.
        self.ui.scale.set_value(frame.zoom as f64);
        self.state.borrow_mut().quiet = false;
        self.information();
        self.ui.area.queue_draw();
    }

    /// The user has moved or resized the zone: the framing changes and the caller is told.
    fn changed(&self, rect: Fractions) {
        let Some(picture) = self.state.borrow().picture else { return };
        let frame = frame_for(picture, self.screen, rect);
        self.show(frame);
        (self.on_change)(frame);
    }

    /// The information line: the screen's size and the zone's size in the picture's pixels.
    fn information(&self) {
        let state = self.state.borrow();
        let (sw, sh) = self.screen;
        let Some((pw, ph)) = state.picture else {
            // The preview has not answered yet: it is the still picture that will say when
            // there is nothing to show.
            self.ui.info.set_label(&tr("Chargement de l'aperçu…"));
            return;
        };
        let [_, _, w, h] = crop((pw, ph), self.screen, state.frame);
        let zone = format!("{} × {} px", (w * pw as f32).round() as i32, (h * ph as f32).round() as i32);
        self.ui.info.set_label(&trf("Écran {0} × {1} px · zone montrée {2} · fond entier {3} × {4} px", &[&sw.to_string(), &sh.to_string(), &zone, &pw.to_string(), &ph.to_string()]));
    }

    /// The pointer presses the zone: what it takes hold of is kept until it moves.
    fn press(&self, presses: i32, x: f64, y: f64) {
        let (picture, frame) = {
            let state = self.state.borrow();
            (state.picture, state.frame)
        };
        let Some(picture) = picture else { return };
        if presses >= 2 {
            // A double click: back to the centred framing.
            {
                let mut state = self.state.borrow_mut();
                state.press = None;
                state.drag = None;
            }
            self.show(Frame::CENTRED);
            (self.on_change)(Frame::CENTRED);
            return;
        }
        let hit = hit(self.zone(picture, frame), (x, y));
        let fraction = self.pointer(picture, (x, y));
        let mut state = self.state.borrow_mut();
        state.press = match hit {
            Hit::Outside => None,
            hit => Some(Press { hit, at: (x, y), fraction }),
        };
        state.drag = None;
    }

    /// The pointer moves: the zone follows it, or a handle changes its size.
    fn motion(&self, x: f64, y: f64) {
        let mut state = self.state.borrow_mut();
        state.pointer = (x, y);
        let Some(picture) = state.picture else { return };
        let Some(press) = state.press else { return };
        if state.drag.is_none() {
            // A press becomes a drag once the pointer has really moved.
            if !starts_dragging(press.at, (x, y)) {
                return;
            }
            let start = crop(picture, self.screen, state.frame);
            state.drag = match press.hit {
                Hit::Move => Some(Drag::Move { start, from: press.fraction }),
                Hit::Handle(handle) => Some(Drag::Resize { start, handle }),
                Hit::Outside => None,
            };
            if state.drag.is_none() {
                state.press = None;
                return;
            }
        }
        // The pointer's place in the picture, where the zone is measured.
        let here = self.pointer(picture, (x, y));
        let rect = match state.drag {
            Some(Drag::Move { start, from }) => dragged(picture, self.screen, start, (here.0 - from.0, here.1 - from.1)),
            Some(Drag::Resize { start, handle }) => resized(picture, self.screen, start, handle, here),
            None => return,
        };
        drop(state);
        self.changed(rect);
    }

    /// The pointer is released: the drag is over.
    fn release(&self) {
        let mut state = self.state.borrow_mut();
        state.press = None;
        state.drag = None;
    }

    /// The wheel: the zone is zoomed around the pointer, over the zone only.
    fn wheel(&self, delta: f64) {
        if delta == 0.0 {
            return;
        }
        let (picture, frame, at) = {
            let state = self.state.borrow();
            (state.picture, state.frame, state.pointer)
        };
        let Some(picture) = picture else { return };
        if hit(self.zone(picture, frame), at) == Hit::Outside {
            return;
        }
        // A step up (a negative delta, as GTK counts it) zooms in.
        let factor = WHEEL.powf(-delta as f32);
        let rect = crop(picture, self.screen, frame);
        let rect = zoomed(picture, self.screen, rect, self.pointer(picture, at), factor);
        self.changed(rect);
    }

    /// The zoom cursor: the zone follows it, the zone's size is the cursor's value.
    fn zoom_cursor(&self, zoom: f64) {
        if self.state.borrow().quiet {
            return;
        }
        let Some(picture) = self.state.borrow().picture else { return };
        let zoom = (zoom as f32).clamp(1.0, Frame::MAX_ZOOM);
        let (lw, lh) = largest(picture, self.screen);
        let (w, h) = (lw / zoom, lh / zoom);
        let rect = crop(picture, self.screen, self.state.borrow().frame);
        let (cx, cy) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        let rect = fit(picture, self.screen, [cx - w / 2.0, cy - h / 2.0, w, h]);
        self.changed(rect);
    }

    /// The zone is drawn: the veil over what the screen does not show, the frame, the handles
    /// and, while dragging, the thirds.
    fn draw(&self, cr: &gtk::cairo::Context, width: i32, height: i32) {
        let state = self.state.borrow();
        let Some(picture) = state.picture else { return };
        let image = shown_picture((width as f64, height as f64), picture);
        let zone = to_pixels(crop(picture, self.screen, state.frame), image);
        let dragging = state.drag.is_some();

        // The veil: everything but the zone.
        cr.set_source_rgba(BACKDROP.0, BACKDROP.1, BACKDROP.2, VEIL);
        cr.rectangle(0.0, 0.0, width as f64, height as f64);
        cr.rectangle(zone[0], zone[1], zone[2], zone[3]);
        cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        let _ = cr.fill();

        // The frame of the zone.
        cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
        cr.set_line_width(2.0);
        cr.rectangle(zone[0] + 1.0, zone[1] + 1.0, (zone[2] - 2.0).max(0.0), (zone[3] - 2.0).max(0.0));
        let _ = cr.stroke();

        // The thirds, while the zone is moved or resized.
        if dragging {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
            cr.set_line_width(1.0);
            for third in 1..=2 {
                let x = zone[0] + zone[2] * third as f64 / 3.0;
                cr.move_to(x, zone[1]);
                cr.line_to(x, zone[1] + zone[3]);
                let y = zone[1] + zone[3] * third as f64 / 3.0;
                cr.move_to(zone[0], y);
                cr.line_to(zone[0] + zone[2], y);
            }
            let _ = cr.stroke();
        }

        // The eight handles.
        for handle in HANDLES {
            let (hx, hy) = handle_at(zone, handle);
            cr.rectangle(hx - GRIP / 2.0 + 1.0, hy - GRIP / 2.0 + 1.0, GRIP - 2.0, GRIP - 2.0);
            cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
            let _ = cr.fill_preserve();
            cr.set_source_rgb(BACKDROP.0, BACKDROP.1, BACKDROP.2);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
    }

    /// What the main thread does with the reader thread's news: the picture's size, the
    /// image waiting, and the still picture when the stream failed.
    fn tick(&self) {
        if let Some(since) = self.waiting.get() {
            if self.show_scene() {
                self.waiting.set(None);
            } else if since.elapsed() >= SCENE_WAIT {
                self.waiting.set(None);
                start_preview(self);
            }
            return;
        }
        let header = *lock(&self.pipe.header);
        if let Some(header) = header {
            self.set_picture(header.picture);
        }
        if let Some(bytes) = self.take_image() {
            self.show_image(bytes);
            // A few images, so that the scene has settled (its first one may still be fading
            // in), are all the framing needs: the preview stops there.
            self.shown.set(self.shown.get() + 1);
            if self.shown.get() == SHOWN_IMAGES {
                stop_preview(&self.pipe, self.child.borrow_mut().as_mut());
            }
        }
        if self.shown.get() == 0 && self.pipe.failed.load(Ordering::SeqCst) {
            self.still_picture();
        }
    }

    /// The picture's size is known now: the zone can be drawn.
    fn set_picture(&self, size: (u32, u32)) {
        {
            let mut state = self.state.borrow_mut();
            if state.picture.is_some() {
                return;
            }
            state.picture = Some(size);
        }
        self.information();
        self.ui.area.queue_draw();
    }

    /// The image the reader thread is waiting with, taken from the shared place.
    fn take_image(&self) -> Option<Vec<u8>> {
        let mut image = lock(&self.pipe.image);
        let bytes = image.take();
        drop(image);
        self.pipe.door.notify_all();
        bytes
    }

    /// Shows a frame of the stream.
    fn show_image(&self, bytes: Vec<u8>) {
        let Some(header) = *lock(&self.pipe.header) else { return };
        let (w, h) = header.frame;
        let bytes = glib::Bytes::from_owned(bytes);
        let texture = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4);
        self.ui.picture.set_paintable(Some(&texture));
    }

    /// The picture of the whole scene the player saved for this wallpaper, if there is one: shown,
    /// with the scene's size, and no preview is needed.
    fn show_scene(&self) -> bool {
        let Some(folder) = wallora_desktop::scene_still::folder() else { return false };
        let Some((path, size)) = wallora_desktop::scene_still::find_in(&folder, &self.wallpaper) else { return false };
        let Ok(texture) = gdk::Texture::from_file(&gio::File::for_path(path)) else { return false };
        // Nothing else takes its place: not the preview, not the wallpaper's own still.
        self.fallback.set(true);
        self.ui.picture.set_paintable(Some(&texture));
        self.set_picture(size);
        true
    }

    /// The wallpaper's own still picture, when the live preview cannot be shown.
    fn still_picture(&self) {
        if self.fallback.replace(true) {
            return;
        }
        let texture = still_file(&self.wallpaper).and_then(|path| gdk::Texture::from_file(&gio::File::for_path(path)).ok());
        let Some(texture) = texture else {
            // Nothing to show: said, unless the stream already gave the picture's size (the
            // information line then tells what the zone is).
            if self.state.borrow().picture.is_none() {
                self.ui.info.set_label(&tr("Aperçu indisponible"));
            }
            return;
        };
        // Shown even when the stream's header was read: a preview that died must not leave an
        // empty picture behind (the header's size stays the picture's size).
        let size = (texture.width() as u32, texture.height() as u32);
        self.ui.picture.set_paintable(Some(&texture));
        self.set_picture(size);
    }

    /// Stops the preview: the child is killed and the reader thread leaves.
    fn stop(&self) {
        stop_preview(&self.pipe, self.child.borrow_mut().as_mut());
        if let Some(tick) = self.tick.borrow_mut().take() {
            tick.remove();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The view is gone: the preview must not stay running.
        self.stop();
    }
}

/// Wires the widgets to the view.
///
/// Every handler keeps only a weak reference to the view: the widgets own the handlers and
/// the view owns the widgets, so a strong reference would keep both alive for ever.
fn connect(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);

    {
        let weak = weak.clone();
        inner.ui.area.set_draw_func(move |_area, cr, width, height| {
            let Some(inner) = weak.upgrade() else { return };
            inner.draw(cr, width, height);
        });
    }

    // The press: what the pointer takes hold of.
    {
        let pressed = weak.clone();
        let released = weak.clone();
        let click = gtk::GestureClick::new();
        click.connect_pressed(move |_click, presses, x, y| {
            let Some(inner) = pressed.upgrade() else { return };
            inner.press(presses, x, y);
        });
        click.connect_released(move |_click, _presses, _x, _y| {
            let Some(inner) = released.upgrade() else { return };
            inner.release();
        });
        inner.ui.area.add_controller(click);
    }

    // The motion: the zone follows the pointer.
    {
        let weak = weak.clone();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(move |_motion, x, y| {
            let Some(inner) = weak.upgrade() else { return };
            inner.motion(x, y);
        });
        inner.ui.area.add_controller(motion);
    }

    // The wheel: the zone is zoomed around the pointer.
    {
        let weak = weak.clone();
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(move |_scroll, _dx, dy| {
            let Some(inner) = weak.upgrade() else { return glib::Propagation::Proceed };
            inner.wheel(dy);
            glib::Propagation::Proceed
        });
        inner.ui.area.add_controller(scroll);
    }

    // The zoom cursor.
    {
        let weak = weak.clone();
        inner.ui.scale.connect_value_changed(move |scale| {
            let Some(inner) = weak.upgrade() else { return };
            inner.zoom_cursor(scale.value());
        });
    }

    // The reset button: back to the centred framing.
    {
        let weak = weak.clone();
        inner.ui.reset.connect_clicked(move |_button| {
            let Some(inner) = weak.upgrade() else { return };
            inner.show(Frame::CENTRED);
            (inner.on_change)(Frame::CENTRED);
        });
    }

    // The widget is destroyed: the preview stops.
    {
        let weak = weak.clone();
        inner.ui.root.connect_destroy(move |_root| {
            let Some(inner) = weak.upgrade() else { return };
            inner.stop();
        });
    }
}

// ---------- the preview ----------

/// What the stream's header says.
#[derive(Clone, Copy)]
struct Header {
    /// The size of the streamed frames.
    frame: (u32, u32),
    /// The size of the picture.
    picture: (u32, u32),
}

/// The place the reader thread and the main thread meet: one image waiting at most, and
/// what the reader thread knows about the stream.
struct Pipe {
    /// The image waiting to be shown.
    image: Mutex<Option<Vec<u8>>>,
    /// Woken when the main thread takes the image.
    door: Condvar,
    /// False when the preview stops: the reader thread leaves.
    alive: AtomicBool,
    /// The header of the stream, once it has been read.
    header: Mutex<Option<Header>>,
    /// The stream could not be read: the still picture takes over.
    failed: AtomicBool,
}

impl Pipe {
    fn new() -> Self {
        Self {
            image: Mutex::new(None),
            door: Condvar::new(),
            alive: AtomicBool::new(true),
            header: Mutex::new(None),
            failed: AtomicBool::new(false),
        }
    }
}

/// A lock that a panic elsewhere does not turn into a second panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the live preview: the wallpaper is played to the standard output, and the frames
/// are read in a thread of their own.
fn start_preview(inner: &Inner) {
    match run_preview(preview_command(&inner.wallpaper), inner.pipe.clone()) {
        Some((child, _reader)) => *inner.child.borrow_mut() = Some(child),
        // No preview: the wallpaper's own still picture takes over.
        None => inner.still_picture(),
    }
}

/// The command that plays a wallpaper to the standard output.
fn preview_command(wallpaper: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(crate::launch::bin("wallora-play"));
    command
        .arg(wallpaper)
        .arg("--stream")
        .arg("--width")
        .arg(STREAM_WIDTH.to_string())
        .arg("--fps")
        .arg(STREAM_FPS.to_string());
    if let Some((k, v)) = crate::settings::renderer_env() {
        command.env(k, v);
    }
    // The scenes need Wallpaper Engine's own assets: they are given only when they are there.
    if let Some(assets) = wallora_library::we_assets() {
        command.arg("--assets").arg(assets);
    }
    command
}

/// Starts a preview and reads its stream: the process and the thread that reads it, or `None`
/// when the preview could not be started (nothing is left running in that case).
fn run_preview(mut command: std::process::Command, pipe: Arc<Pipe>) -> Option<(std::process::Child, std::thread::JoinHandle<()>)> {
    // What the tool says about its speed goes to its error output: the standard output
    // carries the frames alone.
    command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let mut child = command.spawn().ok()?;
    let Some(stdout) = child.stdout.take() else {
        // Nothing to read: the process must not be left running.
        stop_child(&mut child);
        return None;
    };
    let reader = std::thread::spawn(move || read_stream(stdout, pipe));
    Some((child, reader))
}

/// Stops a preview: the reader thread is told to leave, and the process is killed and waited
/// for, so that nothing is left running.
fn stop_preview(pipe: &Pipe, child: Option<&mut std::process::Child>) {
    pipe.alive.store(false, Ordering::SeqCst);
    pipe.door.notify_all();
    if let Some(child) = child {
        stop_child(child);
    }
}

/// Kills a preview process and waits for it: it is gone, and reaped, when this returns.
fn stop_child(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The wallpaper's own still picture: the file to show when the live preview cannot be read.
fn still_file(wallpaper: &Path) -> Option<PathBuf> {
    wallora_library::read_wallpaper(wallpaper, wallora_library::Source::Local).and_then(|w| w.preview)
}

/// Reads the stream: the header, then the frames, one image waiting at most.
fn read_stream(mut stdout: impl Read, pipe: Arc<Pipe>) {
    let mut header = [0u8; 21];
    if stdout.read_exact(&mut header).is_err() || &header[..5] != b"WLRP1" {
        pipe.failed.store(true, Ordering::SeqCst);
        return;
    }
    let number = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    let (fw, fh) = (number(5), number(9));
    let (pw, ph) = (number(13), number(17));
    *lock(&pipe.header) = Some(Header { frame: (fw, fh), picture: (pw, ph) });
    let len = (fw as usize).checked_mul(fh as usize).and_then(|pixels| pixels.checked_mul(4)).filter(|&len| len > 0 && len <= MAX_FRAME);
    let Some(len) = len else {
        // No frame, or a frame too big to be one: the still picture takes over.
        pipe.failed.store(true, Ordering::SeqCst);
        return;
    };
    while pipe.alive.load(Ordering::SeqCst) {
        // The main thread takes the last image before a new one is read: one image waits at
        // most, and the tool waits for us when its own pipe is full.
        {
            let mut image = lock(&pipe.image);
            while image.is_some() && pipe.alive.load(Ordering::SeqCst) {
                let (guard, _) = pipe.door.wait_timeout(image, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner());
                image = guard;
            }
            if !pipe.alive.load(Ordering::SeqCst) {
                break;
            }
        }
        let mut bytes = vec![0u8; len];
        if stdout.read_exact(&mut bytes).is_err() {
            // The tool stopped, or it was killed: the still picture takes over, so that the view
            // never stays on a frozen or an empty preview.
            pipe.failed.store(true, Ordering::SeqCst);
            break;
        }
        *lock(&pipe.image) = Some(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A landscape picture shown on a vertical screen: a narrow strip of the whole height.
    const PICTURE: (u32, u32) = (1920, 1080);
    const SCREEN: (u32, u32) = (1080, 1920);

    /// The middle of a rectangle.
    fn middle(rect: Fractions) -> (f64, f64) {
        (rect[0] as f64 + rect[2] as f64 / 2.0, rect[1] as f64 + rect[3] as f64 / 2.0)
    }

    /// Whether a fraction of the picture is at that place.
    fn near(at: f32, want: f64) -> bool {
        (at as f64 - want).abs() < 1e-5
    }

    #[test]
    fn pixels_and_fractions_come_back_where_they_were() {
        let image = shown_picture((640.0, 480.0), PICTURE);
        for rect in [[0.0, 0.0, 1.0, 1.0], [0.25, 0.5, 0.5, 0.25], [0.1, 0.2, 0.3, 0.4]] {
            let pixels = to_pixels(rect, image);
            let back = to_fractions(pixels, image);
            for (a, b) in rect.iter().zip(back.iter()) {
                assert!((a - b).abs() < 1e-6, "{rect:?} -> {pixels:?} -> {back:?}");
            }
            // And the other way round.
            let again = to_pixels(back, image);
            for (a, b) in pixels.iter().zip(again.iter()) {
                assert!((a - b).abs() < 1e-6, "{pixels:?} -> {back:?} -> {again:?}");
            }
        }
    }

    #[test]
    fn the_picture_is_shown_whole_and_centred() {
        // A 16:9 picture in a square widget: the whole picture, with empty bands above and
        // below.
        let image = shown_picture((400.0, 400.0), PICTURE);
        assert_eq!(image[2], 400.0);
        assert_eq!(image[3], 225.0);
        assert_eq!((image[0], image[1]), (0.0, 87.0));
        // A picture taller than the widget: it is scaled down, never cut.
        let image = shown_picture((200.0, 400.0), (1080, 1920));
        assert!(image[3] <= 400.0 && image[2] <= 200.0, "{image:?}");
        assert!(image[0] >= 0.0 && image[1] >= 0.0, "{image:?}");
    }

    #[test]
    fn a_handle_is_where_it_is_drawn() {
        let zone = [100.0, 50.0, 200.0, 400.0];
        // Every handle is taken where it is drawn.
        for handle in HANDLES {
            let (x, y) = handle_at(zone, handle);
            assert_eq!(hit(zone, (x, y)), Hit::Handle(handle), "{handle:?}");
        }
        // Inside the zone, the zone itself is taken.
        assert_eq!(hit(zone, (150.0, 150.0)), Hit::Move);
        // On the border, between two handles: the zone is taken.
        assert_eq!(hit(zone, (150.0, 50.0)), Hit::Move);
        // Outside: nothing is taken.
        assert_eq!(hit(zone, (90.0, 60.0)), Hit::Outside);
        assert_eq!(hit(zone, (310.0, 460.0)), Hit::Outside);
    }

    #[test]
    fn the_zone_follows_the_pointer_and_stays_in_the_picture() {
        let start = crop(PICTURE, SCREEN, Frame::CENTRED);
        // The zone moves with the pointer.
        let moved = dragged(PICTURE, SCREEN, start, (0.1, 0.0));
        assert!((moved[0] - (start[0] + 0.1)).abs() < 1e-5, "{moved:?}");
        // Pushed against the edge of the picture, it stops there.
        let pushed = dragged(PICTURE, SCREEN, start, (10.0, 10.0));
        assert!(pushed[0] >= -1e-6 && pushed[0] + pushed[2] <= 1.0 + 1e-6, "{pushed:?}");
        assert!(pushed[1] >= -1e-6 && pushed[1] + pushed[3] <= 1.0 + 1e-6, "{pushed:?}");
        // It keeps its size: the screen's proportions are kept.
        assert_eq!((pushed[2], pushed[3]), (start[2], start[3]));
    }

    #[test]
    fn a_corner_keeps_the_proportions_and_the_other_corner_stays() {
        let start = crop(PICTURE, SCREEN, Frame { x: 0.5, y: 0.5, zoom: 2.0 });
        let (nw_x, nw_y) = (start[0] as f64, start[1] as f64);
        // The south-east corner is dragged away: the zone grows, but stays in the picture.
        let grown = resized(PICTURE, SCREEN, start, Handle::Se, (nw_x + start[2] as f64 * 1.2, nw_y + start[3] as f64 * 1.2));
        let (lw, lh) = largest(PICTURE, SCREEN);
        // The screen's proportions are kept.
        assert!((grown[2] / grown[3] - lw / lh).abs() < 1e-4, "{grown:?}");
        // The opposite corner has not moved.
        assert!(near(grown[0], nw_x) && near(grown[1], nw_y), "{grown:?}");
        // The zone is in the picture, and between the smallest and the largest one.
        assert!(grown[0] >= -1e-6 && grown[1] >= -1e-6, "{grown:?}");
        assert!(grown[0] + grown[2] <= 1.0 + 1e-6 && grown[1] + grown[3] <= 1.0 + 1e-6, "{grown:?}");
        assert!(grown[3] >= lh / Frame::MAX_ZOOM - 1e-6 && grown[3] <= lh + 1e-6, "{grown:?}");
        // Dragged back towards the opposite corner, the zone shrinks and stays put.
        let shrunk = resized(PICTURE, SCREEN, start, Handle::Se, (nw_x + start[2] as f64 / 2.0, nw_y + start[3] as f64 / 2.0));
        assert!(shrunk[2] < start[2] && shrunk[3] < start[3], "{shrunk:?}");
        assert!(near(shrunk[0], nw_x) && near(shrunk[1], nw_y), "{shrunk:?}");
    }

    #[test]
    fn the_wheel_zooms_around_the_pointer() {
        let start = crop(PICTURE, SCREEN, Frame::CENTRED);
        // The pointer is in the middle of the zone.
        let pointer = middle(start);
        let closer = zoomed(PICTURE, SCREEN, start, pointer, 2.0);
        // The point under the pointer has not moved.
        assert!((middle(closer).0 - pointer.0).abs() < 1e-5, "{closer:?}");
        assert!((middle(closer).1 - pointer.1).abs() < 1e-5, "{closer:?}");
        // The zone is twice as small.
        assert!((closer[2] - start[2] / 2.0).abs() < 1e-5, "{closer:?}");
        // The bounds: no smaller than the smallest zone a frame may show, no bigger than
        // the largest one.
        let (lw, lh) = largest(PICTURE, SCREEN);
        let smallest = zoomed(PICTURE, SCREEN, start, pointer, 100.0);
        assert!((smallest[3] - lh / Frame::MAX_ZOOM).abs() < 1e-5, "{smallest:?}");
        let biggest = zoomed(PICTURE, SCREEN, start, pointer, 0.01);
        assert!((biggest[2] - lw).abs() < 1e-5 && (biggest[3] - lh).abs() < 1e-5, "{biggest:?}");
    }

    #[test]
    fn a_frame_gives_back_the_zone_it_was_made_of() {
        for picture in [(1920, 1080), (1080, 1920), (1000, 1000)] {
            for screen in [(1080, 1920), (1920, 1080)] {
                for zoom in [1.0, 1.7, 4.0] {
                    let rect = crop(picture, screen, Frame { x: 0.3, y: 0.7, zoom });
                    let again = crop(picture, screen, frame_of(picture, screen, rect));
                    for (a, b) in rect.iter().zip(again.iter()) {
                        assert!((a - b).abs() < 1e-5, "{picture:?} {screen:?} {rect:?} -> {again:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_degenerate_zone_does_not_break_anything() {
        let start = crop(PICTURE, SCREEN, Frame::CENTRED);
        // A zone of no size.
        let empty = [0.5, 0.5, 0.0, 0.0];
        let moved = dragged(PICTURE, SCREEN, empty, (0.1, 0.1));
        assert!(moved[2] > 0.0 && moved[3] > 0.0, "{moved:?}");
        // A pointer outside the picture.
        let outside = resized(PICTURE, SCREEN, start, Handle::Se, (-5.0, -5.0));
        assert!(outside[2] > 0.0 && outside[3] > 0.0, "{outside:?}");
        assert!(outside[0] >= -1e-6 && outside[0] + outside[2] <= 1.0 + 1e-6, "{outside:?}");
        // A zoom of no size, around a pointer.
        let closer = zoomed(PICTURE, SCREEN, empty, (0.5, 0.5), 2.0);
        assert!(closer[2] > 0.0 && closer[3] > 0.0, "{closer:?}");
        // A negative zoom: the centred frame.
        let centred = crop(PICTURE, SCREEN, Frame::CENTRED);
        assert_eq!(crop(PICTURE, SCREEN, Frame { x: 0.5, y: 0.5, zoom: -3.0 }), centred);
        // A zone of no height, resized by a side.
        let side = resized(PICTURE, SCREEN, [0.5, 0.5, 0.5, 0.0], Handle::E, (0.9, 0.5));
        assert!(side[2] > 0.0 && side[3] > 0.0, "{side:?}");
    }

    // ---------- what the user does to the zone never breaks a rule ----------

    /// The pictures the rules are proved on: an image smaller than the screen, images that are
    /// not square, a vertical one.
    const PICTURES: [(u32, u32); 6] = [(1920, 1080), (1080, 1920), (1000, 1000), (800, 600), (3840, 2160), (2560, 1080)];
    /// The screens: vertical ones, a screen wider than the picture, a square one.
    const SCREENS: [(u32, u32); 5] = [(1080, 1920), (1920, 1080), (3440, 1440), (1080, 1080), (2160, 3840)];
    /// The framings the zone is taken from before it is moved, resized or zoomed.
    const FRAMES: [Frame; 4] = [
        Frame::CENTRED,
        Frame { x: 0.0, y: 1.0, zoom: 1.0 },
        Frame { x: 1.0, y: 0.0, zoom: 2.5 },
        Frame { x: 0.3, y: 0.7, zoom: 8.0 },
    ];

    /// The zone's proportions in pixels, against the screen's: 1 when nothing is stretched.
    fn proportions(picture: (u32, u32), screen: (u32, u32), [_, _, w, h]: Fractions) -> f64 {
        (w as f64 * picture.0 as f64) / (h as f64 * picture.1 as f64) / (screen.0 as f64 / screen.1 as f64)
    }

    /// Whether the zone is inside the picture.
    fn inside([l, t, w, h]: Fractions) -> bool {
        l >= -1e-6 && t >= -1e-6 && w > 0.0 && h > 0.0 && l + w <= 1.0 + 1e-6 && t + h <= 1.0 + 1e-6
    }

    /// Whether the zone is between the smallest and the largest one a frame may show: no zoom
    /// under 1, none above `MAX_ZOOM`.
    fn between(picture: (u32, u32), screen: (u32, u32), [_, _, w, h]: Fractions) -> bool {
        let (lw, lh) = largest(picture, screen);
        w <= lw + 1e-6 && h <= lh + 1e-6 && w >= lw / Frame::MAX_ZOOM - 1e-6 && h >= lh / Frame::MAX_ZOOM - 1e-6
    }

    /// Every rule a zone must keep, and the frame it gives shows that very zone.
    fn keeps_the_rules(picture: (u32, u32), screen: (u32, u32), rect: Fractions, what: &str) {
        let p = proportions(picture, screen, rect);
        assert!((p - 1.0).abs() < 1e-4, "{what}: {picture:?} on {screen:?}, {rect:?} is stretched ({p})");
        assert!(inside(rect), "{what}: {picture:?} on {screen:?}, {rect:?} leaves the picture");
        assert!(between(picture, screen, rect), "{what}: {picture:?} on {screen:?}, {rect:?} is not between the smallest and the largest zone");
        let shown = crop(picture, screen, frame_of(picture, screen, rect));
        for (a, b) in rect.iter().zip(shown.iter()) {
            assert!((a - b).abs() < 1e-5, "{what}: {picture:?} on {screen:?}, {rect:?} is shown as {shown:?}");
        }
    }

    #[test]
    fn whatever_the_user_does_the_zone_is_never_stretched_and_never_leaves_the_picture() {
        for picture in PICTURES {
            for screen in SCREENS {
                for frame in FRAMES {
                    let start = crop(picture, screen, frame);
                    keeps_the_rules(picture, screen, start, "the zone itself");
                    // Moved, as far as the pointer can go.
                    for dx in [-3.0, -0.2, 0.0, 0.05, 0.4, 7.0] {
                        for dy in [-3.0, -0.2, 0.0, 0.05, 0.4, 7.0] {
                            let rect = dragged(picture, screen, start, (dx, dy));
                            keeps_the_rules(picture, screen, rect, "moved");
                        }
                    }
                    // Resized by each of the eight handles, the pointer anywhere at all.
                    for handle in HANDLES {
                        for px in [-0.5, 0.0, 0.25, 0.5, 0.75, 1.0, 1.5] {
                            for py in [-0.5, 0.0, 0.25, 0.5, 0.75, 1.0, 1.5] {
                                let rect = resized(picture, screen, start, handle, (px, py));
                                keeps_the_rules(picture, screen, rect, "resized");
                            }
                        }
                    }
                    // Zoomed by the wheel, around a pointer anywhere at all.
                    for factor in [0.01, 0.5, 1.0, 1.1, 2.0, 100.0] {
                        for px in [-0.5, 0.0, 0.5, 1.0, 1.5] {
                            for py in [-0.5, 0.0, 0.5, 1.0, 1.5] {
                                let rect = zoomed(picture, screen, start, (px, py), factor);
                                keeps_the_rules(picture, screen, rect, "zoomed");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_zone_put_back_in_the_middle_gives_the_default_framing() {
        for picture in PICTURES {
            for screen in SCREENS {
                let centred = crop(picture, screen, Frame::CENTRED);
                // The zone of the default framing gives the default framing back.
                let frame = frame_for(picture, screen, centred);
                assert_eq!(frame, Frame::CENTRED, "{picture:?} on {screen:?}");
                assert!(frame.is_centred() && frame == Frame::default(), "{frame:?}");
                // And so does a zone that was moved away and put back where it was.
                let away = dragged(picture, screen, centred, (0.2, -0.1));
                let back = dragged(picture, screen, away, (centred[0] as f64 - away[0] as f64, centred[1] as f64 - away[1] as f64));
                let frame = frame_for(picture, screen, back);
                assert_eq!(frame, Frame::CENTRED, "{picture:?} on {screen:?}: {back:?}");
                // A zone that is not in the middle is not snapped to the default framing (when
                // the zone can move at all: a picture of the screen's own proportions cannot).
                if away != centred {
                    assert_ne!(frame_for(picture, screen, away), Frame::CENTRED, "{picture:?} on {screen:?}: {away:?}");
                }
            }
        }
    }

    #[test]
    fn a_handle_is_taken_only_within_reach_and_a_corner_before_a_side() {
        let zone = [100.0, 50.0, 200.0, 400.0];
        // Within reach of the east handle, from outside the zone as well as from inside.
        assert_eq!(hit(zone, (300.0 + GRIP / 2.0, 250.0)), Hit::Handle(Handle::E));
        assert_eq!(hit(zone, (300.0 - GRIP / 2.0, 250.0)), Hit::Handle(Handle::E));
        // Just out of reach: the zone itself, when it is under the pointer...
        assert_eq!(hit(zone, (300.0 - GRIP / 2.0 - 0.5, 250.0)), Hit::Move);
        // ... and nothing, when it is not.
        assert_eq!(hit(zone, (300.0 + GRIP / 2.0 + 0.5, 250.0)), Hit::Outside);
        // A corner takes the pointer before the two sides that meet there.
        for (x, y) in [(100.0, 50.0), (100.0 + GRIP / 2.0, 50.0), (100.0, 50.0 + GRIP / 2.0)] {
            assert_eq!(hit(zone, (x, y)), Hit::Handle(Handle::Nw), "{x}, {y}");
        }
    }

    #[test]
    fn a_press_becomes_a_drag_only_when_the_pointer_really_moves() {
        let press = (100.0, 100.0);
        assert!(!starts_dragging(press, (100.0, 100.0)));
        assert!(!starts_dragging(press, (101.0, 101.0)), "a hand that shakes does not move the zone");
        assert!(!starts_dragging(press, (100.0 + DRAG_START - 0.01, 100.0)));
        assert!(starts_dragging(press, (100.0 + DRAG_START, 100.0)));
        assert!(starts_dragging(press, (100.0, 100.0 - DRAG_START)));
    }

    #[test]
    fn a_side_handle_keeps_the_middle_of_the_opposite_side() {
        let start = crop(PICTURE, SCREEN, Frame { x: 0.5, y: 0.5, zoom: 2.0 });
        let (lw, lh) = largest(PICTURE, SCREEN);
        let (cx, cy) = middle(start);
        // The east handle is dragged to the right: the zone grows, its west side and the
        // middle of that side stay where they were, and the screen's proportions are kept.
        let grown = resized(PICTURE, SCREEN, start, Handle::E, (start[0] as f64 + start[2] as f64 * 1.3, cy));
        assert!(grown[2] > start[2] && grown[3] > start[3], "{grown:?}");
        assert!(near(grown[0], start[0] as f64) && near(grown[1] + grown[3] / 2.0, cy), "{grown:?}");
        assert!((grown[2] / grown[3] - lw / lh).abs() < 1e-4, "{grown:?}");
        // The north handle is dragged up: the zone grows, the middle of its south side stays.
        let taller = resized(PICTURE, SCREEN, start, Handle::N, (cx, start[1] as f64 - start[3] as f64 * 0.3));
        assert!(taller[3] > start[3], "{taller:?}");
        assert!(near(taller[0] + taller[2] / 2.0, cx) && near(taller[1] + taller[3], start[1] as f64 + start[3] as f64), "{taller:?}");
        assert!((taller[2] / taller[3] - lw / lh).abs() < 1e-4, "{taller:?}");
    }

    // ---------- the preview's stream ----------

    /// The size of a stream's header: `WLRP1` and four numbers.
    const HEADER: usize = 21;

    /// A stream as `wallora-play` writes it: the header, then `frames` frames of one colour.
    fn stream(frame: (u32, u32), picture: (u32, u32), frames: usize) -> Vec<u8> {
        let mut bytes = b"WLRP1".to_vec();
        for n in [frame.0, frame.1, picture.0, picture.1] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        let len = (frame.0 * frame.1 * 4) as usize;
        for n in 0..frames {
            bytes.resize(bytes.len() + len, n as u8);
        }
        bytes
    }

    /// Waits for what the reader thread is expected to have done, without hanging for ever.
    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        let start = std::time::Instant::now();
        while !done() {
            if start.elapsed() > std::time::Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        true
    }

    /// The image the reader thread is waiting with, taken from the shared place (what the main
    /// thread does every tick).
    fn take(pipe: &Pipe) -> Option<Vec<u8>> {
        let mut image = lock(&pipe.image);
        let bytes = image.take();
        drop(image);
        pipe.door.notify_all();
        bytes
    }

    #[test]
    fn the_stream_is_read_from_its_header_to_its_frames() {
        let bytes = stream((4, 2), (1920, 1080), 2);
        let pipe = Arc::new(Pipe::new());
        let reader = {
            let pipe = pipe.clone();
            std::thread::spawn(move || read_stream(&bytes[..], pipe))
        };
        assert!(wait_for(|| lock(&pipe.header).is_some()), "the header is read");
        let header = lock(&pipe.header).unwrap();
        assert_eq!(header.frame, (4, 2), "the size of the frames");
        assert_eq!(header.picture, (1920, 1080), "the size of the picture");
        // The first frame, then the second: 4 × 2 pixels of RGBA, each of one colour.
        for n in 0..2u8 {
            let mut image = None;
            assert!(wait_for(|| {
                image = take(&pipe);
                image.is_some()
            }), "frame {n} is read");
            let image = image.unwrap();
            assert_eq!(image.len(), 4 * 2 * 4, "frame {n} has the size the header announced");
            assert!(image.iter().all(|&b| b == n), "frame {n} is the one that was sent");
        }
        // The tool stopped: the still picture takes over, and the reader thread is over.
        reader.join().expect("the reader thread ends");
        assert!(pipe.failed.load(Ordering::SeqCst), "a stream that ends hands over to the still picture");
    }

    /// A stream that counts the bytes read from it.
    struct Counted {
        bytes: Vec<u8>,
        at: usize,
        read: Arc<AtomicUsize>,
    }

    impl Read for Counted {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let mut rest = &self.bytes[self.at..];
            let n = rest.read(buffer)?;
            self.at += n;
            self.read.fetch_add(n, Ordering::SeqCst);
            Ok(n)
        }
    }

    #[test]
    fn one_image_waits_at_most_and_the_reader_waits_for_the_main_thread() {
        let frame = (4, 2);
        let len = (frame.0 * frame.1 * 4) as usize;
        let read = Arc::new(AtomicUsize::new(0));
        let source = Counted { bytes: stream(frame, (1920, 1080), 5), at: 0, read: read.clone() };
        let pipe = Arc::new(Pipe::new());
        let reader = {
            let pipe = pipe.clone();
            std::thread::spawn(move || read_stream(source, pipe))
        };
        for n in 1..=4 {
            assert!(wait_for(|| lock(&pipe.image).is_some()), "frame {n} is there");
            // While an image waits, the reader reads nothing more: the tool is not flooded, and
            // the main thread never finds more than one image.
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(read.load(Ordering::SeqCst), HEADER + len * n, "frame {n}: one image waits at most");
            take(&pipe);
        }
        // Stopped: the reader thread leaves, whatever it was doing.
        pipe.alive.store(false, Ordering::SeqCst);
        pipe.door.notify_all();
        reader.join().expect("the reader thread ends");
    }

    #[test]
    fn a_stream_that_cannot_be_read_hands_over_to_the_still_picture() {
        let good = stream((4, 2), (1920, 1080), 1);
        let mut absurd = b"WLRP1".to_vec();
        for n in [u32::MAX, u32::MAX, 1920, 1080] {
            absurd.extend_from_slice(&n.to_le_bytes());
        }
        let cases: [(&str, Vec<u8>); 6] = [
            ("nothing at all", Vec::new()),
            ("a header that is cut", good[..10].to_vec()),
            ("something else", b"not a stream at all, really".to_vec()),
            ("a frame of no size", stream((0, 0), (1920, 1080), 0)),
            ("a frame that cannot be shown", absurd),
            ("a frame that is cut", good[..good.len() - 5].to_vec()),
        ];
        for (what, bytes) in cases {
            let pipe = Arc::new(Pipe::new());
            read_stream(&bytes[..], pipe.clone());
            assert!(pipe.failed.load(Ordering::SeqCst), "{what}: the still picture must take over");
            assert!(lock(&pipe.image).is_none(), "{what}: no image must be shown");
        }
    }

    // ---------- the preview process ----------

    /// A folder of the tests' own, made again from nothing.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wallora-framing-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Whether a process is still there (a signal that is not one only looks).
    fn running(pid: u32) -> bool {
        // SAFETY: `kill` with signal 0 sends nothing, it only looks the process up.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    #[test]
    fn the_still_picture_is_the_wallpaper_s_own_or_nothing() {
        // A wallpaper without a project.json: nothing to show.
        let dir = scratch("still");
        assert_eq!(still_file(&dir), None);
        // A wallpaper whose preview is not there: nothing to show either.
        std::fs::write(dir.join("project.json"), r#"{"type":"web","title":"sans aperçu","preview":"preview.jpg"}"#).unwrap();
        assert_eq!(still_file(&dir), None);
        // A wallpaper with its preview: that file.
        std::fs::write(dir.join("preview.jpg"), b"not really a picture").unwrap();
        assert_eq!(still_file(&dir), Some(dir.join("preview.jpg")));
        // A preview outside the wallpaper's folder is not one.
        std::fs::write(dir.join("project.json"), r#"{"type":"web","title":"ailleurs","preview":"../preview.jpg"}"#).unwrap();
        assert_eq!(still_file(&dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_preview_that_is_refused_leaves_nothing_behind() {
        let pipe = Arc::new(Pipe::new());
        let mut command = std::process::Command::new("/bin/sh");
        // What `wallora-play` does with a wallpaper that has no scene: it says why, and stops.
        command.arg("-c").arg("echo 'no scene.json' >&2; exit 1");
        let (mut child, reader) = run_preview(command, pipe.clone()).expect("the preview starts");
        let pid = child.id();
        // No header was sent, and the still picture takes over.
        assert!(wait_for(|| pipe.failed.load(Ordering::SeqCst)), "the still picture takes over");
        assert!(lock(&pipe.header).is_none(), "no header was sent");
        reader.join().expect("the reader thread ends");
        // The process is gone, and reaped: nothing is left behind.
        assert!(child.try_wait().expect("the process is waited for").is_some());
        assert!(!running(pid), "the refused preview is not left running");
    }

    #[test]
    fn a_preview_that_streams_is_read_and_stopping_it_leaves_nothing_behind() {
        let dir = scratch("stream");
        let file = dir.join("stream");
        std::fs::write(&file, stream((4, 2), (1920, 1080), 2)).unwrap();
        let pipe = Arc::new(Pipe::new());
        let mut command = std::process::Command::new("/bin/sh");
        // `exec`: the process that is killed is the one that was started, with no child of its own.
        command.arg("-c").arg(format!("cat {}; exec sleep 30", file.display()));
        let (mut child, reader) = run_preview(command, pipe.clone()).expect("the preview starts");
        let pid = child.id();
        // The header and a frame come through the process.
        assert!(wait_for(|| lock(&pipe.header).is_some()), "the header is read");
        assert_eq!(lock(&pipe.header).unwrap().picture, (1920, 1080));
        assert!(wait_for(|| lock(&pipe.image).is_some()), "a frame is read");
        assert_eq!(take(&pipe).unwrap().len(), 4 * 2 * 4, "the frame has the size the header announced");
        assert!(running(pid), "the preview is running");
        // What `stop()` and the destruction of the view do: the reader thread leaves, and the
        // process is killed and reaped.
        stop_preview(&pipe, Some(&mut child));
        assert!(!running(pid), "the stopped preview is not left running");
        reader.join().expect("the reader thread ends");
        std::fs::remove_dir_all(&dir).ok();
    }
}
