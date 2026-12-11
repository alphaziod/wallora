//! Native X11 passive grabs for the shortcuts explicitly chosen in Wallora.
//! Never register on Xwayland. The helper owns no window and exits with its display.
use crate::hotkeys::{Action, Binding, Config};
use crate::i18n::{tr, trf};
use gtk::{gdk, glib::translate::IntoGlib};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use x11rb::connection::Connection;
use x11rb::protocol::{Event, xproto::{ConnectionExt, Grab, GrabMode, ModMask, Window}};

fn native(display: Option<&str>, wayland: Option<&str>, session: Option<&str>) -> bool {
    display.is_some_and(|s| !s.is_empty()) && wayland.is_none_or(str::is_empty) && session != Some("wayland")
}

pub fn available() -> bool {
    let get = |key| std::env::var(key).ok();
    native(get("DISPLAY").as_deref(), get("WAYLAND_DISPLAY").as_deref(), get("XDG_SESSION_TYPE").as_deref())
}

type Bindings = BTreeMap<(u8, u16), Binding>;

fn bind(conn: &impl Connection, root: Window, config: &Config) -> Result<Bindings, Box<dyn std::error::Error>> {
    conn.ungrab_key(Grab::ANY, root, ModMask::ANY)?.check()?;
    let first = conn.setup().min_keycode;
    let map = conn.get_keyboard_mapping(first, conn.setup().max_keycode - first + 1)?.reply()?;
    let codes = |sym: u32| map.keysyms.chunks(map.keysyms_per_keycode as usize).enumerate()
        .filter_map(move |(i, row)| row.contains(&sym).then_some(first + i as u8));
    let modifiers = conn.get_modifier_mapping()?.reply()?;
    let mut locks = vec![0u16];
    for (i, keys) in modifiers.keycodes.chunks(usize::from(modifiers.keycodes_per_modifier()).max(1)).enumerate() {
        if i == 1 || [gdk::Key::Num_Lock, gdk::Key::Scroll_Lock].iter().any(|k| codes(k.into_glib()).any(|code| keys.contains(&code))) {
            for j in 0..locks.len() {
                locks.push(locks[j] | (1 << i));
            }
        }
    }
    let mut bindings = Bindings::new();
    for b in config.bindings.iter().filter(|b| !b.accel.is_empty()) {
        let Some((key, mods)) = gtk::accelerator_parse(&b.accel) else { continue };
        if !crate::hotkeys_page::allowed(key, mods) { continue; }
        let mut mask = 0u16;
        for (flag, bit) in [
            (gdk::ModifierType::SHIFT_MASK, ModMask::SHIFT), (gdk::ModifierType::CONTROL_MASK, ModMask::CONTROL),
            (gdk::ModifierType::ALT_MASK, ModMask::M1), (gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK, ModMask::M4),
        ] {
            if mods.intersects(flag) { mask |= u16::from(bit); }
        }
        let mut conflict = false;
        for code in codes(key.into_glib()) {
            for lock in &locks {
                let state = mask | lock;
                if conn.grab_key(false, root, state.into(), code, GrabMode::ASYNC, GrabMode::ASYNC)?.check().is_ok() {
                    bindings.insert((code, state), b.clone());
                } else {
                    conflict = true;
                }
            }
        }
        if conflict {
            crate::hotkeys::announce(&trf("Raccourci X11 déjà utilisé · {0}", &[&b.accel]));
        }
    }
    Ok(bindings)
}

fn spawn(args: &[&str]) -> Result<(), String> {
    let program = crate::autostart::program().ok_or_else(|| tr("Programme Wallora introuvable."))?;
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || { let _ = child.wait(); });
    Ok(())
}

pub fn sync(config: &Config) -> Result<(), String> {
    let enabled = config.bindings.iter().any(|b| !b.accel.is_empty());
    crate::autostart::shortcuts(enabled)?;
    if enabled { spawn(&["--x11-hotkeys"])?; }
    Ok(())
}

pub fn listen() -> Result<(), Box<dyn std::error::Error>> {
    if !available() || wallora_desktop::gnome::shell_pid().is_some() { return Ok(()); }
    let dir = wallora_library::config_dir();
    std::fs::create_dir_all(&dir)?;
    let guard = std::fs::File::options().create(true).append(true).open(dir.join("x11-hotkeys.lock"))?;
    if let Err(e) = guard.try_lock() {
        return match e { std::fs::TryLockError::WouldBlock => Ok(()), _ => Err(e.into()) };
    }
    gtk::init()?;
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let mut config = Config::load();
    let mut bindings = bind(&conn, root, &config)?;
    let mut checked = std::time::Instant::now();
    let mut last = None;
    while config.bindings.iter().any(|b| !b.accel.is_empty()) {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::MappingNotify(_) => bindings = bind(&conn, root, &config)?,
                Event::KeyPress(e) => {
                    let Some(b) = bindings.get(&(e.detail, u16::from(e.state) & 255)) else { continue };
                    // X11 auto-repeat sends release and press with the same timestamp.
                    if last == Some((e.detail, e.time)) { continue; }
                    if b.action == Action::Open {
                        spawn(&[])?;
                    } else {
                        let text = crate::hotkeys::run(b.action, b.screen.as_deref(), b.collection.as_deref()).unwrap_or_else(|e| e);
                        crate::hotkeys::announce(&text);
                    }
                }
                Event::KeyRelease(e) => last = Some((e.detail, e.time)),
                _ => {}
            }
        }
        if checked.elapsed().as_secs() >= 1 {
            let new = Config::load();
            if new != config {
                config = new;
                bindings = bind(&conn, root, &config)?;
            }
            checked = std::time::Instant::now();
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_native_x11_session_can_grab_keys() {
        assert!(native(Some(":97"), None, Some("x11")));
        assert!(native(Some(":97"), Some(""), None));
        assert!(!native(Some(":97"), Some("wayland-0"), None));
        assert!(!native(Some(":97"), None, Some("wayland")));
        assert!(!native(None, None, None));
    }

    #[test]
    #[ignore = "requires a private Xvfb server and xdotool"]
    fn native_grabs_work_with_locks_and_are_released() {
        assert_eq!(std::env::var("DISPLAY").unwrap(), ":97");
        gtk::init().unwrap();
        let (conn, n) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[n].root;
        let config = Config::from_json(&serde_json::json!({"bindings":[{"action":"pause","accel":"<Control>F8"}]}));
        let bindings = bind(&conn, root, &config).unwrap();
        assert!(!bindings.is_empty());
        for key in ["ctrl+F8", "Caps_Lock ctrl+F8", "Num_Lock ctrl+F8"] {
            assert!(std::process::Command::new("xdotool").arg("key").args(key.split_whitespace()).status().unwrap().success());
            let mut found = false;
            while let Some(event) = conn.poll_for_event().unwrap() {
                if let Event::KeyPress(e) = event {
                    found |= bindings.get(&(e.detail, u16::from(e.state) & 255)).is_some_and(|b| b.action == crate::hotkeys::Action::Pause);
                }
            }
            assert!(found, "{key}");
        }
        assert!(bind(&conn, root, &Config::default()).unwrap().is_empty());
        let (other, _) = x11rb::connect(None).unwrap();
        assert!(!bind(&other, root, &config).unwrap().is_empty());
    }
}
