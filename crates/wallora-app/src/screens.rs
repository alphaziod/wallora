//! The screens of the desktop, as Wayland tells them, and what each one shows.
//!
//! The screens are read from GDK (`gdk::Display::monitors()`): the Wayland path of GTK,
//! with no X11, no RandR and no X11 library in the application. GDK gives the name of the
//! connector (`DP-1`, `HDMI-A-1`…), the very names the GNOME extension and the player use
//! as the key of a screen's setup, the logical geometry — where the screen is and how big
//! it is — and the refresh rate. A screen GDK gives no name for is named by the desktop's
//! own reading (`wallora_desktop::gnome::screens`): the key is always the desktop's.
//!
//! What GDK does not tell is the panel's true pixels, the turn of the screen and the main
//! screen. Under Wayland, GTK computes the scale of a screen turned by a quarter turn as
//! the width of the panel over the width of the logical size: for such a screen the scale
//! GTK gives is not the desktop's scale, and the true pixels cannot be told from it. The
//! desktop's own reading (GNOME's mutter, over the session bus) gives them; it is used
//! when it can be reached, and the screen is then the one GDK sees, with the desktop's
//! panel, turn and scale.
//!
//! A screen plugged or unplugged is told by the list of the monitors itself
//! (`GListModel::items-changed`), and a screen turned or resized by the monitor's own
//! `notify` signals. The list is read again from time to time as well: a desktop that
//! does not send a signal must not leave the application in the dark.

use adw::prelude::*;
use crate::i18n::trf;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;
use wallora_desktop::assign::Setups;
use wallora_desktop::gnome;
use wallora_desktop::screens::{Diff, Screen};

/// Told about every change of the screens: the screens as they are now, and what changed.
type OnChange = Box<dyn Fn(&[Screen], &Diff)>;

/// How long the screens are waited for before they are read again.
const POLL: Duration = Duration::from_secs(3);

/// What GDK says of one screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// The name of the connector GDK gives: `DP-1`, `HDMI-A-1`… Empty when GDK gives none:
    /// the desktop's own reading then names the screen (see [`screens_from_with`]).
    pub connector: String,
    /// Where the screen is and how big it is, in logical pixels: x, y, width, height.
    pub logical: [f64; 4],
    /// The scale GTK uses on that screen.
    pub scale: f64,
    /// The refresh rate, in hertz.
    pub refresh_hz: Option<f64>,
}

/// The screen's panel — its true pixels before the turn — and how much it is turned.
///
/// GDK gives the logical size and the scale. A screen that is not turned has its panel for
/// its logical size times its scale. A screen turned by a quarter turn has its panel for
/// its logical size the other way round: GTK's scale is then the width of the panel over
/// the width of the logical size, and not the desktop's scale.
///
/// The desktop's own reading is better than any guess: it gives the panel and the turn
/// exactly. This is what is used when it can be reached.
pub fn panel_of(reading: &Reading) -> ((u32, u32), u64) {
    let (w, h) = (reading.logical[2].max(1.0), reading.logical[3].max(1.0));
    let scale = if reading.scale.is_finite() && reading.scale > 0.0 { reading.scale } else { 1.0 };
    (((w * scale).round() as u32, (h * scale).round() as u32), 0)
}

/// A reading of GDK as a screen of the desktop.
///
/// `desktop`: what the desktop itself says of that screen, when it can be reached
/// (GNOME). Its name, its panel, its turn, its scale and whether it is the main one are then
/// the desktop's; its logical geometry stays GDK's.
pub fn to_screen(reading: &Reading, desktop: Option<&gnome::Screen>) -> Screen {
    match desktop {
        Some(d) => {
            // The panel is the mode of the screen, before the turn.
            let panel = if d.transform % 2 == 1 { (d.native.1, d.native.0) } else { d.native };
            // The name is the desktop's own: it is the key the GNOME extension and the
            // players use, whatever GDK says (or does not say) of the connector.
            Screen::new(d.connector.clone(), reading.logical, panel, d.scale, d.transform, d.primary, reading.refresh_hz.or(d.refresh_hz))
        }
        None => {
            let (panel, transform) = panel_of(reading);
            Screen::new(reading.connector.clone(), reading.logical, panel, reading.scale, transform, false, reading.refresh_hz)
        }
    }
}

/// The screens as GDK sees them now.
///
/// The list of the monitors may change while it is read (a screen unplugged meanwhile): an
/// index that is not there any more gives no monitor, and is left out.
pub fn readings() -> Vec<Reading> {
    let Some(display) = gdk::Display::default() else { return Vec::new() };
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i)?.downcast::<gdk::Monitor>().ok())
        .map(|monitor| reading_of(&monitor))
        .collect()
}

/// What GDK says of one screen.
fn reading_of(monitor: &gdk::Monitor) -> Reading {
    let geometry = monitor.geometry();
    let millihertz = monitor.refresh_rate();
    Reading {
        // The name the compositor gives the output: the desktop's own connector (`DP-1`),
        // the one the GNOME extension and the players use. A desktop that gives no name
        // leaves it empty: it is named from the desktop's own reading instead.
        connector: monitor.connector().map(|c| c.to_string()).unwrap_or_default(),
        logical: [f64::from(geometry.x()), f64::from(geometry.y()), f64::from(geometry.width()), f64::from(geometry.height())],
        scale: monitor.scale(),
        refresh_hz: (millihertz > 0).then(|| f64::from(millihertz) / 1000.0),
    }
}

/// The screens of the desktop now (GTK must be started).
pub fn now() -> Vec<Screen> {
    screens_from_with(&readings(), desktop().as_deref())
}

/// What the desktop itself says of its screens: the panel's true pixels, the turn and the
/// main screen. None when the desktop is not GNOME, or cannot be reached.
fn desktop() -> Option<Vec<gnome::Screen>> {
    let bus = gnome::bus()?;
    gnome::screens(&bus)
}

/// The screens of the desktop, from a reading of GDK and the desktop's own reading.
///
/// A screen GDK names is looked up in the desktop's reading by that name. A screen GDK gives
/// no name for is the desktop's screen at the same place, and takes its name. A desktop's
/// screen is taken once only: two screens side by side (a mirror) must not both become the
/// same one. A screen that is in neither keeps what GDK says of it.
pub fn screens_from_with(readings: &[Reading], desktop: Option<&[gnome::Screen]>) -> Vec<Screen> {
    let desktop = desktop.unwrap_or(&[]);
    let mut taken = vec![false; desktop.len()];
    let mut out = Vec::with_capacity(readings.len());
    for (at, reading) in readings.iter().enumerate() {
        let found = if reading.connector.is_empty() {
            desktop.iter().enumerate().find(|(i, s)| !taken[*i] && s.logical.iter().zip(reading.logical).all(|(a, b)| (a - b).abs() <= 1.0))
        } else {
            desktop.iter().enumerate().find(|(i, s)| !taken[*i] && s.connector == reading.connector)
        };
        match found {
            Some((i, screen)) => {
                taken[i] = true;
                out.push(to_screen(reading, Some(screen)));
            }
            None => {
                let mut screen = to_screen(reading, None);
                if screen.connector.is_empty() {
                    // A desktop that names nothing: the name is the one the player gives an
                    // output without a name.
                    screen.connector = format!("output-{at}");
                }
                out.push(screen);
            }
        }
    }
    out
}

/// The screens of the desktop, and the way their changes are noticed.
pub struct Watcher {
    inner: Rc<Inner>,
}

/// What the watcher knows.
struct Inner {
    /// The list of the monitors.
    monitors: gio::ListModel,
    /// The screens as they were read last, and the desktop's own reading they came from.
    known: RefCell<Known>,
    /// Told about every change of the screens.
    on_change: OnChange,
    /// The signals of the monitors, dropped when the monitors are replaced.
    watched: RefCell<Vec<(gdk::Monitor, Vec<glib::SignalHandlerId>)>>,
    /// The timer that reads the screens again.
    tick: RefCell<Option<glib::SourceId>>,
}

/// What a watcher knows of the screens, without the GDK objects: the screens as they were
/// read last.
#[derive(Default)]
struct Known {
    /// The screens as they were read last.
    screens: Vec<Screen>,
    /// The desktop's own reading, as it was read last.
    desktop: Option<Vec<gnome::Screen>>,
}

impl Known {
    /// Reads the screens again, from a reading of GDK and the desktop's own reading, and
    /// says what changed. None when nothing changed.
    fn update(&mut self, readings: &[Reading], desktop: Option<Vec<gnome::Screen>>) -> Option<(Vec<Screen>, Diff)> {
        // A desktop that cannot be read now is not a desktop that changed: what it said last
        // is kept. Otherwise every screen would be replaced by a guess of GDK's — a turned
        // screen would lose its panel and its turn, the main one its place — and the change
        // would be told as a change of the screens, which did not happen.
        if desktop.is_some() {
            self.desktop = desktop;
        }
        // What is compared is the screens themselves, not what GDK says of them: the main
        // screen and the turn of a screen are the desktop's, and GDK does not change when
        // they do.
        let now = screens_from_with(readings, self.desktop.as_deref());
        let diff = wallora_desktop::screens::diff(&self.screens, &now);
        if diff.is_empty() {
            return None;
        }
        self.screens = now.clone();
        Some((now, diff))
    }
}

impl Watcher {
    /// Watches the screens of the desktop. `on_change` is called with the screens as they
    /// are now and with what changed, every time they change.
    pub fn new(on_change: impl Fn(&[Screen], &Diff) + 'static) -> Option<Self> {
        let display = gdk::Display::default()?;
        let monitors = display.monitors();
        let inner = Rc::new(Inner {
            monitors: monitors.clone(),
            known: RefCell::new(Known::default()),
            on_change: Box::new(on_change),
            watched: RefCell::new(Vec::new()),
            tick: RefCell::new(None),
        });
        let weak = Rc::downgrade(&inner);
        // The list of the monitors itself: it changes when a screen is plugged or unplugged.
        let watching = weak.clone();
        monitors.connect_items_changed(move |_model, _at, _removed, _added| {
            let Some(inner) = watching.upgrade() else { return };
            inner.watch_monitors(&watching);
            inner.read();
        });
        inner.watch_monitors(&weak);
        inner.read();
        // The screens are read again from time to time: a signal the desktop does not send
        // (a screen turned by the desktop itself) must not be missed.
        let weak = Rc::downgrade(&inner);
        let tick = glib::timeout_add_local(POLL, move || {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            inner.read();
            glib::ControlFlow::Continue
        });
        *inner.tick.borrow_mut() = Some(tick);
        Some(Watcher { inner })
    }

    /// The screens of the desktop, as they were read last.
    pub fn screens(&self) -> Vec<Screen> {
        self.inner.known.borrow().screens.clone()
    }
}

impl Inner {
    /// Reads the screens again and tells what changed.
    fn read(&self) {
        let readings = readings();
        let desktop = desktop();
        let Some((now, diff)) = self.known.borrow_mut().update(&readings, desktop) else { return };
        (self.on_change)(&now, &diff);
    }

    /// Connects the signals of the monitors: a screen turned or resized tells it.
    fn watch_monitors(&self, weak: &Weak<Inner>) {
        let mut watched = self.watched.borrow_mut();
        // The monitors of the list may have been replaced: their signals are connected again.
        for (monitor, ids) in watched.drain(..) {
            for id in ids {
                monitor.disconnect(id);
            }
        }
        for monitor in monitors_of(&self.monitors) {
            let ids = vec![monitor.connect_geometry_notify(tell(weak)), monitor.connect_scale_notify(tell(weak)), monitor.connect_refresh_rate_notify(tell(weak))];
            watched.push((monitor, ids));
        }
    }
}

/// A handler that reads the screens again.
fn tell(weak: &Weak<Inner>) -> Box<dyn Fn(&gdk::Monitor)> {
    let weak = weak.clone();
    Box::new(move |_monitor| {
        if let Some(inner) = weak.upgrade() {
            inner.read();
        }
    })
}

/// The monitors of the list.
fn monitors_of(model: &gio::ListModel) -> Vec<gdk::Monitor> {
    (0..model.n_items()).filter_map(|i| model.item(i)?.downcast::<gdk::Monitor>().ok()).collect()
}

// ---------- what each screen shows ----------

/// The file the setups of the screens are written to.
pub fn setups_path() -> Option<PathBuf> {
    Setups::path()
}

/// The setups of the screens, read from the file. A file that cannot be read leaves every
/// screen showing the wallpaper Wallora was started with.
pub fn load_setups(path: &Path) -> Setups {
    let Ok(text) = std::fs::read_to_string(path) else { return Setups::default() };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => Setups::from_json(&value),
        Err(e) => {
            eprintln!("screens file not read ({e}): every screen shows the wallpaper Wallora was started with");
            Setups::default()
        }
    }
}

/// Writes the setups of the screens. The file is written in one step, so that a crash
/// leaves the setups that were there whole.
pub fn save_setups(setups: &Setups, path: &Path) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&setups.to_json()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::atomic::write_atomic(path, text.as_bytes())
}

/// Gives a screen a wallpaper of its own (`None`: the one Wallora was started with).
///
/// The path must be absolute: the file is read by other programs, started from anywhere.
pub fn set_wallpaper(setups: &mut Setups, connector: &str, wallpaper: Option<PathBuf>) -> Result<(), String> {
    if let Some(path) = &wallpaper
        && !path.is_absolute()
    {
        return Err(trf("« {0} » n'est pas un chemin absolu : le fond ne serait pas trouvé par le lecteur.", &[&path.display().to_string()]));
    }
    setups.set_wallpaper(connector, wallpaper);
    Ok(())
}

/// The part of the picture a screen shows.
pub fn set_frame(setups: &mut Setups, connector: &str, frame: wallora_scene::framing::Frame) {
    setups.set_frame(connector, frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wallora_desktop::screens::{Change, Orientation};
    use wallora_scene::framing::Frame;

    /// A reading of a screen.
    fn reading(connector: &str, logical: [f64; 4], scale: f64) -> Reading {
        Reading { connector: connector.to_owned(), logical, scale, refresh_hz: Some(60.0) }
    }

    /// What GNOME says of a screen: its panel, its turn and its scale.
    fn desktop_screen(connector: &str, native: (u32, u32), transform: u64, scale: f64) -> gnome::Screen {
        gnome::Screen {
            logical: [0.0, 0.0, native.0 as f64, native.1 as f64],
            native,
            scale,
            refresh_hz: Some(60.0),
            transform,
            primary: false,
            connector: connector.to_owned(),
        }
    }

    /// What GNOME says of a screen: where it is, its panel, its turn, its scale.
    fn desktop_at(connector: &str, logical: [f64; 4], native: (u32, u32), transform: u64, scale: f64, primary: bool) -> gnome::Screen {
        gnome::Screen { logical, native, scale, refresh_hz: Some(60.0), transform, primary, connector: connector.to_owned() }
    }

    #[test]
    fn a_screen_that_is_not_turned_keeps_its_panel_and_its_scale() {
        // A 2560 × 1440 screen at 125 %: the logical size is 2048 × 1152.
        let reading = reading("DP-1", [0.0, 360.0, 2048.0, 1152.0], 1.25);
        let screen = to_screen(&reading, None);
        assert_eq!(screen.connector, "DP-1");
        assert_eq!(screen.logical, [0.0, 360.0, 2048.0, 1152.0]);
        assert_eq!(screen.panel, (2560, 1440));
        assert_eq!(screen.native, (2560, 1440));
        assert_eq!(screen.scale, 1.25);
        assert_eq!(screen.transform, 0);
        assert_eq!(screen.orientation, Orientation::Landscape);
        assert_eq!(screen.refresh_hz, Some(60.0));
    }

    #[test]
    fn a_turned_screen_shows_its_panel_the_other_way_round() {
        // A 1920 × 1080 panel turned by a quarter turn: it shows 1080 × 1920.
        let reading = reading("DP-2", [2048.0, 0.0, 1080.0, 1920.0], 1920.0 / 1080.0);
        let desktop = desktop_screen("DP-2", (1080, 1920), 1, 1.0);
        let screen = to_screen(&reading, Some(&desktop));
        // The panel is the mode, before the turn.
        assert_eq!(screen.panel, (1920, 1080));
        assert_eq!(screen.native, (1080, 1920));
        assert_eq!(screen.transform, 1);
        assert_eq!(screen.orientation, Orientation::Portrait);
        // The scale is the desktop's, not the one GTK computes for a turned screen.
        assert_eq!(screen.scale, 1.0);
        // The geometry is GDK's: the size the desktop lays the screen out with.
        assert_eq!(screen.logical, [2048.0, 0.0, 1080.0, 1920.0]);
    }

    #[test]
    fn the_main_screen_is_the_one_the_desktop_names() {
        let mut desktop = desktop_screen("DP-2", (1080, 1920), 1, 1.0);
        desktop.primary = true;
        let reading = reading("DP-2", [2048.0, 0.0, 1080.0, 1920.0], 1.0);
        assert!(to_screen(&reading, Some(&desktop)).primary);
        assert!(!to_screen(&reading, None).primary);
    }

    #[test]
    fn a_screen_that_changes_is_told() {
        // The screens of the desktop, read twice.
        let before = [to_screen(&reading("DP-1", [0.0, 0.0, 2048.0, 1152.0], 1.25), None)];
        let after = [
            to_screen(&reading("DP-1", [0.0, 0.0, 2048.0, 1152.0], 1.25), None),
            to_screen(&reading("DP-2", [2048.0, 0.0, 1080.0, 1920.0], 1.0), None),
        ];
        let diff = wallora_desktop::screens::diff(&before, &after);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].connector, "DP-2");
        assert!(diff.removed.is_empty() && diff.changed.is_empty());
        assert_eq!(diff.lines(), ["DP-2 added"]);

        // Unplugged again.
        let diff = wallora_desktop::screens::diff(&after, &before);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].connector, "DP-2");
        assert_eq!(diff.lines(), ["DP-2 removed"]);

        // Turned: the size and the orientation changed.
        let turned = to_screen(&reading("DP-1", [0.0, 0.0, 1152.0, 2048.0], 1.0), None);
        let diff = wallora_desktop::screens::diff(&before, &[turned]);
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].after.orientation, Orientation::Portrait);
        assert!(diff.changed[0].changes.contains(&wallora_desktop::screens::Change::Orientation));
    }

    #[test]
    fn the_setups_are_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("wallora-screens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");

        // Nothing is written yet: every screen shows the wallpaper Wallora was started with.
        let mut setups = load_setups(&path);
        assert!(setups.is_empty());
        assert_eq!(setups.frame("DP-1"), Frame::CENTRED);

        // A wallpaper of its own and a framing.
        set_wallpaper(&mut setups, "DP-1", Some(PathBuf::from("/wallpapers/one"))).unwrap();
        set_frame(&mut setups, "DP-1", Frame { x: 0.25, y: 0.75, zoom: 2.0 });
        save_setups(&setups, &path).unwrap();
        let again = load_setups(&path);
        assert_eq!(again.wallpaper("DP-1", Path::new("/wallpapers/default")), Path::new("/wallpapers/one"));
        assert_eq!(again.frame("DP-1"), Frame { x: 0.25, y: 0.75, zoom: 2.0 });

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_zone_of_the_selector_comes_back_as_the_frame_that_is_saved() {
        use wallora_scene::framing::{crop, frame_of};
        // A landscape wallpaper on a vertical screen: the zone the user drew on it.
        let picture = (1920, 1080);
        let screen = (1080, 1920);
        let zone = crop(picture, screen, Frame { x: 0.3, y: 0.7, zoom: 2.0 });
        let frame = frame_of(picture, screen, zone);

        let dir = std::env::temp_dir().join(format!("wallora-screens-frame-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");
        let mut setups = Setups::default();
        set_frame(&mut setups, "DP-2", frame);
        save_setups(&setups, &path).unwrap();

        // The file gives the frame back, and the frame shows the zone that was drawn.
        let again = load_setups(&path);
        assert_eq!(again.frame("DP-2"), frame);
        let shown = crop(picture, screen, again.frame("DP-2"));
        for (a, b) in zone.iter().zip(shown.iter()) {
            assert!((a - b).abs() < 1e-5, "{zone:?} -> {shown:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_entry_of_a_screen_that_is_not_there_is_kept() {
        let dir = std::env::temp_dir().join(format!("wallora-screens-absent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");

        let mut setups = Setups::default();
        set_wallpaper(&mut setups, "DP-9", Some(PathBuf::from("/wallpapers/nine"))).unwrap();
        save_setups(&setups, &path).unwrap();
        // The screen is not plugged in: its entry is still there, for when it is.
        let again = load_setups(&path);
        assert!(again.get("DP-9").is_some());
        assert_eq!(again.wallpaper("DP-9", Path::new("/wallpapers/default")), Path::new("/wallpapers/nine"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_relative_wallpaper_is_refused() {
        let mut setups = Setups::default();
        assert!(set_wallpaper(&mut setups, "DP-1", Some(PathBuf::from("relative/path"))).is_err());
        // Nothing was written: the screen shows what it showed.
        assert!(setups.get("DP-1").is_none());
        // An absolute one is kept.
        assert!(set_wallpaper(&mut setups, "DP-1", Some(PathBuf::from("/wallpapers/one"))).is_ok());
        assert!(setups.get("DP-1").is_some());
    }

    #[test]
    fn a_relative_wallpaper_is_left_out_when_the_file_is_read() {
        // The file is written by another program: a relative path is not understood.
        let dir = std::env::temp_dir().join(format!("wallora-screens-relative-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");
        std::fs::write(&path, r#"{"screens": {"DP-1": {"wallpaper": "relative/path"}, "DP-2": {"wallpaper": "/absolute/path"}}}"#).unwrap();
        let setups = load_setups(&path);
        assert!(setups.get("DP-1").is_none());
        assert_eq!(setups.wallpaper("DP-2", Path::new("/wallpapers/default")), Path::new("/absolute/path"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_leaves_the_screens_alone() {
        let dir = std::env::temp_dir().join(format!("wallora-screens-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");
        std::fs::write(&path, "not json at all").unwrap();
        assert!(load_setups(&path).is_empty());
        // No file at all: the same.
        assert!(load_setups(&dir.join("nothing.json")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_screen_gdk_gives_no_name_for_is_named_by_the_desktop() {
        // GDK gives no connector for the second screen: the desktop's own reading names it,
        // and its panel, its turn and its scale are the desktop's.
        let named = reading("DP-1", [0.0, 360.0, 2048.0, 1152.0], 1.25);
        let unnamed = Reading { connector: String::new(), logical: [2048.0, 0.0, 1080.0, 1920.0], scale: 1920.0 / 1080.0, refresh_hz: Some(60.0) };
        let desktop = [
            desktop_at("DP-1", [0.0, 360.0, 2048.0, 1152.0], (2560, 1440), 0, 1.25, true),
            desktop_at("DP-2", [2048.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1, 1.0, false),
        ];
        let screens = screens_from_with(&[named, unnamed], Some(&desktop));
        assert_eq!(screens[1].connector, "DP-2", "the screen GDK does not name is named by the desktop");
        assert_eq!(screens[1].panel, (1920, 1080));
        assert_eq!(screens[1].transform, 1);
        assert_eq!(screens[1].scale, 1.0);
        assert_eq!(screens[1].orientation, Orientation::Portrait);
        // The other screen is not touched by it.
        assert_eq!(screens[0].connector, "DP-1");
        assert!(screens[0].primary);
        assert_eq!(screens[0].panel, (2560, 1440));
    }

    #[test]
    fn a_screen_that_becomes_the_main_one_is_told_even_when_gdk_says_the_same() {
        // GDK says exactly the same before and after: what changed is the desktop's own
        // reading (the main screen), and it must still be told.
        let readings = [reading("DP-1", [0.0, 360.0, 2048.0, 1152.0], 1.25)];
        let mut known = Known::default();
        let before = [desktop_at("DP-1", [0.0, 360.0, 2048.0, 1152.0], (2560, 1440), 0, 1.25, false)];
        assert!(known.update(&readings, Some(before.to_vec())).is_some());
        let after = [desktop_at("DP-1", [0.0, 360.0, 2048.0, 1152.0], (2560, 1440), 0, 1.25, true)];
        let (_, diff) = known.update(&readings, Some(after.to_vec())).expect("the main screen changed");
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].changes, [Change::Primary]);
    }

    #[test]
    fn a_desktop_that_cannot_be_read_does_not_change_the_screens() {
        // A screen turned by a quarter turn, as the desktop knows it.
        let readings = [Reading { connector: "DP-2".into(), logical: [2048.0, 0.0, 1080.0, 1920.0], scale: 1920.0 / 1080.0, refresh_hz: Some(60.0) }];
        let mut known = Known::default();
        let desktop = [desktop_at("DP-2", [2048.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1, 1.0, true)];
        known.update(&readings, Some(desktop.to_vec())).unwrap();
        // The desktop cannot be read now (the shell is restarting, the bus answers nothing):
        // what is known of the screen is not replaced by a guess of GDK's.
        assert!(known.update(&readings, None).is_none(), "nothing is known to have changed");
        assert_eq!(known.screens[0].panel, (1920, 1080));
        assert_eq!(known.screens[0].transform, 1);
        assert!(known.screens[0].primary);
    }

    #[test]
    fn the_orientation_is_the_one_of_the_panel_turned() {
        // Whatever the turn, the shape of the screen is its panel's, turned: this fails if
        // the orientation is deduced from anything else (the logical size, GDK's scale…).
        for transform in 0..8u64 {
            let panel = (1920, 1080);
            let native = wallora_desktop::screens::displayed(panel, transform);
            let reading = Reading { connector: "DP-1".into(), logical: [0.0, 0.0, native.0 as f64, native.1 as f64], scale: 1.0, refresh_hz: Some(60.0) };
            let screen = to_screen(&reading, Some(&desktop_at("DP-1", reading.logical, native, transform, 1.0, false)));
            assert_eq!(screen.panel, panel, "transform {transform}");
            assert_eq!(screen.native, native, "transform {transform}");
            assert_eq!(screen.orientation, wallora_desktop::screens::orientation(panel, transform), "transform {transform}");
            // A panel wider than tall, turned by a quarter turn, is never landscape.
            let expected = if transform % 2 == 1 { Orientation::Portrait } else { Orientation::Landscape };
            assert_eq!(screen.orientation, expected, "transform {transform}");
        }
        // What GDK alone says: a portrait panel that is not turned stays portrait, a square
        // one stays square.
        let portrait = Reading { connector: "DP-1".into(), logical: [0.0, 0.0, 1080.0, 1920.0], scale: 1.0, refresh_hz: Some(60.0) };
        assert_eq!(to_screen(&portrait, None).orientation, Orientation::Portrait);
        assert_eq!(to_screen(&portrait, None).panel, (1080, 1920));
        let square = Reading { connector: "DP-1".into(), logical: [0.0, 0.0, 1000.0, 1000.0], scale: 1.0, refresh_hz: Some(60.0) };
        assert_eq!(to_screen(&square, None).orientation, Orientation::Square);
    }

    #[test]
    fn every_change_of_a_screen_is_told() {
        // One screen, read before and after each change, as the desktop says it.
        let at = |logical: [f64; 4], native: (u32, u32), transform: u64, scale: f64, primary: bool, hz: f64| {
            let reading = Reading { connector: "DP-1".into(), logical, scale, refresh_hz: Some(hz) };
            to_screen(&reading, Some(&desktop_at("DP-1", logical, native, transform, scale, primary)))
        };
        let before = [at([0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, false, 60.0)];
        let changes = |after: [Screen; 1]| {
            let d = wallora_desktop::screens::diff(&before, &after);
            assert!(d.added.is_empty() && d.removed.is_empty());
            assert_eq!(d.changed.len(), 1);
            d.changed[0].changes.clone()
        };
        // Turned by a quarter turn: the true size, the shape and the turn.
        assert_eq!(changes([at([0.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1, 1.0, false, 60.0)]), [Change::Resolution, Change::LogicalSize, Change::Orientation, Change::Transform]);
        // Moved.
        assert_eq!(changes([at([1920.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, false, 60.0)]), [Change::Position]);
        // Scaled: the true pixels stay, the logical size follows the scale.
        assert_eq!(changes([at([0.0, 0.0, 1536.0, 864.0], (1920, 1080), 0, 1.25, false, 60.0)]), [Change::LogicalSize, Change::Scale]);
        // Refresh rate.
        assert_eq!(changes([at([0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, false, 144.0)]), [Change::Refresh]);
        // Main screen.
        assert_eq!(changes([at([0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, true, 60.0)]), [Change::Primary]);
        // Resolution.
        assert_eq!(changes([at([0.0, 0.0, 2560.0, 1440.0], (2560, 1440), 0, 1.0, false, 60.0)]), [Change::Resolution, Change::LogicalSize]);
        // Nothing changed: nothing is told.
        assert!(wallora_desktop::screens::diff(&before, &before).is_empty());
    }

    #[test]
    fn a_screen_plugged_in_and_unplugged_is_told() {
        let mut known = Known::default();
        let one = [reading("DP-1", [0.0, 0.0, 1920.0, 1080.0], 1.0)];
        let two = [reading("DP-1", [0.0, 0.0, 1920.0, 1080.0], 1.0), reading("HDMI-A-1", [1920.0, 0.0, 1920.0, 1080.0], 1.0)];
        let (_, diff) = known.update(&one, None).unwrap();
        assert_eq!(diff.lines(), ["DP-1 added"]);
        let (_, diff) = known.update(&two, None).unwrap();
        assert_eq!(diff.lines(), ["HDMI-A-1 added"]);
        // Unplugged: it is told as removed, and the other one is not touched.
        let (now, diff) = known.update(&one, None).unwrap();
        assert_eq!(diff.lines(), ["HDMI-A-1 removed"]);
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].connector, "DP-1");
        // Nothing changed: nothing is told.
        assert!(known.update(&one, None).is_none());
    }

    #[test]
    fn two_screens_gdk_does_not_name_are_not_taken_for_the_same_one() {
        // A mirror: the two readings are at the same place, and the desktop knows two
        // screens there. Each one takes a screen of its own.
        let unnamed = || Reading { connector: String::new(), logical: [0.0, 0.0, 1920.0, 1080.0], scale: 1.0, refresh_hz: Some(60.0) };
        let desktop = [desktop_at("DP-1", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, true), desktop_at("DP-2", [0.0, 0.0, 1920.0, 1080.0], (1920, 1080), 0, 1.0, false)];
        let screens = screens_from_with(&[unnamed(), unnamed()], Some(&desktop));
        assert_eq!(screens.iter().map(|s| s.connector.as_str()).collect::<Vec<_>>(), ["DP-1", "DP-2"]);
        assert!(screens[0].primary && !screens[1].primary);
    }

    #[test]
    fn a_screen_that_goes_away_while_it_is_read_does_not_take_anothers_place() {
        // GDK still lists a screen the desktop does not know any more (it was unplugged
        // while the screens were being read): the others keep what the desktop says of them.
        let readings = [
            reading("DP-1", [0.0, 0.0, 2048.0, 1152.0], 1.25),
            Reading { connector: String::new(), logical: [2048.0, 0.0, 1080.0, 1920.0], scale: 1.0, refresh_hz: Some(60.0) },
        ];
        let desktop = [desktop_at("DP-1", [0.0, 0.0, 2048.0, 1152.0], (2560, 1440), 0, 1.25, true)];
        let screens = screens_from_with(&readings, Some(&desktop));
        // The screen the desktop knows is untouched.
        assert_eq!(screens[0].connector, "DP-1");
        assert_eq!(screens[0].panel, (2560, 1440));
        assert!(screens[0].primary);
        // The one that went away does not take its name: it keeps what GDK says of it.
        assert_eq!(screens[1].connector, "output-1");
        assert!(!screens[1].primary);
        // And it is the desktop's screen again when it is read once more.
        let desktop = [desktop_at("DP-1", [0.0, 0.0, 2048.0, 1152.0], (2560, 1440), 0, 1.25, true), desktop_at("DP-2", [2048.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1, 1.0, false)];
        assert_eq!(screens_from_with(&readings, Some(&desktop))[1].connector, "DP-2");
    }

    #[test]
    fn the_key_of_a_screen_is_the_connector_the_players_read() {
        let dir = std::env::temp_dir().join(format!("wallora-screens-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("screens.json");
        // The real configuration is never written to: what it holds before is what it holds
        // after.
        let real = setups_path();
        let stamp = real.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| (m.len(), m.modified().ok()));

        // A screen GDK does not name: the key is the one the desktop gives it.
        let readings = [Reading { connector: String::new(), logical: [2048.0, 0.0, 1080.0, 1920.0], scale: 1.0, refresh_hz: Some(60.0) }];
        let desktop = [desktop_at("DP-2", [2048.0, 0.0, 1080.0, 1920.0], (1080, 1920), 1, 1.0, false)];
        let screens = screens_from_with(&readings, Some(&desktop));
        let mut setups = Setups::default();
        set_wallpaper(&mut setups, &screens[0].connector, Some(PathBuf::from("/wallpapers/two"))).unwrap();
        save_setups(&setups, &path).unwrap();

        // What a player reads: the file, by the connector it names its output with.
        let again = load_setups(&path);
        assert_eq!(again.wallpaper("DP-2", Path::new("/wallpapers/one")), Path::new("/wallpapers/two"));
        assert_eq!(again.frame("DP-2"), Frame::CENTRED);
        // A relative path is refused, and an entry of a screen that is not there is kept.
        assert!(set_wallpaper(&mut setups, "DP-9", Some(PathBuf::from("relative/path"))).is_err());
        assert!(setups.get("DP-9").is_none());
        set_wallpaper(&mut setups, "DP-9", Some(PathBuf::from("/wallpapers/nine"))).unwrap();
        save_setups(&setups, &path).unwrap();
        assert!(load_setups(&path).get("DP-9").is_some());
        // The file is written in one step: no temporary file is left behind.
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["screens.json"], "{left:?}");

        let after = real.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| (m.len(), m.modified().ok()));
        assert_eq!(stamp, after, "the real configuration was not written to");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whether GDK's connectors are the desktop's own: read on a live session only, when
    /// `WALLORA_SCREENS_LIVE` is set — it opens the session's display, so the test suite
    /// never runs it.
    #[test]
    fn gdk_and_the_desktop_name_the_screens_the_same() {
        if std::env::var_os("WALLORA_SCREENS_LIVE").is_none() {
            return;
        }
        if gtk::init().is_err() {
            return;
        }
        let Some(desktop) = desktop() else { return };
        let readings = readings();
        assert!(!readings.is_empty(), "no screen was read from GDK");
        for reading in &readings {
            assert!(desktop.iter().any(|s| s.connector == reading.connector), "GDK names a screen the desktop does not know: {reading:?}");
        }
    }
}
