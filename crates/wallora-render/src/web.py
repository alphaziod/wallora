# Embedded by the player. Runs inside a private mount, network and display namespace.
import sys
from pathlib import Path
import gi
gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
gi.require_foreign("cairo")
from gi.repository import GLib, Gtk, WebKit2

width, height = map(int, sys.argv[2:4])
window = Gtk.Window()
window.set_default_size(width, height)
window.set_decorated(False)
view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
view.set_is_muted(True)
view.connect("permission-request", lambda _, request: request.deny() or True)
view.connect("load-failed", lambda *_: Gtk.main_quit() or True)
view.connect("web-process-terminated", lambda *_: Gtk.main_quit())
window.add(view)
window.show_all()

def ready(view, result):
    surface = view.get_snapshot_finish(result)
    if (surface.get_width(), surface.get_height(), surface.get_stride()) != (width, height, width * 4):
        sys.exit(1)
    sys.stdout.buffer.write(surface.get_data())
    sys.stdout.buffer.flush()
    if not sys.stdin.buffer.read(1):
        Gtk.main_quit()
    else:
        GLib.timeout_add(33, capture)

def capture():
    view.get_snapshot(WebKit2.SnapshotRegion.VISIBLE, WebKit2.SnapshotOptions.NONE, None, ready)
    return False

def loaded(view, event):
    if event == WebKit2.LoadEvent.FINISHED:
        view.disconnect(handler)
        GLib.timeout_add(100, capture)

handler = view.connect("load-changed", loaded)
view.load_uri((Path("/project") / sys.argv[1]).as_uri())
Gtk.main()
