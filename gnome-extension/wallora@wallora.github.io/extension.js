// Wallora — GNOME Shell side.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// GNOME gives no layer-shell to ordinary programs, so Wallora opens one plain Wayland window
// per screen, titled "@wallora@<connector>". This extension:
//  - keeps those windows minimized, out of the overview, Alt+Tab, the dock and app lists;
//  - shows a live copy (Clutter.Clone) of each one in every background actor of its screen:
//    the desktop, the overview and the workspace previews;
//  - exports org.wallora.Shell on the session bus, so Wallora knows which screens show a
//    maximized or fullscreen window (Wayland windows included) and pauses like Wallpaper Engine.
// The approach — clones of the renderer window inside the background actors — follows the
// Hanabi extension (https://github.com/jeffshee/gnome-ext-hanabi, GPL-3.0).

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';

import {Extension, InjectionManager} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Background from 'resource:///org/gnome/shell/ui/background.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Workspace from 'resource:///org/gnome/shell/ui/workspace.js';
import * as WorkspaceThumbnail from 'resource:///org/gnome/shell/ui/workspaceThumbnail.js';

const PREFIX = '@wallora@';
const isWallora = win => win?.title?.startsWith(PREFIX) ?? false;

const DBUS_XML = `
<node>
  <interface name="org.wallora.Shell">
    <method name="GetState">
      <arg type="s" direction="out" name="json"/>
    </method>
  </interface>
</node>`;

function monitorForConnector(connector) {
    const mm = global.backend.get_monitor_manager();
    const i = mm.get_monitor_for_connector(connector);
    return i >= 0 ? i : null;
}

function isMaximized(w) {
    if (typeof w.is_maximized === 'function')
        return w.is_maximized();
    return w.get_maximized?.() === Meta.MaximizeFlags.BOTH;
}

function isFullscreen(w) {
    return typeof w.is_fullscreen === 'function' ? w.is_fullscreen() : !!w.fullscreen;
}

// The live copy of a screen's Wallora window, inside one background actor.
class LiveCopy {
    constructor(backgroundActor, findWindowActor) {
        this._bg = backgroundActor;
        this._find = findWindowActor;
        this._clone = null;
        this._pollId = 0;
        this._widget = new St.Widget({
            layout_manager: new Clutter.BinLayout(),
            x_expand: true,
            y_expand: true,
        });
        this._bg.layout_manager = new Clutter.BinLayout();
        this._bg.add_child(this._widget);
        this._widget.connect('destroy', () => this._cleanup());
        this._attach();
    }

    // `gone`: a window being destroyed, never picked again (it is still listed while it goes).
    _attach(gone = null) {
        const actor = this._find(this._bg.monitor, gone);
        if (!actor) {
            // Wallora not started yet: look again every second.
            if (!this._pollId) {
                this._pollId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 1000, () => {
                    if (this._find(this._bg.monitor)) {
                        this._pollId = 0;
                        this._attach();
                        return GLib.SOURCE_REMOVE;
                    }
                    return GLib.SOURCE_CONTINUE;
                });
            }
            return;
        }
        this._clone = new Clutter.Clone({source: actor, x_expand: true, y_expand: true});
        this._sourceGone = actor.connect('destroy', () => {
            this._clone?.destroy();
            this._clone = null;
            this._sourceActor = null;
            this._attach(actor);
        });
        this._sourceActor = actor;
        this._widget.add_child(this._clone);
    }

    _cleanup() {
        if (this._pollId)
            GLib.source_remove(this._pollId);
        this._pollId = 0;
        if (this._sourceActor && this._sourceGone)
            this._sourceActor.disconnect(this._sourceGone);
        this._sourceActor = null;
        this._clone = null;
    }

    // The window the copy shows (null while Wallora is not started or between two windows),
    // and the screen this background belongs to: GetState reports them, so Wallora can tell
    // when a copy did not follow (the screen then keeps GNOME's own, older picture).
    get sourceWindow() {
        return this._sourceActor ? this._sourceActor.meta_window : null;
    }

    get monitor() {
        return this._bg.monitor;
    }

    destroy() {
        this._widget.destroy();
    }
}

export default class WalloraExtension extends Extension {
    enable() {
        this._injections = new InjectionManager();
        this._copies = new Set();
        this._windowSignals = new Map();
        // The unfiltered list, kept before Wallora's windows are filtered out of it below.
        this._allActors = Shell.Global.prototype.get_window_actors.bind(global);

        const self = this;
        // Wallora's window for a screen, found among all window actors (unfiltered). While the
        // wallpaper changes, the old and the new one both exist for a moment: the copy stays on
        // the old one until it is closed, then moves to the newest one, with no gap between them.
        const findWindowActor = (monitor, gone = null) => {
            let found = null;
            for (const a of self._allActors()) {
                const w = a.meta_window;
                if (a !== gone && isWallora(w) && monitorForConnector(w.title.slice(PREFIX.length)) === monitor)
                    found = a;
            }
            return found;
        };

        // A live copy in every background GNOME creates: desktop, overview, workspace previews.
        this._injections.overrideMethod(Background.BackgroundManager.prototype, '_createBackgroundActor', original => {
            return function () {
                const bg = original.call(this);
                const copy = new LiveCopy(bg, findWindowActor);
                self._copies.add(copy);
                copy._widget.connect('destroy', () => self._copies.delete(copy));
                return bg;
            };
        });

        // Wallora's windows stay out of every window list.
        this._injections.overrideMethod(Shell.Global.prototype, 'get_window_actors', original => {
            return function () {
                return original.call(this).filter(a => !isWallora(a.meta_window));
            };
        });
        for (const proto of [Workspace.Workspace.prototype, WorkspaceThumbnail.WorkspaceThumbnail.prototype]) {
            this._injections.overrideMethod(proto, '_isOverviewWindow', original => {
                return function (win) {
                    return isWallora(win) ? false : original.call(this, win);
                };
            });
        }
        this._injections.overrideMethod(Meta.Display.prototype, 'get_tab_list', original => {
            return function (type, workspace) {
                return original.call(this, type, workspace).filter(w => !isWallora(w));
            };
        });
        this._injections.overrideMethod(Shell.WindowTracker.prototype, 'get_window_app', original => {
            return function (win) {
                return isWallora(win) ? null : original.call(this, win);
            };
        });
        this._injections.overrideMethod(Shell.App.prototype, 'get_windows', original => {
            return function () {
                return original.call(this).filter(w => !isWallora(w));
            };
        });
        this._injections.overrideMethod(Shell.App.prototype, 'get_n_windows', () => {
            return function () {
                return this.get_windows().length;
            };
        });
        this._injections.overrideMethod(Shell.AppSystem.prototype, 'get_running', original => {
            return function () {
                return original.call(this).filter(app => app.get_n_windows() > 0);
            };
        });

        // Wallora's windows: on their screen, full size, then minimized (the copies show them).
        this._mapId = global.window_manager.connect_after('map', (_wm, actor) => {
            const w = actor.get_meta_window();
            if (isWallora(w))
                this._manage(w);
        });
        for (const a of this._allActors()) {
            if (isWallora(a.meta_window))
                this._manage(a.meta_window);
        }

        this._dbus = Gio.DBusExportedObject.wrapJSObject(DBUS_XML, this);
        this._dbus.export(Gio.DBus.session, '/org/wallora/Shell');
        this._nameId = Gio.bus_own_name_on_connection(Gio.DBus.session, 'org.wallora.Shell', Gio.BusNameOwnerFlags.NONE, null, null);

        this._reloadBackgrounds();
    }

    _manage(w) {
        if (this._windowSignals.has(w))
            return;
        const place = () => {
            const m = monitorForConnector(w.title.slice(PREFIX.length));
            if (m === null)
                return;
            const r = global.display.get_monitor_geometry(m);
            if (w.get_monitor() !== m)
                w.move_to_monitor(m);
            const f = w.get_frame_rect();
            if (f.x !== r.x || f.y !== r.y || f.width !== r.width || f.height !== r.height)
                w.move_resize_frame(false, r.x, r.y, r.width, r.height);
            if (!w.minimized)
                w.minimize();
        };
        const ids = [
            w.connect('notify::minimized', () => {
                if (!w.minimized)
                    w.minimize();
            }),
            w.connect('position-changed', place),
            w.connect('unmanaged', () => this._windowSignals.delete(w)),
        ];
        this._windowSignals.set(w, ids);
        place();
        // The copies of this screen may have been made before the window existed.
        this._reloadBackgrounds();
    }

    // org.wallora.Shell.GetState: screens, the windows that could cover them, and what every
    // live copy shows (the Wallora window's process, 0 when the copy waits for one).
    GetState() {
        const ws = global.workspace_manager.get_active_workspace();
        const focus = global.display.focus_window;
        const monitors = [];
        for (let i = 0; i < global.display.get_n_monitors(); i++) {
            const r = global.display.get_monitor_geometry(i);
            monitors.push({index: i, x: r.x, y: r.y, width: r.width, height: r.height, scale: global.display.get_monitor_scale(i)});
        }
        const windows = [];
        for (const a of this._allActors()) {
            const w = a.meta_window;
            if (!w || isWallora(w) || w.minimized || !w.located_on_workspace(ws))
                continue;
            if (w.get_window_type() !== Meta.WindowType.NORMAL)
                continue;
            windows.push({
                monitor: w.get_monitor(),
                maximized: isMaximized(w),
                fullscreen: isFullscreen(w),
                focused: w === focus,
                pid: w.get_pid(),
                wmclass: w.get_wm_class() ?? '',
                app: w.get_gtk_application_id() ?? w.get_sandboxed_app_id?.() ?? '',
            });
        }
        const clones = [];
        for (const copy of this._copies)
            clones.push({monitor: copy.monitor, pid: copy.sourceWindow?.get_pid() ?? 0});
        // relay: this version switches wallpapers without a gap (the launcher overlaps them).
        return JSON.stringify({monitors, windows, clones, overview: Main.overview.visible, relay: true});
    }

    _reloadBackgrounds() {
        global.compositor.get_laters().add(Meta.LaterType.BEFORE_REDRAW, () => {
            Main.layoutManager._updateBackgrounds();
            try {
                Main.overview._overview._controls._workspacesDisplay._updateWorkspacesViews();
            } catch {
                // Overview internals differ between GNOME versions: the next open rebuilds them.
            }
            return GLib.SOURCE_REMOVE;
        });
    }

    disable() {
        if (this._nameId)
            Gio.bus_unown_name(this._nameId);
        this._nameId = 0;
        this._dbus?.unexport();
        this._dbus = null;
        if (this._mapId)
            global.window_manager.disconnect(this._mapId);
        this._mapId = 0;
        for (const [w, ids] of this._windowSignals) {
            ids.forEach(id => w.disconnect(id));
            if (w.minimized)
                w.unminimize();
        }
        this._windowSignals.clear();
        this._injections.clear();
        this._injections = null;
        for (const c of [...this._copies])
            c.destroy();
        this._copies.clear();
        this._reloadBackgrounds();
    }
}
