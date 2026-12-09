// Wallora — GNOME Shell side.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// GNOME gives no layer-shell to ordinary programs, so Wallora opens one plain Wayland window
// per screen, titled "@wallora@<connector>". This extension:
//  - keeps those windows minimized, out of the overview, Alt+Tab, the dock and app lists;
//  - shows a live copy (Clutter.Clone) of each one in every background actor of its screen:
//    the desktop, the overview and the workspace previews;
//  - exports org.wallora.Shell on the session bus, so Wallora knows which screens show a
//    maximized or fullscreen window (Wayland windows included) and pauses like Wallpaper Engine;
//  - paints the shell's interface with the wallpaper's exact theme colour when Wallora asks
//    (SetAccent), where GNOME itself knows nine accent colours only;
//  - reports the pointer to Wallora there (position, presses on the wallpaper itself): Wayland
//    never tells its windows where the pointer is elsewhere, and their mouse parallax and
//    click effects need it.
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

import {AccentPainter} from './accent.js';
import {probeBurst, probeEvent, probeStop} from './probe.js';

const pidOf = a => a?.meta_window?.get_pid?.() ?? 0;

const PREFIX = '@wallora@';
const isWallora = win => win?.title?.startsWith(PREFIX) ?? false;

// The pointer is read this often while a Wallora window exists, and sent only when it moved or
// a button changed (Wallpaper Engine drives the parallax with the cursor's position; a
// wallpaper's click effects need the buttons). A press on the wallpaper is sent at once.
const POINTER_EVERY_MS = 16;
// The position is sent again this long after a Wallora window appeared: the player only
// starts listening once its windows exist.
const POINTER_AGAIN_MS = 500;
// A Wallora window that is not minimised takes the desktop with it. Mutter keeps a plain window
// down by itself, but anything can raise one (a workspace change, a client request): the windows
// are looked at this often, and put back down.
const MINIMISED_EVERY_MS = 500;

const DBUS_XML = `
<node>
  <interface name="org.wallora.Shell">
    <method name="GetState">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="SetAccent">
      <arg type="s" direction="in" name="color"/>
    </method>
    <method name="SetFixedOverview">
      <arg type="b" direction="in" name="fixed"/>
    </method>
    <signal name="Pointer">
      <arg type="s" name="json"/>
    </signal>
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
    // `takesPresses`: the desktop's copies are reactive, so that the shell brings them a press
    // made where nothing else stands (a window, the panel or a dialog takes it otherwise): that
    // is a press on the wallpaper, which Wallora's wallpapers react to. The copies the overview
    // and its previews show stay indifferent to the pointer, as GNOME's own backgrounds are.
    constructor(backgroundActor, findWindowActor, takesPresses) {
        this._bg = backgroundActor;
        this._find = findWindowActor;
        this._clone = null;
        // The old window's copy, kept under the new one while the wallpaper changes.
        this._under = null;
        this._pollId = 0;
        this._widget = new St.Widget({
            layout_manager: new Clutter.BinLayout(),
            x_expand: true,
            y_expand: true,
            reactive: takesPresses,
        });
        this._bg.layout_manager = new Clutter.BinLayout();
        this._bg.add_child(this._widget);
        this._widget.connect('destroy', () => {
            probeEvent(`copy gone monitor ${this._bg.monitor} desktop ${takesPresses}`);
            this._cleanup();
        });
        probeEvent(`copy made monitor ${this._bg.monitor} desktop ${takesPresses}`);
        this._attach();
    }

    // `gone`: a window being destroyed, never picked again (it is still listed while it goes).
    _attach(gone = null) {
        const actor = this._find(this._bg.monitor, gone);
        probeEvent(`attach monitor ${this._bg.monitor} pid ${pidOf(actor)}${gone ? ` (gone ${pidOf(gone)})` : ''}`);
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
        if (this._pollId)
            GLib.source_remove(this._pollId);
        this._pollId = 0;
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

    // A new Wallora window on this screen: the copy shows it at once, on top. The old window's
    // copy stays under it until that window closes: a new window has no picture for a moment
    // after it maps, and the copy of a window without a picture is see-through — what showed
    // through was GNOME's own picture, a still of the OLD wallpaper. Waiting for the old
    // window to close before showing the new one kept the old wallpaper on screen while the
    // new one ran: here the new one covers it as soon as it has a picture.
    follow() {
        const actor = this._find(this._bg.monitor);
        if (!actor || actor === this._sourceActor)
            return;
        probeEvent(`follow monitor ${this._bg.monitor} from pid ${pidOf(this._sourceActor)} to pid ${pidOf(actor)}`);
        this._dropUnder();
        if (this._sourceActor && this._sourceGone)
            this._sourceActor.disconnect(this._sourceGone);
        if (this._clone && this._sourceActor) {
            const under = {actor: this._sourceActor, clone: this._clone, gone: 0};
            under.gone = under.actor.connect('destroy', () => {
                under.gone = 0;
                if (this._under === under)
                    this._dropUnder();
            });
            this._under = under;
        } else {
            this._clone?.destroy();
        }
        this._sourceActor = null;
        this._sourceGone = 0;
        this._clone = null;
        this._attach();
    }

    // The old window's copy goes: its window closed, or a newer one came.
    _dropUnder() {
        const under = this._under;
        if (!under)
            return;
        probeEvent(`under dropped monitor ${this._bg.monitor} pid ${pidOf(under.actor)}`);
        this._under = null;
        if (under.gone)
            under.actor.disconnect(under.gone);
        under.clone.destroy();
    }

    _cleanup() {
        if (this._pollId)
            GLib.source_remove(this._pollId);
        this._pollId = 0;
        // The widget is being destroyed with its children: only the signal is let go here.
        if (this._under?.gone)
            this._under.actor.disconnect(this._under.gone);
        this._under = null;
        if (this._sourceActor && this._sourceGone)
            this._sourceActor.disconnect(this._sourceGone);
        this._sourceActor = null;
        this._clone = null;
    }

    // The window the copy shows (null while Wallora is not started or between two windows),
    // and the screen this background belongs to: GetState reports them, so Wallora can tell
    // when a copy did not follow (the screen then keeps GNOME's own, older picture).
    // The wallpaper at its own size and place on the screen `m` (stage coordinates), whatever
    // size and place the copy has now: the copy shows the part of it that lies over the copy,
    // and hides the rest. The copy may be scaled by its parents (the overview's animations):
    // the scale is undone too.
    placeFixed(m) {
        if (!m)
            return;
        const [wx, wy] = this._widget.get_transformed_position();
        const [tw] = this._widget.get_transformed_size();
        const k = this._widget.width > 0 ? tw / this._widget.width : 0;
        if (!(k > 0) || !Number.isFinite(wx) || !Number.isFinite(wy))
            return;
        this._widget.clip_to_allocation = true;
        // A BinLayout squeezes a child with a fixed position back into its own box (measured on
        // the desktop: the wallpaper came out whole, squeezed into the card, a little shifted).
        // A FixedLayout gives each child exactly its own position and size.
        if (!(this._widget.layout_manager instanceof Clutter.FixedLayout))
            this._widget.layout_manager = new Clutter.FixedLayout();
        for (const clone of [this._clone, this._under?.clone]) {
            if (!clone)
                continue;
            clone.set_size(m.width / k, m.height / k);
            clone.set_position((m.x - wx) / k, (m.y - wy) / k);
        }
        this._fixed = true;
    }

    // Back to filling the copy (the desktop, and the overview with the setting off).
    placeFilling() {
        if (!this._fixed)
            return;
        this._fixed = false;
        this._widget.clip_to_allocation = false;
        this._widget.layout_manager = new Clutter.BinLayout();
        for (const clone of [this._clone, this._under?.clone]) {
            if (!clone)
                continue;
            clone.fixed_position_set = false;
            clone.set_size(-1, -1);
        }
    }

    // Whether the copy shows a Wallora window now.
    get live() {
        return this._clone !== null;
    }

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
        // « Fond fixe dans la vue d'ensemble » (Wallora's settings, on unless turned off): when
        // the overview opens, the wallpaper is not shrunk into the workspace card. It keeps its
        // size and its place on the screen, still playing, and the card shows the part of it
        // that lies under the card — what lies outside is hidden, not cut away: when the card
        // grows back to the whole screen, the whole wallpaper is there as it was.
        this._fixedOverview = true;
        this._placeId = 0;
        // The cursor and the wallpaper's presses, reported to Wallora while one of its windows
        // exists (`_watchPointer`, which the windows already there ask for below — before the
        // D-Bus service exists: what cannot be sent yet waits on the next tick).
        this._pointer = {x: 0, y: 0, left: false, right: false, dirty: false};
        this._pointerTickId = 0;
        this._pointerAgainId = 0;
        this._buttonId = 0;
        this._minimisedId = 0;
        // The unfiltered list, kept before Wallora's windows are filtered out of it below.
        this._allActors = Shell.Global.prototype.get_window_actors.bind(global);

        const self = this;
        // Wallora's window for a screen, found among all window actors (unfiltered). While the
        // wallpaper changes, the old and the new one both exist for a moment: the newest one is
        // taken, by the order mutter made them in — the order of the list is the stacking order,
        // which a minimised window does not keep.
        const sequence = w => w.get_stable_sequence?.() ?? 0;
        const findWindowActor = (monitor, gone = null) => {
            let found = null;
            for (const a of self._allActors()) {
                const w = a.meta_window;
                if (a !== gone && isWallora(w) && monitorForConnector(w.title.slice(PREFIX.length)) === monitor &&
                    (found === null || sequence(w) >= sequence(found.meta_window)))
                    found = a;
            }
            return found;
        };
        this._findWindowActor = findWindowActor;

        // A live copy in every background GNOME creates: desktop, overview, workspace previews.
        // The desktop's backgrounds are the ones without the overview's vignette.
        this._injections.overrideMethod(Background.BackgroundManager.prototype, '_createBackgroundActor', original => {
            return function () {
                const bg = original.call(this);
                const copy = new LiveCopy(bg, findWindowActor, !this._vignette);
                bg._walloraCopy = copy;
                // The overview's workspace backgrounds are the ones whose position GNOME does
                // not control (it shrinks them with the workspace).
                copy.card = this._controlPosition === false;
                self._copies.add(copy);
                copy._widget.connect('destroy', () => self._copies.delete(copy));
                copy._widget.connect('button-press-event', (_widget, event) => self._relay(() => self._walloraPress(event)));
                return bg;
            };
        });

        // GNOME's picture changed (Wallora gives it a still of every new wallpaper): GNOME puts a
        // new background under the old one and fades the old one out over a second. Measured on
        // the desktop, that fade showed a picture that was not the wallpaper for most of that
        // second — the old wallpaper coming back after the new one. While Wallora's copy shows
        // the wallpaper, both backgrounds show the same live window: the old one goes at once,
        // as GNOME itself does during a screen transition.
        this._injections.overrideMethod(Background.BackgroundManager.prototype, '_swapBackgroundActor', original => {
            return function (...args) {
                const old = this.backgroundActor;
                const result = original.apply(this, args);
                if (old && old !== this.backgroundActor && old._walloraCopy?.live && this.backgroundActor?._walloraCopy?.live) {
                    probeEvent(`old background removed at once, monitor ${this._monitorIndex}`);
                    old.remove_all_transitions?.();
                    old.destroy();
                }
                return result;
            };
        });

        // The probe: when GNOME makes a new background and when it puts it in place of the old.
        for (const name of ['_updateBackgroundActor', '_swapBackgroundActor']) {
            this._injections.overrideMethod(Background.BackgroundManager.prototype, name, original => {
                return function (...args) {
                    probeEvent(`${name} monitor ${this._monitorIndex} vignette ${this._vignette}`);
                    return original.apply(this, args);
                };
            });
        }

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

        // The fixed wallpaper of the overview: made now, and again when the screens change.
        this._overviewIds = [
            Main.overview.connect('showing', () => this._relay(() => this._placeCards())),
            Main.overview.connect('hidden', () => this._relay(() => this._releaseCards())),
        ];

        this._reloadBackgrounds();
    }

    // Wallora's first window is here: read the pointer's position often enough for the
    // parallax, and watch the buttons. Nothing is consumed — the events keep going to whatever
    // they belong to (the windows, the panel, the overview).
    _watchPointer() {
        // The position where the cursor is now.
        this._pointer.dirty = true;
        if (!this._buttonId)
            this._buttonId = global.stage.connect('captured-event', (_stage, event) => this._relay(() => this._stageButton(event)));
        if (!this._pointerTickId)
            this._pointerTickId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, POINTER_EVERY_MS, () => this._relayTick());
        // And once more shortly after: the player starts listening only now.
        if (this._pointerAgainId)
            GLib.source_remove(this._pointerAgainId);
        this._pointerAgainId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, POINTER_AGAIN_MS, () => {
            this._pointerAgainId = 0;
            this._pointer.dirty = true;
            return GLib.SOURCE_REMOVE;
        });
    }

    // Whatever fails inside a shell handler is reported and goes no further: the relay (an
    // extra over the extension's own work) and the windows it places must never break the
    // shell's own handling.
    _relay(what, why = 'Wallora: the pointer relay failed') {
        try {
            what();
        } catch (e) {
            logError(e, why);
        }
    }

    // One tick of the position: a failure ends the ticks (they would only fail again).
    _relayTick() {
        let keep = false;
        this._relay(() => {
            keep = this._pointerPulse() === GLib.SOURCE_CONTINUE;
        });
        if (!keep)
            this._pointerTickId = 0;
        return keep;
    }

    _unwatchPointer() {
        if (this._buttonId)
            global.stage.disconnect(this._buttonId);
        this._buttonId = 0;
        if (this._pointerTickId)
            GLib.source_remove(this._pointerTickId);
        this._pointerTickId = 0;
        if (this._pointerAgainId)
            GLib.source_remove(this._pointerAgainId);
        this._pointerAgainId = 0;
        this._pointer.left = false;
        this._pointer.right = false;
    }

    // Every Wallora window must stay minimised: the copies show them, the windows themselves
    // must never be in front of the desktop. The signal handler does it at once; this looks
    // again, for anything that raised a window without telling the extension.
    _watchMinimised() {
        if (this._minimisedId)
            return;
        this._minimisedId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, MINIMISED_EVERY_MS, () => {
            let keep = false;
            this._relay(() => {
                for (const w of this._windowSignals.keys()) {
                    if (!w.minimized)
                        w.minimize();
                    this._hideMinimised(w);
                }
                keep = this._windowSignals.size > 0;
            }, 'Wallora: keeping the windows minimised failed');
            if (!keep)
                this._minimisedId = 0;
            return keep ? GLib.SOURCE_CONTINUE : GLib.SOURCE_REMOVE;
        });
    }

    // A minimised Wallora window's picture is never drawn in front of the desktop.
    _hideMinimised(w) {
        const actor = w.get_compositor_private?.();
        if (w.minimized && actor?.visible)
            actor.hide();
    }

    _unwatchMinimised() {
        if (this._minimisedId)
            GLib.source_remove(this._minimisedId);
        this._minimisedId = 0;
    }

    // 'left' or 'right' for a press or release of one of those buttons, else null.
    _sideOf(event) {
        const button = event.get_button();
        return button === Clutter.BUTTON_PRIMARY ? 'left' : button === Clutter.BUTTON_SECONDARY ? 'right' : null;
    }

    // Every button event, before anything else sees it: a press anywhere but on the wallpaper
    // and every release (the wallpaper's own included) clear the button, at once, so that it
    // never sticks. A press on the wallpaper comes right after, and sets its own.
    _stageButton(event) {
        const type = event.type();
        if (type === Clutter.EventType.BUTTON_PRESS || type === Clutter.EventType.BUTTON_RELEASE) {
            const side = this._sideOf(event);
            if (side && this._pointer[side]) {
                this._pointer[side] = false;
                this._pointer.dirty = true;
                this._pointerPulse();
            }
        }
        return Clutter.EVENT_PROPAGATE;
    }

    // A press on the wallpaper itself: on the desktop, where nothing else stands in front of
    // its copy. Never in the overview, whose previews are not the wallpaper.
    _walloraPress(event) {
        const side = this._sideOf(event);
        if (side && this._pointer && !Main.overview.visible) {
            this._pointer[side] = true;
            this._pointer.dirty = true;
            this._pointerPulse();
        }
        return Clutter.EVENT_PROPAGATE;
    }

    // Sends the pointer when it changed (`dirty`), reading where it is now. The position comes
    // straight from the shell: under Wayland it keeps the pointer's motion to itself where the
    // windows are.
    _pointerPulse() {
        const p = this._pointer;
        if (!p)
            return GLib.SOURCE_REMOVE;
        const [x, y] = global.get_pointer();
        if (x !== p.x || y !== p.y) {
            p.x = x;
            p.y = y;
            p.dirty = true;
        }
        if (p.dirty && this._dbus) {
            p.dirty = false;
            this._dbus.emit_signal('Pointer', new GLib.Variant('(s)', [JSON.stringify({x, y, left: p.left, right: p.right})]));
        }
        return GLib.SOURCE_CONTINUE;
    }

    _manage(w) {
        if (this._windowSignals.has(w))
            return;
        probeEvent(`map ${w.title} pid ${w.get_pid?.()} seq ${w.get_stable_sequence?.()} minimized ${w.minimized}`);
        probeBurst(Main.layoutManager.monitors);
        // The shell is animating the window in (its map effect, which ends by showing the
        // window's picture at full opacity). Minimised in the middle of it, the window was
        // shown again by the end of the effect while mutter held it minimised: a picture of
        // the wallpaper the size of the screen, drawn over every other window, which then
        // looked gone until something raised them. The effect is ended first.
        this._relay(() => w.get_compositor_private?.()?.remove_all_transitions?.(), 'Wallora: ending the map effect failed');
        // Placing and minimising a Wallora window runs in the shell's own handlers (a screen
        // unplugged between two reads makes it fail): reported, never thrown at the shell.
        //
        // A window is placed, then minimised, and left alone while it is minimised and its screen
        // has not changed: mutter fails an assertion when a window that is not in the stack is
        // moved or resized. `place` must not run inside itself either — moving a window makes
        // mutter emit `position-changed` before the call returns.
        let placing = false;
        let placedAt = null;
        const place = () => this._relay(() => {
            if (placing)
                return;
            placing = true;
            try {
                const m = monitorForConnector(w.title.slice(PREFIX.length));
                const r = m === null ? null : global.display.get_monitor_geometry(m);
                const same = r !== null && placedAt !== null && r.x === placedAt.x && r.y === placedAt.y &&
                    r.width === placedAt.width && r.height === placedAt.height;
                if (!w.minimized || !same) {
                    if (r !== null) {
                        if (w.get_monitor() !== m)
                            w.move_to_monitor(m);
                        const f = w.get_frame_rect();
                        if (f.x !== r.x || f.y !== r.y || f.width !== r.width || f.height !== r.height)
                            w.move_resize_frame(false, r.x, r.y, r.width, r.height);
                        placedAt = {x: r.x, y: r.y, width: r.width, height: r.height};
                    }
                    // Minimised whatever happened above: a Wallora window left in front of the
                    // desktop hides the whole interface, which is worse than a screen that keeps
                    // GNOME's own picture until the next wallpaper.
                    if (!w.minimized)
                        w.minimize();
                }
            } finally {
                placing = false;
            }
        }, 'Wallora: placing a window failed');
        const ids = [
            w.connect('notify::minimized', () => this._relay(() => {
                probeEvent(`minimized ${w.minimized} ${w.title} pid ${w.get_pid?.()}`);
                if (!w.minimized)
                    w.minimize();
            }, 'Wallora: keeping a window minimised failed')),
            w.connect('position-changed', place),
            w.connect('unmanaged', () => {
                probeEvent(`unmanaged ${w.title} pid ${w.get_pid?.()}`);
                this._windowSignals.delete(w);
                // The last one is gone: the pointer is nobody's now, and no window is left to
                // keep down.
                if (this._windowSignals.size === 0) {
                    this._relay(() => this._unwatchPointer());
                    this._relay(() => this._unwatchMinimised());
                }
            }),
        ];
        this._windowSignals.set(w, ids);
        this._relay(() => this._watchPointer());
        this._relay(() => this._watchMinimised());
        place();
        // Whatever shows a minimised window's picture again (an effect that ends late) is
        // undone here, then twice a second by the watch: the copies paint it all the same.
        this._relay(() => this._hideMinimised(w), 'Wallora: hiding a minimised window failed');
        // The copies show the new window now: rebuilding GNOME's backgrounds instead showed its
        // own picture (the still of the wallpaper before) while they were made again.
        for (const copy of this._copies)
            this._relay(() => copy.follow(), 'Wallora: moving a copy to the new window failed');
    }

    // org.wallora.Shell.GetState: screens, the windows that could cover them, and what every
    // live copy shows (the Wallora window's process, 0 when the copy waits for one).
    // The wallpaper's theme colour, `#rrggbb`, on the shell's interface; '' gives GNOME's own
    // accent back. Made only when first asked: a shell that never gets a colour is not touched.
    // org.wallora.Shell.SetFixedOverview: the setting « Fond fixe dans la vue d'ensemble ».
    SetFixedOverview(fixed) {
        this._relay(() => {
            this._fixedOverview = Boolean(fixed);
            if (Main.overview.visible)
                this._placeCards();
            else
                this._releaseCards();
        }, 'Wallora: setting the overview background failed');
    }

    // While the overview is open, the workspace cards' copies are placed again before every
    // frame: the cards move and change size while the overview opens and closes.
    _placeCards() {
        if (!this._fixedOverview) {
            this._releaseCards();
            return;
        }
        const place = () => {
            for (const copy of this._copies) {
                if (copy.card)
                    copy.placeFixed(Main.layoutManager.monitors[copy.monitor]);
            }
        };
        place();
        if (this._placeId)
            return;
        this._placeId = global.compositor.get_laters().add(Meta.LaterType.BEFORE_REDRAW, () => {
            this._relay(place, 'Wallora: placing the overview background failed');
            return GLib.SOURCE_CONTINUE;
        });
    }

    // The overview closed (or the setting is off): the cards' copies fill their card again.
    _releaseCards() {
        if (this._placeId)
            global.compositor.get_laters().remove(this._placeId);
        this._placeId = 0;
        for (const copy of this._copies) {
            if (copy.card)
                copy.placeFilling();
        }
    }

    SetAccent(color) {
        probeEvent(`accent ${color}`);
        this._relay(() => {
            this._accent ??= new AccentPainter();
            this._accent.set(color);
        }, 'Wallora: painting the accent failed');
    }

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
        // accent: this version paints the wallpaper's exact colour (SetAccent).
        // pointer: this version reports the pointer (the shell keeps an older one until the
        // next login, so a player can tell why the cursor stays dead).
        return JSON.stringify({monitors, windows, clones, overview: Main.overview.visible, relay: true, pointer: true, accent: true, fixedOverview: true});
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
        probeStop();
        for (const id of this._overviewIds ?? [])
            Main.overview.disconnect(id);
        this._overviewIds = [];
        this._releaseCards();
        this._relay(() => this._accent?.destroy(), 'Wallora: giving the shell its accent back failed');
        this._accent = null;
        this._unwatchPointer();
        this._unwatchMinimised();
        this._pointer = null;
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
