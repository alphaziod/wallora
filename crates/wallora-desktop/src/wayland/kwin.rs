//! One-shot KWin 6 query. A private connection receives the reply, so the
//! player and rotation worker never need to own a shared bus name or install
//! a persistent script in the user's desktop.
use super::{Area, names};
use crate::{
    dbus,
    gnome::{ShellState, ShellWindow},
};
use gio::{
    DBusNodeInfo,
    glib::{self, MainContext, prelude::*},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    io::Write,
    rc::Rc,
    time::{Duration, Instant},
};

const SCRIPTING: &str = "org.kde.kwin.Scripting";
const DBUS: &str = "org.freedesktop.DBus";
const XML: &str = r#"<node><interface name="org.wallora.Windows"><method name="Snapshot">
    <arg type="s" direction="in"/></method></interface></node>"#;

fn owner(bus: &str) -> Option<String> {
    let args = ("org.kde.KWin",).to_variant();
    dbus::call(bus, DBUS, "/org/freedesktop/DBus", DBUS, "GetNameOwner", Some(args))?
        .get::<(String,)>()
        .map(|v| v.0)
}

pub(super) fn state() -> Option<ShellState> {
    let bus = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let kwin = owner(&bus)?;
    let context = MainContext::new();
    context
        .with_thread_default(|| {
            let connection = dbus::open(&bus)?;
            let receiver = connection.unique_name()?;
            let info = DBusNodeInfo::for_xml(XML).ok()?.lookup_interface("org.wallora.Windows")?;
            let reply = Rc::new(RefCell::new(None));
            let result = reply.clone();
            let expected = kwin.clone();
            let registration = connection
                .register_object("/Wallora", &info)
                .method_call(move |_, sender, _, _, _, parameters, invocation| {
                    if sender == Some(&expected) {
                        result.replace(parameters.get::<(String,)>().map(|v| v.0));
                    }
                    invocation.return_value(None);
                })
                .build()
                .ok()?;
            let source = include_str!("kwin.js").replace("WALLORA_RECEIVER", &receiver);
            let response = run(&bus, &kwin, &source, || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(400) {
                    context.iteration(false);
                    if let Some(text) = reply.take() {
                        return Some(text);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                None
            });
            let _ = connection.unregister_object(registration);
            if owner(&bus)? != kwin {
                return None;
            }
            parse(&serde_json::from_str(&response?).ok()?)
        })
        .ok()?
}

fn run(bus: &str, kwin: &str, source: &str, read: impl FnOnce() -> Option<String>) -> Option<String> {
    let (fd, path) = glib::file_open_tmp(Some("wallora-XXXXXX.js")).ok()?;
    let result = (|| {
        std::fs::File::from(fd).write_all(source.as_bytes()).ok()?;
        let plugin = path.file_name()?.to_str()?;
        let args = (path.to_str()?, plugin).to_variant();
        let (id,) = dbus::call(bus, kwin, "/Scripting", SCRIPTING, "loadScript", Some(args))?.get::<(i32,)>()?;
        if id < 0 {
            return None;
        }
        let object = format!("/Scripting/Script{id}");
        let result = dbus::call(bus, kwin, &object, "org.kde.kwin.Script", "run", None).and_then(|_| read());
        dbus::call(bus, kwin, "/Scripting", SCRIPTING, "unloadScript", Some((plugin,).to_variant()));
        result
    })();
    let _ = std::fs::remove_file(path);
    result
}

fn parse(rows: &Value) -> Option<ShellState> {
    let mut state = ShellState::default();
    for w in rows.as_array()? {
        let covers = Area::rect(&w["frame"])?.covers(Area::rect(&w["area"])?);
        let full = w["fullscreen"].as_bool()?;
        state.windows.push(ShellWindow {
            connector: Some(w["connector"].as_str()?.to_owned()),
            fullscreen: covers && full,
            maximized: covers && !full,
            focused: w["focused"].as_bool()?,
            on_top: w["top"].as_bool()?,
            pid: w["pid"].as_u64().unwrap_or_default() as u32,
            names: names(&[&w["app"]]),
        });
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn kwin_checks_position_as_well_as_size() {
        let mut rows: Value = serde_json::from_str(include_str!("../../tests/fixtures/kwin.json")).unwrap();
        let s = parse(&rows).unwrap();
        let w = &s.windows[0];
        assert!(w.focused && w.maximized && !w.fullscreen);
        assert_eq!(w.names, ["test-window"]);
        rows[0]["fullscreen"] = json!(true);
        assert!(parse(&rows).unwrap().windows[0].fullscreen);
        rows[0]["frame"]["x"] = json!(80);
        assert!(!parse(&rows).unwrap().windows[0].fullscreen);
        rows[0]["area"] = json!(null);
        assert!(parse(&rows).is_none());
    }
}
