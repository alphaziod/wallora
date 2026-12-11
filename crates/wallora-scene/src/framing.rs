//! Framing: which part of a wallpaper's picture a screen shows.
//!
//! In Fill mode a picture is never stretched. The screen shows a rectangle of the picture that has the
//! screen's own proportions; by default it is the largest such rectangle, centred. A [`Frame`]
//! moves that rectangle and makes it smaller. It can never leave the picture, never be larger
//! than the largest rectangle (no bands around the picture) and never change the proportions
//! (no deformation): those three rules are what keeps a horizontal wallpaper usable on a
//! vertical screen.
//!
//! Units: a rectangle is `[left, top, width, height]`, each in fractions of the picture
//! (0..1 of its width and height). `top` is the top edge of the picture.

use serde::{Deserialize, Serialize};

/// Per-output placement. Only Fill consumes the wallpaper's saved crop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Fill,
    Fit,
    Stretch,
    Center,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub mode: Mode,
    /// None selects a blurred background for Fit. Center has black margins.
    pub color: Option<[u8; 3]>,
}

impl Mode {
    /// Output corners in image coordinates. Values outside 0..1 are margins.
    pub fn rect(self, picture: (u32, u32), screen: (u32, u32), frame: Frame) -> [f32; 4] {
        let (w, h) = match self {
            Self::Fill => return crop(picture, screen, frame),
            Self::Stretch => (1.0, 1.0),
            Self::Fit => {
                let (x, y) = largest(screen, picture);
                (1.0 / x, 1.0 / y)
            }
            Self::Center => (screen.0.max(1) as f32 / picture.0.max(1) as f32, screen.1.max(1) as f32 / picture.1.max(1) as f32),
        };
        [(1.0 - w) * 0.5, (1.0 - h) * 0.5, w, h]
    }
}

/// Where the shown rectangle sits in the picture, and how much of the picture it takes.
///
/// It is saved with the screen's wallpaper, so it is written as JSON: `{"x":0.5,"y":0.5,"zoom":1}`.
/// An absent field takes the centred value, which makes an old or partial file usable.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Horizontal position of the rectangle: 0 = against the left edge of the picture, 1 = against
    /// its right edge, 0.5 = centred (the rectangle can only move in the free space).
    pub x: f32,
    /// Vertical position of the rectangle: 0 = against the top edge of the picture, 1 = against its
    /// bottom edge, 0.5 = centred.
    pub y: f32,
    /// 1 = the largest rectangle with the screen's proportions; 2 = half as wide and half as tall.
    pub zoom: f32,
}

impl Default for Frame {
    fn default() -> Self {
        Self::CENTRED
    }
}

impl Frame {
    /// The frame of a screen that was never framed: the largest rectangle, centred.
    pub const CENTRED: Self = Self { x: 0.5, y: 0.5, zoom: 1.0 };
    /// The largest zoom a frame may ask for (a quarter of the largest rectangle at most).
    pub const MAX_ZOOM: f32 = 8.0;

    /// The frame with usable values: finite, inside the picture, zoom between 1 and `MAX_ZOOM`.
    ///
    /// A value that is not a number, or a zoom below 1, falls back to the centred frame's value.
    pub fn usable(self) -> Self {
        let or = |v: f32, d: f32| if v.is_finite() { v } else { d };
        Self {
            x: or(self.x, 0.5).clamp(0.0, 1.0),
            y: or(self.y, 0.5).clamp(0.0, 1.0),
            zoom: or(self.zoom, 1.0).clamp(1.0, Self::MAX_ZOOM),
        }
    }

    /// Whether the frame shows what an unframed screen shows.
    pub fn is_centred(self) -> bool {
        self == Self::CENTRED
    }
}

/// Size of the largest rectangle with the screen's proportions, in fractions of the picture.
pub fn largest(picture: (u32, u32), screen: (u32, u32)) -> (f32, f32) {
    let (tw, th) = (picture.0.max(1) as f32, picture.1.max(1) as f32);
    let (sw, sh) = (screen.0.max(1) as f32, screen.1.max(1) as f32);
    if tw / th > sw / sh {
        ((th * sw / sh) / tw, 1.0)
    } else {
        (1.0, (tw * sh / sw) / th)
    }
}

/// The rectangle of the picture a screen shows with `frame`: `[left, top, width, height]`.
///
/// The rectangle always has the screen's proportions, and is always inside the picture.
pub fn crop(picture: (u32, u32), screen: (u32, u32), frame: Frame) -> [f32; 4] {
    let frame = frame.usable();
    let (lw, lh) = largest(picture, screen);
    let (w, h) = ((lw / frame.zoom).min(1.0), (lh / frame.zoom).min(1.0));
    // The rectangle's centre goes from one edge of the free space to the other: `x = 0.5` is the
    // centred rectangle, written as the unframed screen has always computed it.
    let (free_x, free_y) = ((1.0 - w).max(0.0), (1.0 - h).max(0.0));
    let left = (free_x / 2.0 + (frame.x - 0.5) * free_x).clamp(0.0, free_x);
    let top = (free_y / 2.0 + (frame.y - 0.5) * free_y).clamp(0.0, free_y);
    [left, top, w, h]
}

/// A rectangle drawn by the user, brought to what a frame can show: the screen's proportions
/// (its height is kept, then it is brought back inside the picture), never larger than the
/// largest rectangle, never smaller than a `MAX_ZOOM` one, and never outside the picture.
///
/// A rectangle that is not a usable one (not a number, empty) gives the centred rectangle.
pub fn fit(picture: (u32, u32), screen: (u32, u32), rect: [f32; 4]) -> [f32; 4] {
    let [left, top, w, h] = rect;
    if ![left, top, w, h].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
        return crop(picture, screen, Frame::CENTRED);
    }
    let (lw, lh) = largest(picture, screen);
    let (mut w2, mut h2) = (h.min(1.0) * (lw / lh), h.min(1.0));
    if w2 > 1.0 {
        h2 /= w2;
        w2 = 1.0;
    }
    let min_h = lh / Frame::MAX_ZOOM;
    if h2 < min_h {
        w2 *= min_h / h2;
        h2 = min_h;
    }
    let (cx, cy) = (left + w / 2.0, top + h / 2.0);
    [
        (cx - w2 / 2.0).clamp(0.0, (1.0 - w2).max(0.0)),
        (cy - h2 / 2.0).clamp(0.0, (1.0 - h2).max(0.0)),
        w2,
        h2,
    ]
}

/// The frame that shows `rect` once it has been brought to what a frame can show.
pub fn frame_of(picture: (u32, u32), screen: (u32, u32), rect: [f32; 4]) -> Frame {
    let (lw, _) = largest(picture, screen);
    let [left, top, w, h] = fit(picture, screen, rect);
    // Where the rectangle's centre is, in the free space the rectangle can move in.
    let at = |centre: f32, free: f32| if free > 0.0 { (centre - 0.5) / free + 0.5 } else { 0.5 };
    Frame { x: at(left + w / 2.0, (1.0 - w).max(0.0)), y: at(top + h / 2.0, (1.0 - h).max(0.0)), zoom: lw / w }.usable()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rectangle's proportions in pixels, against the screen's.
    fn proportions(picture: (u32, u32), screen: (u32, u32), [_, _, w, h]: [f32; 4]) -> f32 {
        (w * picture.0 as f32) / (h * picture.1 as f32) / (screen.0 as f32 / screen.1 as f32)
    }

    /// A rectangle that stays inside the picture.
    fn inside([l, t, w, h]: [f32; 4]) -> bool {
        l >= -1e-6 && t >= -1e-6 && w > 0.0 && h > 0.0 && l + w <= 1.0 + 1e-6 && t + h <= 1.0 + 1e-6
    }

    const PICTURES: [(u32, u32); 5] = [(1920, 1080), (1080, 1920), (1000, 1000), (3840, 2160), (800, 600)];
    const SCREENS: [(u32, u32); 6] = [(1080, 1920), (1920, 1080), (2560, 1440), (1080, 1080), (3440, 1440), (2160, 3840)];

    #[test]
    fn a_frame_never_deforms_the_picture() {
        for picture in PICTURES {
            for screen in SCREENS {
                for i in 0..=10 {
                    for j in 0..=10 {
                        for &zoom in &[1.0, 1.5, 3.0, 8.0] {
                            let rect = crop(picture, screen, Frame { x: i as f32 / 10.0, y: j as f32 / 10.0, zoom });
                            let p = proportions(picture, screen, rect);
                            assert!((p - 1.0).abs() < 1e-4, "{picture:?} {screen:?} {rect:?} proportions {p}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_frame_never_leaves_the_picture() {
        for picture in PICTURES {
            for screen in SCREENS {
                for i in -5..=15 {
                    for j in -5..=15 {
                        for &zoom in &[0.1, 1.0, 2.0, 100.0] {
                            let rect = crop(picture, screen, Frame { x: i as f32 / 10.0, y: j as f32 / 10.0, zoom });
                            assert!(inside(rect), "{picture:?} {screen:?} {rect:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_centred_frame_is_the_largest_rectangle() {
        for picture in PICTURES {
            for screen in SCREENS {
                let [l, t, w, h] = crop(picture, screen, Frame::CENTRED);
                let (lw, lh) = largest(picture, screen);
                assert_eq!((w, h), (lw, lh));
                assert!((l - (1.0 - w) / 2.0).abs() < 1e-6 && (t - (1.0 - h) / 2.0).abs() < 1e-6, "{picture:?} {screen:?}");
            }
        }
    }

    #[test]
    fn a_landscape_picture_on_a_vertical_screen_shows_a_strip() {
        // 1920x1080 on 1080x1920: the whole height, a third of the width, in the middle.
        let rect = crop((1920, 1080), (1080, 1920), Frame::CENTRED);
        assert_eq!(rect, [0.341_796_88, 0.0, 0.31640625, 1.0]);
        // Moved to the left edge, then to the right one.
        assert_eq!(crop((1920, 1080), (1080, 1920), Frame { x: 0.0, y: 0.5, zoom: 1.0 }), [0.0, 0.0, 0.31640625, 1.0]);
        assert_eq!(crop((1920, 1080), (1080, 1920), Frame { x: 1.0, y: 0.5, zoom: 1.0 }), [0.68359375, 0.0, 0.31640625, 1.0]);
        // Twice as close: half the strip, centred where asked.
        let close = crop((1920, 1080), (1080, 1920), Frame { x: 0.5, y: 0.5, zoom: 2.0 });
        assert_eq!(close, [0.420_898_44, 0.25, 0.158_203_13, 0.5]);
    }

    #[test]
    fn a_zoom_below_one_or_not_a_number_is_the_centred_frame() {
        let picture = (1920, 1080);
        let screen = (1080, 1920);
        let centred = crop(picture, screen, Frame::CENTRED);
        for frame in [
            Frame { x: 0.5, y: 0.5, zoom: 0.0 },
            Frame { x: 0.5, y: 0.5, zoom: -3.0 },
            Frame { x: f32::NAN, y: 0.5, zoom: 1.0 },
            Frame { x: 0.5, y: f32::INFINITY, zoom: 1.0 },
            Frame { x: 0.5, y: 0.5, zoom: f32::NAN },
        ] {
            assert_eq!(crop(picture, screen, frame), centred, "{frame:?}");
        }
        assert_eq!(crop(picture, screen, Frame { x: 0.5, y: 0.5, zoom: 1e9 })[2], centred[2] / Frame::MAX_ZOOM);
    }

    #[test]
    fn a_drawn_rectangle_becomes_a_frame_that_shows_it() {
        for picture in PICTURES {
            for screen in SCREENS {
                for (l, t, w, h) in [(0.1, 0.2, 0.5, 0.9), (0.0, 0.0, 1.0, 1.0), (-0.4, 0.7, 2.0, 0.3), (0.6, 0.6, 0.01, 0.01)] {
                    let rect = fit(picture, screen, [l, t, w, h]);
                    assert!(inside(rect), "{picture:?} {screen:?} {rect:?}");
                    assert!((proportions(picture, screen, rect) - 1.0).abs() < 1e-4);
                    let again = crop(picture, screen, frame_of(picture, screen, [l, t, w, h]));
                    for (a, b) in rect.iter().zip(&again) {
                        assert!((a - b).abs() < 1e-5, "{picture:?} {screen:?} {rect:?} -> {again:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_drawn_rectangle_keeps_its_centre() {
        // A strip dragged to the right of a landscape picture shown on a vertical screen: it keeps
        // the centre it was drawn at (0,8 of the width), as far as the picture allows.
        let picture = (1920, 1080);
        let screen = (1080, 1920);
        let rect = fit(picture, screen, [0.7, 0.0, 0.2, 1.0]);
        assert_eq!(rect, [0.641_796_9, 0.0, 0.31640625, 1.0]);
        // Drawn past the right edge, it stops at the edge.
        assert_eq!(fit(picture, screen, [0.95, 0.0, 0.2, 1.0]), [0.68359375, 0.0, 0.31640625, 1.0]);
        // A zone that is too small is brought back to the smallest one a frame can show.
        let tiny = fit(picture, screen, [0.5, 0.5, 0.001, 0.001]);
        let (lw, lh) = largest(picture, screen);
        assert!((tiny[2] - lw / Frame::MAX_ZOOM).abs() < 1e-6 && (tiny[3] - lh / Frame::MAX_ZOOM).abs() < 1e-6);
        // An unusable rectangle is the centred one.
        assert_eq!(fit(picture, screen, [f32::NAN, 0.0, 1.0, 1.0]), crop(picture, screen, Frame::CENTRED));
        assert_eq!(fit(picture, screen, [0.0, 0.0, 0.0, 1.0]), crop(picture, screen, Frame::CENTRED));
    }

    #[test]
    fn a_frame_is_saved_and_read_back() {
        let frame = Frame { x: 0.25, y: 0.75, zoom: 2.5 };
        let json = serde_json::to_string(&frame).unwrap();
        assert_eq!(json, r#"{"x":0.25,"y":0.75,"zoom":2.5}"#);
        assert_eq!(serde_json::from_str::<Frame>(&json).unwrap(), frame);
        // A file without a frame, or with a part of it, is the centred frame or the part given.
        assert_eq!(serde_json::from_str::<Frame>("{}").unwrap(), Frame::CENTRED);
        assert_eq!(serde_json::from_str::<Frame>(r#"{"zoom":3}"#).unwrap(), Frame { x: 0.5, y: 0.5, zoom: 3.0 });
        assert!(Frame::default().is_centred() && !frame.is_centred());
    }
}
