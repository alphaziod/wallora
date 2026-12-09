"""A stand-in for GNOME Shell, for the tests of this crate: it owns the names of
WALLORA_FAKE_NAMES (the shell's and the extension's), answers GetState with
WALLORA_FAKE_STATE, and sends the signals written on its standard input (a line
"!Member payload" names another member). It is only used on a bus of the test's own."""

import os
import sys
import threading

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

XML = """
<node>
  <interface name="org.wallora.Shell">
    <method name="GetState">
      <arg type="s" name="state" direction="out"/>
    </method>
    <signal name="Pointer">
      <arg type="s" name="pointer"/>
    </signal>
  </interface>
</node>
"""

STATE = os.environ.get("WALLORA_FAKE_STATE", "{}")


def say(text):
    """The test may be gone already: a broken pipe is nothing."""
    try:
        print(text, flush=True)
    except OSError:
        pass


def on_call(connection, sender, path, interface, method, parameters, invocation):
    if method == "GetState":
        invocation.return_value(GLib.Variant("(s)", (STATE,)))
    else:
        invocation.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)


def send(bus):
    """Every line read is a signal to send."""
    try:
        for line in sys.stdin:
            line = line.rstrip("\n")
            if not line:
                continue
            member = "Pointer"
            if line.startswith("!"):
                member, line = line[1:].split(" ", 1)
            bus.emit_signal(None, "/org/wallora/Shell", "org.wallora.Shell", member, GLib.Variant("(s)", (line,)))
    except OSError:
        pass


bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
node = Gio.DBusNodeInfo.new_for_xml(XML)
bus.register_object("/org/wallora/Shell", node.interfaces[0], on_call, None, None)

names = [n for n in os.environ.get("WALLORA_FAKE_NAMES", "").split(",") if n]
left = len(names)


def acquired(connection, name):
    global left
    left -= 1
    if left == 0:
        say("ready")


def lost(connection, name):
    GLib.MainLoop().quit()


for name in names:
    Gio.bus_own_name_on_connection(bus, name, Gio.BusNameOwnerFlags.NONE, acquired, lost)

if not names:
    say("ready")

threading.Thread(target=send, args=(bus,), daemon=True).start()
GLib.MainLoop().run()
