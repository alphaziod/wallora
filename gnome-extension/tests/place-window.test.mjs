// Wallora — how the extension places and minimises a Wallora window, without GNOME Shell.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// A Wallora window is a plain Wayland window the shell shows as the background: the extension
// puts it on its screen, at the screen's size, and minimises it. Three rules keep that from
// going wrong in a real session, where a mistake costs a login to find:
//   - placing must not run inside itself (moving a window makes mutter emit `position-changed`
//     at once, inside the call);
//   - a minimised window is left alone while its screen has not changed (mutter fails an
//     assertion when a window that is not in the stack is moved or resized);
//   - a window the shell cannot place is minimised all the same: one left in front of the
//     desktop hides the whole interface.
//
//   node gnome-extension/tests/place-window.test.mjs      (Node 22.15 or later)
//
// Not part of tools/check-all.sh: it needs Node, which building Wallora does not.

import assert from 'node:assert/strict';
import {loadExtension} from './harness.mjs';

const {Extension, GLib, Meta, Shell, Actor} = await loadExtension();
const errors = [];
globalThis.logError = (e, why) => errors.push(`${why}: ${e}`);

// Two screens; the second one is the vertical one.
const SCREENS = [
    {connector: 'DP-1', x: 0, y: 360, width: 2048, height: 1152, scale: 1.25},
    {connector: 'HDMI-1', x: 2048, y: 0, width: 1080, height: 1920, scale: 1},
];
let geometryReads = 0;
globalThis.global = Object.assign(new Shell.Global(), {
    stage: {connect() { return 1; }, disconnect() {}},
    pointer: [0, 0], get_pointer() { return this.pointer; },
    backend: {get_monitor_manager: () => ({get_monitor_for_connector: c => SCREENS.findIndex(s => s.connector === c)})},
    display: {
        get_n_monitors: () => SCREENS.length,
        get_monitor_geometry: i => { geometryReads++; return SCREENS[i]; },
        get_monitor_scale: i => SCREENS[i].scale,
        focus_window: null,
    },
    workspace_manager: {get_active_workspace: () => ({index: 0})},
    window_manager: {connect_after() { return 1; }, disconnect() {}},
    compositor: {get_laters: () => ({add() {}})},
    window_actors: [],
});

// What mutter does to a window, and what it refuses: a minimised window is not in the stack, so
// moving or resizing it fails `meta_window_set_stack_position_no_sync`.
const violations = [];
const window = (o = {}) => Object.assign({
    title: '', minimized: false, monitor: 0, pid: 4242, workspace: {index: 0},
    rect: {x: 0, y: 360, width: 1350, height: 2400},
    _h: new Map(), _n: 1,
    connect(s, f) { const id = this._n++; this._h.set(id, [s, f]); return id; },
    disconnect(id) { this._h.delete(id); },
    emit(s, ...a) { for (const [sig, f] of [...this._h.values()]) if (sig === s) f(...a); },
    get_monitor() { return this.monitor; },
    // Mutter emits `position-changed` as soon as the window has moved, inside the call.
    move_to_monitor(m) { this.touch('move_to_monitor'); this.monitor = m; this.emit('position-changed'); },
    get_frame_rect() { return this.rect; },
    move_resize_frame(_user, x, y, width, height) { this.touch('move_resize_frame'); this.rect = {x, y, width, height}; },
    minimize() { this.touch('minimize'); this.minimized = true; this.emit('notify::minimized'); },
    unminimize() { this.minimized = false; },
    get_pid() { return this.pid; },
    is_maximized() { return false; },
    is_fullscreen() { return false; },
    located_on_workspace() { return true; },
    get_window_type() { return Meta.WindowType.NORMAL; },
    get_wm_class() { return ''; },
    get_gtk_application_id() { return ''; },
    get_sandboxed_app_id() { return ''; },
    touch(what) { if (this.minimized && what !== 'minimize') violations.push(`${what} on a minimised window`); },
}, o);
const add = win => {
    const actor = Object.assign(new Actor(), {meta_window: win});
    global.window_actors.push(actor);
    return actor;
};

// The window appeared on the first screen, at the size winit gave it; it belongs to the second.
const win = window({title: '@wallora@HDMI-1', monitor: 0});
add(win);
const ext = new Extension();
ext.enable();

assert.ok(win.minimized, 'the window is minimised');
assert.equal(win.monitor, 1, 'on its own screen');
assert.deepEqual(win.rect, {x: 2048, y: 0, width: 1080, height: 1920}, 'at its screen\'s geometry');
assert.equal(geometryReads, 1, `placing asks the shell for the screen once, never inside itself: ${geometryReads}`);
assert.deepEqual(violations, [], `mutter is never asked to move or resize a minimised window: ${JSON.stringify(violations)}`);

// Mutter emits `position-changed` again for anything that moves a window: a minimised window
// whose screen has not changed is left alone.
win.emit('position-changed');
assert.deepEqual(violations, [], `a minimised window is not touched again: ${JSON.stringify(violations)}`);

// A screen that changed is followed, minimised or not: the copy must fill it.
SCREENS[1] = {...SCREENS[1], width: 1200, height: 2000};
win.emit('position-changed');
assert.deepEqual(win.rect, {x: 2048, y: 0, width: 1200, height: 2000}, 'a screen that changed is followed');
assert.ok(win.minimized, 'and the window stays minimised');

// A window on a screen the shell cannot name: it cannot be placed, and must not stay in front.
const unknown = window({title: '@wallora@UNKNOWN-1', monitor: 0});
add(unknown);
ext._manage(unknown);
assert.ok(unknown.minimized, 'a window the shell cannot place is minimised all the same');

// A window that comes back up is put back down at once.
win.unminimize();
win.emit('notify::minimized');
assert.ok(win.minimized, 'a window that comes back up is minimised again');

// And again by the timer, for anything that raised a window without telling the extension.
win.unminimize();
GLib.runDue();
assert.ok(win.minimized, 'the timer puts a window that came back up down again');

assert.deepEqual(errors, [], `nothing was reported: ${JSON.stringify(errors)}`);
ext.disable();
assert.deepEqual(GLib.timersAlive(), [], 'every source removed');
console.log('Placing and minimising a Wallora window: all assertions passed');