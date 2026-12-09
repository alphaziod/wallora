"""A stand-in for GNOME Shell, for the tests of this crate: it owns the names of
WALLORA_FAKE_NAMES (the shell's, the extension's and mutter's), answers GetState with
WALLORA_FAKE_STATE, answers mutter's GetCurrentState with the state it was given, and
sends the signals written on its standard input (a line "!Member payload" names another
member of the extension's interface, a line "@Member" names a signal of mutter's display
configuration, a line "%json" gives the state mutter's GetCurrentState answers). It is only
used on a bus of the test's own."""

import json
import os
import sys
import threading

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

# The types mutter gives its state in.
MONITORS = "a((ssss)a(siiddada{sv})a{sv})"
LOGICAL = "a(iiduba(ssss)a{sv})"
STATE_TYPE = "(u" + MONITORS + LOGICAL + "a{sv})"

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
  <interface name="org.gnome.Mutter.DisplayConfig">
    <method name="GetCurrentState">
      <arg type="u" name="serial" direction="out"/>
      <arg type="a((ssss)a(siiddada{sv})a{sv})" name="monitors" direction="out"/>
      <arg type="a(iiduba(ssss)a{sv})" name="logical_monitors" direction="out"/>
      <arg type="a{sv}" name="properties" direction="out"/>
    </method>
    <signal name="MonitorsChanged"/>
  </interface>
</node>
"""

STATE = os.environ.get("WALLORA_FAKE_STATE", "{}")

# The state mutter's GetCurrentState answers. It is changed while the fake runs.
CURRENT = {"monitors": [], "logical": [], "properties": {}}

# The file the state is read from, when the test gave one: the test writes it before it
# makes mutter say the screens changed.
CURRENT_FILE = os.environ.get("WALLORA_FAKE_CURRENT", "")


def say(text):
    """The test may be gone already: a broken pipe is nothing."""
    try:
        print(text, flush=True)
    except OSError:
        pass


def variants(props):
    """The properties of a monitor, a mode or the screen, as mutter gives them."""
    return {k: GLib.Variant(v["type"], v["data"]) for k, v in props.items()}


def build_state(state):
    """The state of the screens, as mutter gives it."""
    monitors = []
    for connector, modes, props in state.get("monitors", []):
        values = []
        for mode in modes:
            name, width, height, refresh, scale, scales, mode_props = mode
            values.append((name, width, height, refresh, scale, scales, variants(mode_props)))
        monitors.append((tuple(connector), values, variants(props)))
    logical = []
    for entry in state.get("logical", []):
        x, y, scale, transform, primary, connector, props = entry
        # The connectors of a screen are a list, as mutter gives them.
        logical.append((x, y, scale, transform, primary, [tuple(connector)], variants(props)))
    return GLib.Variant(
        STATE_TYPE,
        (state.get("serial", 1), monitors, logical, variants(state.get("properties", {}))),
    )


def current_state():
    """The state mutter's GetCurrentState answers: the file the test wrote, when there is one."""
    if CURRENT_FILE:
        try:
            with open(CURRENT_FILE) as f:
                return json.load(f)
        except OSError:
            return {}
    return CURRENT


def on_call(connection, sender, path, interface, method, parameters, invocation):
    if method == "GetState":
        invocation.return_value(GLib.Variant("(s)", (STATE,)))
    elif method == "GetCurrentState":
        invocation.return_value(build_state(current_state()))
    else:
        invocation.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)


def send(bus):
    """Every line read is a signal to send, or a state to answer with."""
    global CURRENT
    try:
        for line in sys.stdin:
            line = line.rstrip("\n")
            if not line:
                continue
            member = "Pointer"
            interface = "org.wallora.Shell"
            path = "/org/wallora/Shell"
            if line.startswith("!"):
                member, line = line[1:].split(" ", 1)
            elif line.startswith("@"):
                # A signal of mutter's display configuration.
                member = line[1:].strip()
                interface = "org.gnome.Mutter.DisplayConfig"
                path = "/org/gnome/Mutter/DisplayConfig"
                line = ""
            elif line.startswith("%"):
                # The state mutter's GetCurrentState answers from now on.
                CURRENT = json.loads(line[1:])
                continue
            bus.emit_signal(None, path, interface, member, GLib.Variant("(s)", (line,)))
    except OSError:
        pass


bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
node = Gio.DBusNodeInfo.new_for_xml(XML)
bus.register_object("/org/wallora/Shell", node.interfaces[0], on_call, None, None)
bus.register_object("/org/gnome/Mutter/DisplayConfig", node.interfaces[1], on_call, None, None)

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
