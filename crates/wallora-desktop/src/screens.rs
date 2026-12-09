//! One model of the screens, the same under GNOME, Wayland and X11.
//!
//! A screen is known by its connector (`DP-1`, `HDMI-A-1`…), the name the desktop gives
//! it and the name the Wallora GNOME extension places the wallpaper windows by. What else
//! it holds — where it is, how big it is, how it is turned — is read the same way whatever
//! the desktop is, so a change of screen is told the same way too.

/// How a screen is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// Wider than tall.
    Landscape,
    /// Taller than wide.
    Portrait,
    /// As wide as tall.
    Square,
}

impl Orientation {
    /// The name of the orientation, as it is written in the logs and the reports.
    pub fn name(self) -> &'static str {
        match self {
            Orientation::Landscape => "landscape",
            Orientation::Portrait => "portrait",
            Orientation::Square => "square",
        }
    }
}

/// The true pixels of a screen, as it shows them: a screen turned by a quarter turn shows
/// its panel the other way round.
pub fn displayed(panel: (u32, u32), transform: u64) -> (u32, u32) {
    if transform % 2 == 1 { (panel.1, panel.0) } else { panel }
}

/// How a screen is laid out, from the size of its panel and the way it is turned: a panel
/// turned by a quarter turn (90° or 270°, with or without a flip) shows its size the other
/// way round, and a square panel stays square.
pub fn orientation(panel: (u32, u32), transform: u64) -> Orientation {
    let (w, h) = displayed(panel, transform);
    if w > h {
        Orientation::Landscape
    } else if h > w {
        Orientation::Portrait
    } else {
        Orientation::Square
    }
}

/// A screen of the desktop, as the desktop lays it out.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// The screen's identity: its connector, as the desktop names it.
    pub connector: String,
    /// Position and size in logical pixels: x, y, width, height.
    pub logical: [f64; 4],
    /// The screen's true pixels, as it shows them (turned like it is).
    pub native: (u32, u32),
    /// The panel's true pixels, before the turn.
    pub panel: (u32, u32),
    /// The desktop's scale on this screen.
    pub scale: f64,
    /// The way the screen is turned: 0 normal, 1 = 90°, 2 = 180°, 3 = 270°, 4 and more:
    /// flipped.
    pub transform: u64,
    /// The desktop's main screen (where its windows open).
    pub primary: bool,
    /// The screen's refresh rate, in hertz.
    pub refresh_hz: Option<f64>,
    /// How the screen is laid out, from its size and its turn.
    pub orientation: Orientation,
}

impl Screen {
    /// A screen of `panel` true pixels, turned by `transform`, at `logical` (x, y,
    /// width, height) in logical pixels, at `scale`.
    pub fn new(
        connector: impl Into<String>,
        logical: [f64; 4],
        panel: (u32, u32),
        scale: f64,
        transform: u64,
        primary: bool,
        refresh_hz: Option<f64>,
    ) -> Self {
        Self {
            connector: connector.into(),
            logical,
            native: displayed(panel, transform),
            panel,
            scale,
            transform,
            primary,
            refresh_hz,
            orientation: orientation(panel, transform),
        }
    }

    /// The screen's logical position: x, y.
    pub fn position(&self) -> (f64, f64) {
        (self.logical[0], self.logical[1])
    }

    /// The screen's logical size: width, height.
    pub fn size(&self) -> (f64, f64) {
        (self.logical[2], self.logical[3])
    }
}

impl From<&crate::gnome::Screen> for Screen {
    /// GNOME's true size is the one the screen shows: the panel's is the other way round on
    /// a screen turned by a quarter turn.
    fn from(s: &crate::gnome::Screen) -> Self {
        let panel = if s.transform % 2 == 1 { (s.native.1, s.native.0) } else { s.native };
        Self::new(s.connector.clone(), s.logical, panel, s.scale, s.transform, s.primary, s.refresh_hz)
    }
}

/// What changed on a screen between two readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The screen's true size changed.
    Resolution,
    /// The screen's logical size changed.
    LogicalSize,
    /// The screen moved.
    Position,
    /// The screen's orientation changed (it was turned, or its panel is not square).
    Orientation,
    /// The desktop's scale on the screen changed.
    Scale,
    /// The screen was turned.
    Transform,
    /// The screen's refresh rate changed.
    Refresh,
    /// The screen became the desktop's main one, or stopped being it.
    Primary,
}

impl Change {
    /// The name of the change, as it is written in the logs.
    pub fn name(self) -> &'static str {
        match self {
            Change::Resolution => "resolution",
            Change::LogicalSize => "logical size",
            Change::Position => "position",
            Change::Orientation => "orientation",
            Change::Scale => "scale",
            Change::Transform => "transform",
            Change::Refresh => "refresh rate",
            Change::Primary => "primary",
        }
    }
}

/// A screen that changed: how it was, how it is now, and what changed on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    pub before: Screen,
    pub after: Screen,
    /// What changed on the screen.
    pub changes: Vec<Change>,
}

/// The difference between two readings of the screens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    /// The screens that appeared.
    pub added: Vec<Screen>,
    /// The screens that went away.
    pub removed: Vec<Screen>,
    /// The screens that changed.
    pub changed: Vec<Changed>,
}

impl Diff {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    /// A line per change, for the log.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for s in &self.added {
            out.push(format!("{} added", s.connector));
        }
        for s in &self.removed {
            out.push(format!("{} removed", s.connector));
        }
        for c in &self.changed {
            let what = c.changes.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ");
            out.push(format!("{} changed ({what})", c.after.connector));
        }
        out
    }
}

/// What changed between two readings of the same screen.
fn changes(before: &Screen, after: &Screen) -> Vec<Change> {
    let mut out = Vec::new();
    if before.native != after.native {
        out.push(Change::Resolution);
    }
    if before.logical[2..] != after.logical[2..] {
        out.push(Change::LogicalSize);
    }
    if before.logical[..2] != after.logical[..2] {
        out.push(Change::Position);
    }
    if before.orientation != after.orientation {
        out.push(Change::Orientation);
    }
    if before.scale != after.scale {
        out.push(Change::Scale);
    }
    if before.transform != after.transform {
        out.push(Change::Transform);
    }
    if before.refresh_hz != after.refresh_hz {
        out.push(Change::Refresh);
    }
    if before.primary != after.primary {
        out.push(Change::Primary);
    }
    out
}

/// The difference between two readings of the screens, matched by connector: a screen that
/// is not there any more is removed, one that was not there is added, and one that is in
/// both is compared.
pub fn diff(before: &[Screen], after: &[Screen]) -> Diff {
    let mut out = Diff::default();
    for screen in after {
        match before.iter().find(|s| s.connector == screen.connector) {
            Some(old) => {
                let changes = changes(old, screen);
                if !changes.is_empty() {
                    out.changed.push(Changed { before: old.clone(), after: screen.clone(), changes });
                }
            }
            None => out.added.push(screen.clone()),
        }
    }
    for screen in before {
        if !after.iter().any(|s| s.connector == screen.connector) {
            out.removed.push(screen.clone());
        }
    }
    out
}

/// The screens of the desktop, and the way their changes are noticed: mutter's signal under
/// GNOME, RandR's notifications under X11. The Wayland compositors tell their own clients
/// (the reader follows the outputs it is given).
pub struct Watcher {
    inner: Inner,
    /// The screens as they were read last.
    known: Vec<Screen>,
    /// The version of the screens when they were read last.
    seen: u64,
}

enum Inner {
    /// GNOME: mutter's own view of the screens, and the signal it sends when they change.
    Gnome { bus: String, source: crate::gnome::MonitorSource },
    /// X11: RandR's view of the screens, and the notifications it sends.
    X11(crate::x11::Screens),
}

impl Watcher {
    /// Watches GNOME's screens: mutter's `MonitorsChanged` signal. None when the bus
    /// cannot be watched.
    pub fn gnome(bus: &str) -> Option<Self> {
        let source = crate::gnome::MonitorSource::start(bus)?;
        // The screens are read once here: the watcher only reads them again when they
        // change.
        let known = crate::gnome::screens(bus).unwrap_or_default().iter().map(Screen::from).collect();
        Some(Self { inner: Inner::Gnome { bus: bus.to_string(), source }, known, seen: 0 })
    }

    /// Watches an X11 server's screens: RandR's notifications. None when the server cannot
    /// be reached.
    pub fn x11(display: Option<&str>) -> Option<Self> {
        let screens = crate::x11::Screens::connect(display)?;
        let known = screens.screens();
        Some(Self { inner: Inner::X11(screens), known, seen: 0 })
    }

    /// The screens as they were read last.
    pub fn screens(&self) -> &[Screen] {
        &self.known
    }

    /// How many times the screens changed since the watcher started.
    pub fn version(&self) -> u64 {
        match &self.inner {
            Inner::Gnome { source, .. } => source.version(),
            Inner::X11(screens) => screens.version(),
        }
    }

    /// Whether the screens changed since the last reading.
    pub fn changed(&self) -> bool {
        self.version() != self.seen
    }

    /// Reads the screens again when they changed, and says what changed. None when nothing
    /// changed: nothing is read while the screens stay as they are.
    pub fn poll(&mut self) -> Option<Diff> {
        let version = self.version();
        if version == self.seen {
            return None;
        }
        let now = match &self.inner {
            Inner::Gnome { bus, .. } => {
                // A screen that cannot be read is not a screen that went away: the change
                // is told when the screens can be read again.
                let read = crate::gnome::screens(bus)?;
                read.iter().map(Screen::from).collect()
            }
            Inner::X11(screens) => screens.screens(),
        };
        self.seen = version;
        let diff = diff(&self.known, &now);
        self.known = now;
        (!diff.is_empty()).then_some(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen of `panel` true pixels, turned by `transform`.
    fn screen(connector: &str, panel: (u32, u32), transform: u64) -> Screen {
        let native = displayed(panel, transform);
        Screen::new(connector, [0.0, 0.0, native.0 as f64, native.1 as f64], panel, 1.0, transform, false, None)
    }

    #[test]
    fn the_orientation_follows_the_size_and_the_turn() {
        // A landscape panel, not turned: landscape.
        assert_eq!(orientation((1920, 1080), 0), Orientation::Landscape);
        // The same panel turned by a quarter turn: it shows its size the other way round.
        assert_eq!(orientation((1920, 1080), 1), Orientation::Portrait);
        assert_eq!(orientation((1920, 1080), 3), Orientation::Portrait);
        // Turned by a half turn: the same shape as it was.
        assert_eq!(orientation((1920, 1080), 2), Orientation::Landscape);
        // A flipped screen is turned too (4 = flipped, 5 = flipped 90°).
        assert_eq!(orientation((1920, 1080), 5), Orientation::Portrait);
        // A portrait panel, not turned: portrait.
        assert_eq!(orientation((1080, 1920), 0), Orientation::Portrait);
        // A square panel: square, turned or not.
        assert_eq!(orientation((1000, 1000), 0), Orientation::Square);
        assert_eq!(orientation((1000, 1000), 1), Orientation::Square);
        // The names, for the logs.
        assert_eq!(Orientation::Landscape.name(), "landscape");
        assert_eq!(Orientation::Portrait.name(), "portrait");
        assert_eq!(Orientation::Square.name(), "square");
    }

    #[test]
    fn a_screen_shows_its_panel_turned() {
        assert_eq!(displayed((1920, 1080), 0), (1920, 1080));
        assert_eq!(displayed((1920, 1080), 1), (1080, 1920));
        assert_eq!(displayed((1920, 1080), 2), (1920, 1080));
        assert_eq!(displayed((1920, 1080), 3), (1080, 1920));
        let s = Screen::new("DP-1", [0.0, 0.0, 1080.0, 1920.0], (1920, 1080), 1.0, 1, false, None);
        assert_eq!(s.native, (1080, 1920));
        assert_eq!(s.panel, (1920, 1080));
        assert_eq!(s.orientation, Orientation::Portrait);
    }

    #[test]
    fn nothing_changed_is_no_change() {
        let before = [screen("DP-1", (1920, 1080), 0), screen("DP-2", (1080, 1920), 0)];
        let after = before.clone();
        let d = diff(&before, &after);
        assert!(d.is_empty());
        assert!(d.lines().is_empty());
    }

    #[test]
    fn a_screen_added_and_removed_is_told() {
        let before = [screen("DP-1", (1920, 1080), 0)];
        let after = [screen("DP-1", (1920, 1080), 0), screen("HDMI-1", (2560, 1440), 0)];
        let d = diff(&before, &after);
        assert!(d.added.iter().any(|s| s.connector == "HDMI-1"));
        assert!(d.removed.is_empty());
        assert!(d.changed.is_empty());
        assert_eq!(d.lines(), ["HDMI-1 added"]);

        let d = diff(&after, &before);
        assert!(d.added.is_empty());
        assert!(d.removed.iter().any(|s| s.connector == "HDMI-1"));
        assert_eq!(d.lines(), ["HDMI-1 removed"]);
    }

    #[test]
    fn a_screen_that_changed_is_told() {
        // The resolution changed: the logical size follows it.
        let before = [screen("DP-1", (1920, 1080), 0)];
        let after = [screen("DP-1", (2560, 1440), 0)];
        let d = diff(&before, &after);
        assert_eq!(d.changed.len(), 1);
        assert_eq!(d.changed[0].changes, [Change::Resolution, Change::LogicalSize]);
        assert_eq!(d.changed[0].before.native, (1920, 1080));
        assert_eq!(d.changed[0].after.native, (2560, 1440));

        // The screen was turned: its shape and its orientation changed.
        let after = [screen("DP-1", (1920, 1080), 1)];
        let d = diff(&before, &after);
        assert_eq!(d.changed[0].changes, [Change::Resolution, Change::LogicalSize, Change::Orientation, Change::Transform]);

        // The scale changed.
        let mut scaled = screen("DP-1", (1920, 1080), 0);
        scaled.scale = 1.25;
        scaled.logical = [0.0, 0.0, 1536.0, 864.0];
        let d = diff(&before, &[scaled]);
        assert_eq!(d.changed[0].changes, [Change::LogicalSize, Change::Scale]);

        // The screen moved.
        let mut moved = screen("DP-1", (1920, 1080), 0);
        moved.logical = [1920.0, 0.0, 1920.0, 1080.0];
        let d = diff(&before, &[moved]);
        assert_eq!(d.changed[0].changes, [Change::Position]);

        // The main screen changed.
        let mut main = screen("DP-1", (1920, 1080), 0);
        main.primary = true;
        let d = diff(&before, &[main]);
        assert_eq!(d.changed[0].changes, [Change::Primary]);
    }

    #[test]
    fn the_lines_say_what_changed() {
        let before = [screen("DP-1", (1920, 1080), 0)];
        let after = [screen("DP-1", (2560, 1440), 0)];
        assert_eq!(diff(&before, &after).lines(), ["DP-1 changed (resolution, logical size)"]);
    }
}
