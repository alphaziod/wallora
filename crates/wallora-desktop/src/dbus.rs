//! Synchronous desktop queries and long-lived subscriptions on an explicit bus.
//! A nested shell can be on a different bus than GameMode.
use gio::{
    Cancellable, DBusCallFlags, DBusConnection, DBusConnectionFlags, DBusSignalFlags,
    glib::{MainContext, Variant, prelude::*},
};
use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

pub(crate) fn open(address: &str) -> Option<DBusConnection> {
    let flags = DBusConnectionFlags::AUTHENTICATION_CLIENT | DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
    DBusConnection::for_address_sync(address, flags, None, Cancellable::NONE).ok()
}

/// One connection per bus and thread: the playback thread asks GNOME's bus and the
/// session's (GameMode) in turn, and kept a single one, opened again at every switch.
fn connection(address: &str) -> Option<DBusConnection> {
    thread_local! {
        static OPEN: RefCell<std::collections::HashMap<String, DBusConnection>> = RefCell::new(Default::default());
    }
    OPEN.with_borrow_mut(|open_ones| {
        if let Some(c) = open_ones.get(address)
            && !c.is_closed()
        {
            return Some(c.clone());
        }
        let c = open(address)?;
        open_ones.insert(address.to_owned(), c.clone());
        Some(c)
    })
}

pub(crate) fn call(bus: &str, name: &str, path: &str, interface: &str, method: &str, args: Option<Variant>) -> Option<Variant> {
    connection(bus)?.call_sync(Some(name), path, interface, method, args.as_ref(), None, DBusCallFlags::NONE, 2000, Cancellable::NONE).ok()
}

pub(crate) fn property(bus: &str, name: &str, path: &str, key: &str) -> Option<i32> {
    let reply = call(bus, name, path, "org.freedesktop.DBus.Properties", "Get", Some((name, key).to_variant()))?;
    reply.get::<(Variant,)>()?.0.get()
}

/// GIO dispatches subscriptions on the subscribing thread's default context.
/// Block there without requiring GTK or polling the cursor.
pub(crate) struct Watch {
    stop: Arc<AtomicBool>,
    context: MainContext,
    worker: thread::JoinHandle<()>,
}

impl Watch {
    pub fn start(
        address: &str,
        interface: &'static str,
        path: &'static str,
        member: &'static str,
        resolve: fn(&str) -> Option<String>,
        receive: impl Fn(&Variant) + Send + Sync + 'static,
    ) -> Option<Self> {
        let context = MainContext::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (ctx, done) = (context.clone(), stop.clone());
        let mut address = address.to_owned();
        let receive = Arc::new(receive);
        let (ready, started) = std::sync::mpsc::channel();
        let worker = thread::Builder::new()
            .name(member.into())
            .spawn(move || {
                let _ = ctx.with_thread_default(|| {
                    let mut first = true;
                    while !done.load(Ordering::Acquire) {
                        if let Some(c) = open(&address) {
                            let notify = ctx.clone();
                            c.connect_closed(move |_, _, _| notify.wakeup());
                            let (bus, handle) = (address.clone(), receive.clone());
                            // Match rules filter broadcasts. Also check the unique sender for
                            // directed messages, invalidating the cache on ownership changes.
                            let owner = std::rc::Rc::new(RefCell::new(None::<String>));
                            let cached = owner.clone();
                            let _changes = c.subscribe_to_signal(
                                Some("org.freedesktop.DBus"),
                                Some("org.freedesktop.DBus"),
                                Some("NameOwnerChanged"),
                                Some("/org/freedesktop/DBus"),
                                None,
                                DBusSignalFlags::NONE,
                                move |s| {
                                    if let Some((name, _, _)) = s.parameters.get::<(String, String, String)>()
                                        && (name == interface || name == "org.gnome.Shell")
                                    {
                                        cached.take();
                                    }
                                },
                            );
                            let _subscription = c.subscribe_to_signal(
                                Some(interface),
                                Some(interface),
                                Some(member),
                                Some(path),
                                None,
                                DBusSignalFlags::NONE,
                                move |s| {
                                    let mut name = owner.borrow_mut();
                                    if name.is_none() {
                                        *name = resolve(&bus);
                                    }
                                    if name.as_deref() == Some(s.sender_name) {
                                        handle(s.parameters);
                                    }
                                },
                            );
                            if first {
                                if ready.send(()).is_err() {
                                    return;
                                }
                                first = false;
                            }
                            while !done.load(Ordering::Acquire) && !c.is_closed() {
                                ctx.iteration(true);
                            }
                        } else if first {
                            return;
                        }
                        if done.load(Ordering::Acquire) {
                            break;
                        }
                        thread::park_timeout(Duration::from_secs(2));
                        // A nested shell can have a new /proc/<pid>/root after a restart.
                        if let Some(now) = crate::gnome::bus() {
                            address = now;
                        }
                    }
                });
            })
            .ok()?;
        started.recv_timeout(Duration::from_secs(3)).ok()?;
        Some(Self { stop, context, worker })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.context.wakeup();
        self.worker.thread().unpark();
    }
}
