//! Timed playback runs in one user service, independently of the library window.
//! Collection settings belong to collections.json. Queues and deadlines survive a login.
use crate::{autostart, collections, hotkeys, launch, switching};
use crate::i18n::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Random,
    Forward,
    Reverse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rotation {
    pub order: Order,
    pub minutes: u32,
    pub screens: Vec<String>,
}

impl Default for Rotation {
    fn default() -> Self {
        Self { order: Order::Random, minutes: 15, screens: Vec::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Clock {
    collection: String,
    order: Order,
    minutes: u32,
    due: u64,
    paused: Option<u64>,
    remaining: Vec<PathBuf>,
    last: Option<PathBuf>,
}

impl Clock {
    fn pause(&mut self, now: u64, pause: bool) {
        if pause {
            self.paused.get_or_insert(now);
        } else if let Some(start) = self.paused.take() {
            self.due = self.due.saturating_add(now.saturating_sub(start));
        }
    }

    fn take(&mut self, pool: &[PathBuf], order: Order, current: Option<&Path>) -> Option<PathBuf> {
        self.remaining.retain(|p| pool.contains(p));
        if self.remaining.is_empty() {
            self.remaining = pool.to_vec();
            match order {
                Order::Forward => self.remaining.reverse(),
                Order::Reverse => {}
                Order::Random => {
                    let n = pool.len();
                    for i in (1..n).rev() {
                        self.remaining.swap(i, hotkeys::random_index(i + 1));
                    }
                    if n > 1 && self.remaining.last().map(PathBuf::as_path) == self.last.as_deref().or(current) {
                        self.remaining.swap(n - 1, hotkeys::random_index(n - 1));
                    }
                }
            }
        }
        let next = self.remaining.pop()?;
        self.last = Some(next.clone());
        Some(next)
    }
}

type Clocks = BTreeMap<String, Clock>;

fn schedules(all: &[collections::Collection], clocks: &mut Clocks, now: u64, is_paused: impl Fn(&str) -> bool) -> Vec<String> {
    clocks.retain(|s, _| all.iter().any(|c| c.rotation.screens.contains(s)));
    let mut due = Vec::new();
    for c in all {
        let r = &c.rotation;
        for screen in &r.screens {
            let clock = clocks.entry(screen.clone()).or_default();
            if clock.collection != c.name || clock.order != r.order {
                *clock = Clock { collection: c.name.clone(), order: r.order, minutes: r.minutes, ..Default::default() };
            } else if clock.minutes != r.minutes {
                clock.minutes = r.minutes;
                clock.due = now + u64::from(r.minutes) * 60;
                clock.paused = None;
            }
            let paused = is_paused(screen);
            clock.pause(now, paused);
            if !paused && now >= clock.due {
                due.push(screen.clone());
            }
        }
    }
    due
}

fn state_path() -> PathBuf {
    wallora_library::config_dir().join("rotation-state.json")
}

fn load_clocks() -> Clocks {
    std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_clocks(clocks: &Clocks) -> Result<(), String> {
    let bytes = serde_json::to_vec(clocks).map_err(|e| e.to_string())?;
    crate::atomic::write_atomic(&state_path(), &bytes).map_err(|e| e.to_string())
}

fn enabled(all: &[collections::Collection]) -> bool {
    all.iter().any(|c| !c.rotation.screens.is_empty()) || switching::load().is_ok_and(|rules| !rules.is_empty())
}

fn tick(clocks: &mut Clocks, all: &[collections::Collection], now: u64, paused: bool) -> Result<(), String> {
    let protected = hotkeys::protected_screens();
    let rules = switching::load()?;
    let due = schedules(all, clocks, now, |screen| paused || protected(screen) || rules.contains_key(screen));
    if paused || (due.is_empty() && rules.is_empty()) {
        return Ok(());
    }
    // Stop must never bring a wallpaper back. Only an explicit start can launch a player.
    let Some(started) = launch::playing() else { return Ok(()) };
    let setups = wallora_desktop::assign::Setups::load();
    let mut pools = BTreeMap::new();
    let mut picks = switching::changes(&rules, &setups, &started, protected);
    let by_rule = picks.len();
    for screen in due {
        let clock = clocks.get_mut(&screen).unwrap();
        let pool = pools.entry(clock.collection.clone()).or_insert_with(|| hotkeys::pool(Some(&clock.collection), false));
        match pool {
            Ok(pool) => {
                if let Some(dir) = clock.take(pool, clock.order, Some(setups.wallpaper(&screen, &started))) {
                    picks.push((screen, dir));
                }
                clock.due = now + u64::from(clock.minutes) * 60;
            }
            Err(error) => {
                problem!("{screen}: rotation skipped, tried again in 1 min: {error}");
                clock.due = now + 60;
            }
        }
    }
    if !picks.is_empty() {
        let _guard = settings_lock()?;
        let protected = hotkeys::protected_screens();
        if collections::for_rotation() != all || switching::load()? != rules || wallora_desktop::user_paused() || picks.iter().any(|(s, _)| protected(s)) || launch::playing().is_none() {
            *clocks = load_clocks();
            crate::journal::info("change put off: settings, pause or presentable mode changed meanwhile");
            return Ok(());
        }
        for (i, (screen, dir)) in picks.iter().enumerate() {
            let why = if i < by_rule { "time or app rule" } else { "rotation" };
            crate::journal::info(format!("{screen} → {} ({why})", crate::journal::wallpaper(dir)));
        }
        if let Err(e) = hotkeys::give_playing(&picks, &started) {
            problem!("the change did not reach the player: {e}");
            return Err(e);
        }
    }
    Ok(())
}

/// Serialize edits to screens.json and history between shortcuts, the timer and GTK.
pub fn settings_lock() -> Result<std::fs::File, String> {
    let dir = wallora_library::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = std::fs::File::options().create(true).append(true).open(dir.join("screens.lock")).map_err(|e| e.to_string())?;
    file.lock().map_err(|e| e.to_string())?;
    Ok(file)
}

pub fn worker() -> Result<(), String> {
    let mut clocks = load_clocks();
    loop {
        let all = collections::for_rotation();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let paused = wallora_desktop::user_paused();
        let before = clocks.clone();
        tick(&mut clocks, &all, now, paused)?;
        if before != clocks {
            save_clocks(&clocks)?;
        }
        if !enabled(&all) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

const UNIT: &str = "wallora-rotation";

pub fn ensure() -> Result<(), String> {
    if !enabled(&collections::for_rotation()) || launch::active(UNIT) {
        return Ok(());
    }
    let program = autostart::program().ok_or_else(|| tr("Programme Wallora introuvable."))?;
    if !launch::has_manager() {
        let log = launch::log_path().with_file_name("wallora-rotation.log");
        std::fs::create_dir_all(log.parent().unwrap()).map_err(|e| e.to_string())?;
        let lock = std::fs::File::create(log.with_extension("lock")).map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        if launch::active(UNIT) { return Ok(()) }
        return launch::detached::spawn(UNIT, std::process::Command::new(program).arg("--rotation"), &log);
    }
    let desktop: Vec<_> = ["NIRI_SOCKET", "DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"]
        .into_iter().filter_map(|k| std::env::var(k).ok().map(|value| format!("{k}={value}"))).collect();
    let status = std::process::Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--unit=wallora-rotation", "--property=Restart=on-failure", "--property=RestartSec=5s", "--property=PartOf=graphical-session.target"])
        .args(launch::unit_env(&desktop)).arg(program).arg("--rotation").status().map_err(|e| e.to_string())?;
    if status.success() || launch::active(UNIT) { Ok(()) } else { Err(tr("Le service de rotation n’a pas démarré.")) }
}

fn assign(all: &mut [collections::Collection], screen: &str, name: Option<&str>, minutes: u32, order: Order) {
    for c in all {
        c.rotation.screens.retain(|s| s != screen);
        if Some(c.name.as_str()) == name {
            c.rotation.screens.push(screen.to_owned());
            c.rotation.screens.sort();
            c.rotation.minutes = minutes.clamp(1, 1440);
            c.rotation.order = order;
        }
    }
}

pub fn configure(screen: &str, name: Option<&str>, minutes: u32, order: Order) -> Result<String, String> {
    let result = configure_logged(screen, name, minutes, order);
    match (&result, name) {
        (Ok(_), Some(name)) => crate::journal::info(format!("{screen}: rotation set to « {} », every {minutes} min, {order:?}", collections::display_name(name))),
        (Ok(_), None) => crate::journal::info(format!("{screen}: rotation off")),
        (Err(e), _) => crate::journal::error(format!("{screen}: rotation not saved: {e}")),
    }
    result
}

fn configure_logged(screen: &str, name: Option<&str>, minutes: u32, order: Order) -> Result<String, String> {
    let mut all = collections::for_rotation();
    if let Some(name) = name {
        let pool = hotkeys::pool(Some(name), false)?;
        if launch::playing().is_none() {
            launch::apply(&pool[0])?;
        }
        if !autostart::enabled() {
            autostart::set(true)?;
        }
    }
    assign(&mut all, screen, name, minutes, order);
    collections::save_for_rotation(&all)?;
    ensure()?;
    Ok(match name {
        Some(name) => trf("{0} · {1} · toutes les {2} min", &[screen, &collections::display_name(name), &minutes.to_string()]),
        None => trf("{0} · rotation arrêtée", &[screen]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{parse, to_text};

    #[test]
    fn timer_and_history_round_trip_in_an_isolated_process() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use hotkeys::Action;
        let root = std::env::temp_dir().join(format!("wallora-rotation-{}", std::process::id()));
        if std::env::var_os("WALLORA_ROTATION_TEST").is_none() {
            fs::create_dir(&root).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "rotation::tests::timer_and_history_round_trip_in_an_isolated_process"])
                .env_clear().env("WALLORA_ROTATION_TEST", "1").env("PATH", &root).env("HOME", &root)
                .env("XDG_CONFIG_HOME", root.join("config")).env("XDG_DATA_HOME", root.join("data")).env("XDG_STATE_HOME", root.join("state"))
                .env("NIRI_SOCKET", root.join("test.sock")).env("WALLORA_LIBRARY_DIRS", root.join("library")).status().unwrap();
            fs::remove_dir_all(root).unwrap();
            assert!(status.success());
            return;
        }
        let root = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert!(root.starts_with(std::env::temp_dir()));
        let config = wallora_library::config_dir();
        fs::create_dir_all(&config).unwrap();
        fs::write(root.join("systemctl"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(root.join("systemctl"), fs::Permissions::from_mode(0o700)).unwrap();
        let dirs = ["one", "two", "three"].map(|id| root.join("library").join(id));
        for dir in &dirs {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("project.json"), r#"{"type":"video"}"#).unwrap();
        }
        fs::write(config.join("wallpaper"), dirs[2].to_str().unwrap()).unwrap();
        let mut all = parse(r#"[{"name":"A","ids":["one","two","three"]}]"#);
        assign(&mut all, "DP-2", Some("A"), 1, Order::Forward);
        collections::save_for_rotation(&all).unwrap();
        all = collections::for_rotation();
        let mut clocks = Clocks::default();
        let shown = || wallora_desktop::assign::Setups::load().wallpaper("DP-2", &dirs[2]).to_owned();
        tick(&mut clocks, &all, 100, false).unwrap();
        assert_eq!(shown(), dirs[0]);
        hotkeys::run(Action::Pause, None, None).unwrap();
        tick(&mut clocks, &all, 130, wallora_desktop::user_paused()).unwrap();
        save_clocks(&clocks).unwrap();
        clocks = load_clocks();
        hotkeys::run(Action::Pause, None, None).unwrap();
        tick(&mut clocks, &all, 200, wallora_desktop::user_paused()).unwrap();
        tick(&mut clocks, &all, 229, false).unwrap();
        assert_eq!(shown(), dirs[0]);
        tick(&mut clocks, &all, 230, false).unwrap();
        assert_eq!(shown(), dirs[1]);
        hotkeys::run(Action::Previous, Some("DP-2"), None).unwrap();
        assert_eq!(shown(), dirs[0]);
        hotkeys::run(Action::Next, Some("DP-2"), None).unwrap();
        assert_eq!(shown(), dirs[1]);

        let mut keys = hotkeys::Config::default();
        keys.safe.insert("DP-2".into(), dirs[0].clone());
        keys.safe.insert("DP-1".into(), dirs[1].clone());
        keys.save().unwrap();
        let screens = vec![String::from("DP-1"), String::from("DP-2")];
        let first = || wallora_desktop::assign::Setups::load().get("DP-1").and_then(|s| s.wallpaper.clone());
        hotkeys::run(Action::PresentableScreen, Some("DP-2"), None).unwrap();
        assert_eq!(shown(), dirs[0]);
        assert_eq!(first(), None);
        assert!(hotkeys::run(Action::Previous, Some("DP-2"), None).is_err());
        hotkeys::run(Action::PresentableScreen, Some("DP-1"), None).unwrap();
        assert_eq!(first(), Some(dirs[1].clone()));
        hotkeys::toggle_all(&screens).unwrap();
        assert!(hotkeys::run(Action::PresentableScreen, Some("DP-1"), None).is_err());
        hotkeys::toggle_all(&screens).unwrap();
        hotkeys::run(Action::PresentableScreen, Some("DP-1"), None).unwrap();
        assert_eq!(first(), None);
        assert_eq!(shown(), dirs[0]);
        assign(&mut all, "DP-1", Some("A"), 1, Order::Forward);
        collections::save_for_rotation(&all).unwrap();
        all = collections::for_rotation();
        tick(&mut clocks, &all, 240, false).unwrap();
        assert_eq!(first(), Some(dirs[0].clone()));
        tick(&mut clocks, &all, 300, false).unwrap();
        assert_eq!(first(), Some(dirs[1].clone()));
        assert_eq!(shown(), dirs[0]);
        assert_eq!(clocks["DP-2"].paused, Some(240));
        hotkeys::run(Action::PresentableScreen, Some("DP-2"), None).unwrap();
        assert_eq!(shown(), dirs[1]);

        tick(&mut clocks, &all, 301, false).unwrap();
        assert_eq!(clocks["DP-2"].due, 351);
        let before = wallora_desktop::assign::Setups::load();
        hotkeys::toggle_all(&screens).unwrap();
        assert_eq!(shown(), dirs[0]);
        assert_eq!(first(), Some(dirs[1].clone()));
        tick(&mut clocks, &all, 320, false).unwrap();
        save_clocks(&clocks).unwrap();
        clocks = load_clocks();
        tick(&mut clocks, &all, 540, false).unwrap();
        hotkeys::toggle_all(&screens).unwrap();
        assert_eq!(wallora_desktop::assign::Setups::load(), before);
        tick(&mut clocks, &all, 550, false).unwrap();
        assert_eq!(clocks["DP-2"].due, 581);
        assert_eq!(clocks["DP-1"].due, 590);
        keys.safe.insert("DP-2".into(), root.join("missing"));
        keys.save().unwrap();
        assert!(hotkeys::toggle_all(&screens).is_err());
        assert_eq!(wallora_desktop::assign::Setups::load(), before);
        assert!(!hotkeys::presentable_on());

        // Override only DP-2, whatever the current local hour. Pause still wins.
        let rule = switching::Rule { first: dirs[0].clone(), second: dirs[2].clone(), when: switching::Trigger::Hours { start: 7, end: 20 } };
        fs::write(config.join("switching.json"), serde_json::to_vec(&serde_json::json!({"DP-2": rule})).unwrap()).unwrap();
        tick(&mut clocks, &all, 551, true).unwrap();
        assert_eq!(shown(), dirs[1]);
        tick(&mut clocks, &all, 552, false).unwrap();
        assert_ne!(shown(), dirs[1]);
        assert!(clocks["DP-2"].paused.is_some());
        assert!(clocks["DP-1"].paused.is_none());
        let chosen = shown();
        tick(&mut clocks, &all, 620, false).unwrap();
        assert_eq!(shown(), chosen);
        assert_ne!(first(), Some(dirs[1].clone()));

        // The real IPC client sees a test socket only. Then the compositor stops answering.
        use std::io::{BufRead, BufReader, Write};
        let listener = std::os::unix::net::UnixListener::bind(root.join("test.sock")).unwrap();
        let server = std::thread::spawn(move || {
            for name in ["Editor", "Browser"] {
                let (mut client, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(client.try_clone().unwrap());
                for (key, value) in [
                    ("Outputs", serde_json::json!({})),
                    ("Workspaces", serde_json::json!([{"id":1,"output":"DP-2","is_active":true,"active_window_id":1}])),
                    ("Windows", serde_json::json!([{"id":1,"workspace_id":1,"is_focused":true,"app_id":name}])),
                    ("OverviewState", serde_json::json!({"is_open":false})),
                ] {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    assert_eq!(line.trim(), format!("{key:?}"));
                    writeln!(client, "{}", serde_json::json!({"Ok":{(key):value}})).unwrap();
                }
            }
        });
        let app = switching::Rule { first: dirs[0].clone(), second: dirs[1].clone(), when: switching::Trigger::App("editor".into()) };
        fs::write(config.join("switching.json"), serde_json::to_vec(&serde_json::json!({"DP-2": app})).unwrap()).unwrap();
        tick(&mut clocks, &all, 621, false).unwrap();
        assert_eq!(shown(), dirs[0]);
        tick(&mut clocks, &all, 622, false).unwrap();
        assert_eq!(shown(), dirs[1]);
        server.join().unwrap();
        tick(&mut clocks, &all, 623, false).unwrap();
        assert_eq!(shown(), dirs[1]);
        // The favourites: the starred wallpapers rotate like a collection, in their own file.
        fs::write(config.join("switching.json"), "{}").unwrap();
        fs::write(crate::favorites::path(), r#"["two","three"]"#).unwrap();
        let pool = hotkeys::pool(Some(collections::FAVORITES), false).unwrap();
        // Kept sorted by id, so « List » order follows the numbers.
        assert_eq!(pool, [dirs[2].clone(), dirs[1].clone()]);
        assign(&mut all, "DP-2", Some(collections::FAVORITES), 1, Order::Forward);
        collections::save_for_rotation(&all).unwrap();
        all = collections::for_rotation();
        assert!(!fs::read_to_string(collections::path()).unwrap().contains(collections::FAVORITES), "the favourites stay out of collections.json");
        assert_eq!(all.last().unwrap().rotation.screens, ["DP-2"]);
        tick(&mut clocks, &all, 700, false).unwrap();
        assert_eq!(shown(), dirs[2]);
        tick(&mut clocks, &all, 760, false).unwrap();
        assert_eq!(shown(), dirs[1]);
    }

    #[test]
    fn old_collections_stay_off_and_settings_round_trip() {
        let old = parse(r#"[{"name":"A","ids":["x","y"]}]"#);
        assert!(old[0].rotation.screens.is_empty());
        for (minutes, expected) in [(0, 1), (1441, 1440), (15, 15)] {
            let mut list = old.clone();
            list[0].rotation = Rotation { order: Order::Reverse, minutes, screens: vec!["DP-2".into()] };
            let saved = parse(&to_text(&list));
            list[0].rotation.minutes = expected;
            assert_eq!(list, saved);
        }
    }

    #[test]
    fn two_screens_keep_independent_timers_and_only_one_assignment_each() {
        let mut all = parse(r#"[{"name":"A","ids":["x","y"]},{"name":"B","ids":["z"]}]"#);
        assign(&mut all, "DP-1", Some("A"), 1, Order::Forward);
        assign(&mut all, "DP-2", Some("B"), 1440, Order::Reverse);
        let mut clocks = Clocks::default();
        assert_eq!(schedules(&all, &mut clocks, 100, |_| false), ["DP-1", "DP-2"]);
        clocks.get_mut("DP-1").unwrap().due = 160;
        clocks.get_mut("DP-2").unwrap().due = 86500;
        assert!(schedules(&all, &mut clocks, 159, |_| false).is_empty());
        assert_eq!(schedules(&all, &mut clocks, 160, |_| false), ["DP-1"]);
        assign(&mut all, "DP-1", Some("B"), 1440, Order::Reverse);
        assert!(all[0].rotation.screens.is_empty());
        assert_eq!(schedules(&all, &mut clocks, 161, |_| false), ["DP-1"]);
        assign(&mut all, "DP-1", None, 1, Order::Random);
        assert!(schedules(&all, &mut clocks, 170, |_| false).is_empty());
        assert!(!clocks.contains_key("DP-1"));
    }

    #[test]
    fn full_rounds_never_repeat_at_the_boundary() {
        let pool = ["a","b","c","d"].map(PathBuf::from);
        let mut clock = Clock::default();
        for order in [Order::Random, Order::Forward, Order::Reverse] {
            let mut last = None;
            for _ in 0..50 {
                let round: Vec<_> = (0..4).map(|_| clock.take(&pool, order, None).unwrap()).collect();
                assert_ne!(last.as_ref(), round.first());
                last = round.last().cloned();
                assert!(pool.iter().all(|p| round.contains(p)));
                if order == Order::Forward { assert_eq!(round, pool); }
                if order == Order::Reverse { assert_eq!(round, pool.iter().rev().cloned().collect::<Vec<_>>()); }
            }
        }
        assert_eq!(clock.take(&[], Order::Random, None), None);
        assert_eq!(clock.take(&pool[..1], Order::Random, None), Some(pool[0].clone()));
    }

    #[test]
    fn pause_preserves_the_remaining_seconds_across_reload() {
        let mut clock = Clock { due: 160, ..Default::default() };
        clock.pause(115, true);
        let mut loaded: Clock = serde_json::from_str(&serde_json::to_string(&clock).unwrap()).unwrap();
        loaded.pause(250, true);
        loaded.pause(300, false);
        assert_eq!(loaded.due, 345);
    }
}
