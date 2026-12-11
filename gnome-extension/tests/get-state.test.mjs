// Wallora — what the GNOME extension reports (GetState) and what its live copies show, without
// GNOME Shell.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Runs the real extension.js in Node against stand-ins for the GNOME APIs it calls (harness.mjs,
// stubs/), and drives the two things Wallora's player reads from the shell: the screens and
// windows org.wallora.Shell.GetState answers with — how the player knows to pause under a
// maximized or fullscreen window — and the live copies of the wallpaper, whose source window
// GetState reports. The shell keeps a loaded extension until the next login, so a mistake here
// costs a session to find. This proves the extension's logic only — what it reports and what
// its copies follow — not the GNOME APIs themselves: those were read from the shell's own
// introspection data, and the real session is the final judge.
//
//   node gnome-extension/tests/get-state.test.mjs      (Node 22.15 or later)
//
// Not part of tools/check-all.sh: it needs Node, which building Wallora does not.

import assert from 'node:assert/strict';
import {loadExtension} from './harness.mjs';

const {Extension, GLib, Gio, Meta, Shell, Main, Actor, byName} = await loadExtension();
const {BackgroundManager} = byName['background.js'];
// What the extension reports when something fails inside a shell handler: nothing but the
// two cases the end of this file sets up.
const errors = [];
globalThis.logError = (e, why) => errors.push(`${why}: ${e}`);

// The shell around the extension: two screens, one active workspace, and whatever window actors
// the test puts in `window_actors` — bottom of the stack first, as the shell lists them.
const ACTIVE = {index: 0, get_work_area_for_monitor: i => SCREENS[i]}, OTHER = {index: 1};
const SCREENS = [
    {connector: 'DP-1', x: 0, y: 0, width: 2048, height: 1152, scale: 1.25},
    {connector: 'HDMI-1', x: 2048, y: 0, width: 1080, height: 1920, scale: 1},
];
const laters = [];
globalThis.global = Object.assign(new Shell.Global(), {
    stage: {connect() { return 1; }, disconnect() {}},
    pointer: [0, 0], get_pointer() { return this.pointer; },
    backend: {get_monitor_manager: () => ({get_monitor_for_connector: c => SCREENS.findIndex(s => s.connector === c)})},
    display: {
        get_n_monitors: () => SCREENS.length,
        get_monitor_geometry: i => SCREENS[i],
        get_monitor_scale: i => SCREENS[i].scale,
        focus_window: null,
    },
    workspace_manager: {get_active_workspace: () => ACTIVE},
    window_manager: {connect_after() { return 1; }, disconnect() {}},
    compositor: {get_laters: () => ({add: (_t, fn) => laters.push(fn)})},
    window_actors: [],
});

// A window as the extension reads it; `legacy` windows drop the accessors a newer shell added.
// Each one gets the next stable sequence, as mutter numbers the windows it makes.
let made = 0;
const fakeWindow = (o = {}) => Object.assign({
    sequence: ++made,
    get_stable_sequence() { return this.sequence; },
    title: '', minimized: false, monitor: 0, maximized: false, fullscreen: false, pid: 0,
    wmclass: '', app: null, sandboxed: null, type: Meta.WindowType.NORMAL, workspace: ACTIVE,
    _h: new Map(), _n: 1,
    connect(s, f) { const id = this._n++; this._h.set(id, [s, f]); return id; },
    disconnect(id) { this._h.delete(id); },
    emit(s, ...a) { for (const [sig, f] of [...this._h.values()]) if (sig === s) f(...a); },
    get_monitor() { return this.monitor; },
    move_to_monitor(m) { this.monitor = m; },
    get_frame_rect() { return SCREENS[this.monitor]; },
    move_resize_frame() {},
    minimize() { this.minimized = true; },
    unminimize() { this.minimized = false; },
    get_pid() { return this.pid; },
    is_maximized() { return this.maximized; },
    is_fullscreen() { return this.fullscreen; },
    located_on_workspace(ws) { return this.workspace === ws; },
    get_window_type() { return this.type; },
    get_wm_class() { return this.wmclass; },
    get_gtk_application_id() { return this.app; },
    get_sandboxed_app_id() { return this.sandboxed; },
}, o);
const add = win => {
    const actor = Object.assign(new Actor(), {meta_window: win, visible: true, opacity: 255});
    global.window_actors.push(actor);
    return actor;
};

// The wallpaper is changing on the first screen: the old window is still there next to the new
// one. Then the windows that can cover a screen, and the ones that must never be reported.
const winOld = fakeWindow({title: '@wallora@DP-1', pid: 4242});
const winNew = fakeWindow({title: '@wallora@DP-1', pid: 4343});
const actorOld = add(winOld), actorNew = add(winNew);
// A Wallora window on a screen the shell cannot name: the extension cannot place it, so it
// stays up — and must still never be reported as a window that covers a screen.
const winUnknown = fakeWindow({title: '@wallora@UNKNOWN-1', pid: 6464});
add(winUnknown);
add(fakeWindow({title: 'Firefox', pid: 1111, wmclass: 'firefox', app: 'org.mozilla.firefox', maximized: true}));
add(fakeWindow({title: 'mpv', pid: 2222, wmclass: 'mpv', monitor: 1, fullscreen: true}));
const winFocus = fakeWindow({title: 'Code', pid: 3333, wmclass: 'code', app: 'com.visualstudio.code'});
add(winFocus);
add(fakeWindow({title: 'Hidden', pid: 4444, minimized: true}));
add(fakeWindow({title: 'Elsewhere', pid: 5555, workspace: OTHER}));
add(fakeWindow({title: 'Dialog', pid: 6666, type: Meta.WindowType.DIALOG}));
const winLegacy = fakeWindow({title: 'Legacy', pid: 7777, wmclass: null, fullscreen: true});
delete winLegacy.is_maximized;
delete winLegacy.is_fullscreen;
winLegacy.get_maximized = () => Meta.MaximizeFlags.BOTH;
add(winLegacy);
const winVertical = fakeWindow({title: 'Vertical', pid: 8888, wmclass: 'vert'});
delete winVertical.is_maximized;
winVertical.get_maximized = () => Meta.MaximizeFlags.VERTICAL;
add(winVertical);
add(fakeWindow({title: 'Flatpak', pid: 9999, wmclass: 'sand', sandboxed: 'org.example.App'}));
const winNoSandbox = fakeWindow({title: 'No sandbox', pid: 1212, wmclass: 'nosand'});
delete winNoSandbox.get_sandboxed_app_id;
add(winNoSandbox);
global.display.focus_window = winFocus;

// The extension starts with every window already there: it places and minimises Wallora's.
const ext = new Extension();
ext.enable();
assert.ok(winOld.minimized && winNew.minimized, 'the Wallora windows are minimised');
assert.ok(winUnknown.minimized, 'the one it cannot place is minimised all the same: one left up hides the desktop');
// Wallora's windows stay out of the shell's own list, while the extension keeps the unfiltered
// one its copies are made from.
assert.equal(global.get_window_actors().length, global.window_actors.length - 3, 'the shell lists no Wallora window');
assert.equal(ext._allActors().length, global.window_actors.length, 'the extension still sees every window actor');

// GNOME draws a background on each screen, and the overview draws its own (with a vignette).
new BackgroundManager({monitor: 0});
new BackgroundManager({monitor: 1});
new BackgroundManager({monitor: 0, vignette: true});
const copies = [...ext._copies];
assert.equal(copies.length, 3, 'one live copy per background');
assert.deepEqual(copies.map(c => c._widget.reactive), [true, true, false], 'the desktop copies take presses, the overview ones do not');

const state = () => JSON.parse(ext.GetState());
const MONITORS = [
    {index: 0, x: 0, y: 0, width: 2048, height: 1152, scale: 1.25},
    {index: 1, x: 2048, y: 0, width: 1080, height: 1920, scale: 1},
];
const WINDOWS = [
    {monitor: 0, maximized: true, fullscreen: false, focused: false, pid: 1111, wmclass: 'firefox', app: 'org.mozilla.firefox'},
    {monitor: 1, maximized: false, fullscreen: true, focused: false, pid: 2222, wmclass: 'mpv', app: ''},
    {monitor: 0, maximized: false, fullscreen: false, focused: true, pid: 3333, wmclass: 'code', app: 'com.visualstudio.code'},
    {monitor: 0, maximized: false, fullscreen: false, focused: false, pid: 6666, wmclass: '', app: ''},
    {monitor: 0, maximized: true, fullscreen: true, focused: false, pid: 7777, wmclass: '', app: ''},
    {monitor: 0, maximized: false, fullscreen: false, focused: false, pid: 8888, wmclass: 'vert', app: ''},
    {monitor: 0, maximized: false, fullscreen: false, focused: false, pid: 9999, wmclass: 'sand', app: 'org.example.App'},
    {monitor: 0, maximized: false, fullscreen: false, focused: false, pid: 1212, wmclass: 'nosand', app: ''},
];
const CLONES = [{monitor: 0, pid: 4343}, {monitor: 1, pid: 0}, {monitor: 0, pid: 4343}];
assert.deepEqual(state().monitors, MONITORS, 'every screen, with its geometry and scale');
assert.deepEqual(state().windows, WINDOWS, 'visible windows, including dialogs that can be on top');
{
    const top = add(fakeWindow({pid: 1234, maximized: true}));
    assert.equal(state().windows.at(-1).maximized, true);
    top.opacity = 128;
    assert.equal(state().windows.at(-1).maximized, false, 'a translucent actor leaves the wallpaper visible');
    top.opacity = 255;
    top.meta_window.get_frame_rect = () => ({...SCREENS[0], width: 1024});
    assert.equal(state().windows.at(-1).maximized, false, 'a stale flag during a resize does not pause');
    top.visible = false;
    assert.deepEqual(state().windows, WINDOWS);
    top.destroy();
    global.display.sort_windows_by_stacking = list => list.sort((a, b) => Number(a.pid === 6666) - Number(b.pid === 6666));
    assert.equal(state().windows.at(-1).pid, 6666, 'the top dialog wins over the actor list order');
    delete global.display.sort_windows_by_stacking;
}
assert.deepEqual(state().clones, CLONES, 'each copy shows the newest Wallora window of its screen; the screen without one waits');
assert.deepEqual(GLib.timersAlive().filter(ms => ms === 1000), [1000], 'the copy with no Wallora window on its screen looks again every second');
assert.deepEqual(Object.keys(state()).sort(), ['accent', 'clones', 'monitors', 'overview', 'pointer', 'relay', 'windows'], 'the shape the player reads');
assert.equal(state().relay, true, 'this version switches wallpapers without a gap');
assert.equal(state().pointer, true, 'this version reports the pointer');
assert.equal(state().overview, false, 'the overview is closed');
Main.overview.visible = true;
assert.equal(state().overview, true, 'the overview is open');
Main.overview.visible = false;

// The new wallpaper's window is closed while the old one is still there. A dying actor is still
// listed while it goes: the copies must move to the remaining window, never back to it.
winNew.emit('unmanaged');
actorNew.destroy();
assert.ok(!global.window_actors.includes(actorNew), 'a destroyed window actor leaves the shell list');
assert.deepEqual(state().clones, [{monitor: 0, pid: 4242}, {monitor: 1, pid: 0}, {monitor: 0, pid: 4242}], 'the copies moved to the remaining window');
assert.deepEqual(state().windows, WINDOWS, 'the windows that can cover a screen did not change');

// Wallora starts on the second screen: the copy that waited takes its window.
const winHdmi = fakeWindow({title: '@wallora@HDMI-1', pid: 5151, monitor: 1});
const actorHdmi = add(winHdmi);
ext._manage(winHdmi);
assert.ok(winHdmi.minimized, 'the new window is minimised');
GLib.runDue();
assert.deepEqual(state().clones, [{monitor: 0, pid: 4242}, {monitor: 1, pid: 5151}, {monitor: 0, pid: 4242}], 'the copy that waited took the new window');
assert.deepEqual(GLib.timersAlive().filter(ms => ms === 1000), [], 'no copy waits any more');

// The wallpaper changes on the first screen. The new window can sit anywhere in the stacking
// order (a minimised window does not keep its place): the copies show it as soon as it is
// managed, without waiting for the old one to close.
const winSwitch = fakeWindow({title: '@wallora@DP-1', pid: 4545});
const actorSwitch = Object.assign(new Actor(), {meta_window: winSwitch});
global.window_actors.unshift(actorSwitch);
ext._manage(winSwitch);
assert.deepEqual(state().clones, [{monitor: 0, pid: 4545}, {monitor: 1, pid: 5151}, {monitor: 0, pid: 4545}], 'the copies moved to the new window at once, wherever it is stacked');
// Until it has a picture the new window's copy is see-through: the old window's copy stays
// under it (drawn first), never GNOME's own picture, which is a still of the old wallpaper.
const firstCopy = [...ext._copies][0];
const sources = () => firstCopy._widget.children.map(c => c.source);
assert.deepEqual(sources(), [actorOld, actorSwitch], 'the old copy under, the new one on top');
// A background GNOME makes now (its picture changed) shows the new window too, not the old one.
new BackgroundManager({monitor: 0});
const late = [...ext._copies].at(-1);
assert.equal(late.sourceWindow.get_pid(), 4545, 'a background made during the change shows the newest window');
late.destroy();
// The old window closes: nothing moves.
winOld.emit('unmanaged');
actorOld.destroy();
assert.deepEqual(state().clones, [{monitor: 0, pid: 4545}, {monitor: 1, pid: 5151}, {monitor: 0, pid: 4545}], 'the old window closing changes nothing');
assert.deepEqual(sources(), [actorSwitch], 'the old copy went with its window');

// GNOME's picture changes (the still of the new wallpaper): GNOME makes a new background and
// fades the old one out over a second, which showed another picture than the wallpaper. While
// both show Wallora's window, the old background goes at once.
const desktop = new BackgroundManager({monitor: 0});
const oldBg = desktop.backgroundActor;
oldBg.connect('destroy', () => { oldBg.destroyed = true; });
desktop._updateBackgroundActor();
assert.notEqual(desktop.backgroundActor, oldBg, 'the new background is in place');
assert.equal(oldBg.destroyed, true, 'the old background is gone at once, without its fade');
assert.equal(desktop.backgroundActor._walloraCopy.sourceWindow.get_pid(), 4545, 'the new background shows the wallpaper');
desktop.fadeEnds();
// Without a Wallora window to show, GNOME's own fade is left alone.
const plain = new BackgroundManager({monitor: 7});
const plainOld = plain.backgroundActor;
plainOld.connect('destroy', () => { plainOld.destroyed = true; });
plain._updateBackgroundActor();
assert.notEqual(plainOld.destroyed, true, 'a background without Wallora fades out as GNOME does');
plain.fadeEnds();
assert.equal(plainOld.destroyed, true, 'and goes when its fade ends');

// The overview's workspace card: GNOME draws its background over the whole screen and shows
// only the work area (the screen without the top bar); the copy is cut the same way.
Main.layoutManager.monitors = [{x: 0, y: 0, width: 2048, height: 1152}];
Main.layoutManager.workAreas = [{x: 0, y: 32, width: 2048, height: 1120}];
const card = new BackgroundManager({monitor: 0, controlPosition: false, useContentSize: false});
const cardWidget = card.backgroundActor._walloraCopy._widget;
// The card a little flatter than the screen (as the overview can lay it out): the copy keeps
// the screen's proportions instead of filling the card.
Object.assign(cardWidget, {width: 1024, height: 560});
cardWidget.emit('notify::allocation');
assert.deepEqual(cardWidget._clip, [0, 16, 1024, 560], 'the card\'s copy shows the work area only, at the card\'s scale');
const cardCopy = card.backgroundActor._walloraCopy;
assert.equal(cardWidget.layout_manager?.constructor?.name, 'FixedLayout', 'placed exactly, not stretched by a layout');
assert.deepEqual([cardCopy._clone._position, cardCopy._clone._size], [[0, 0], [1024, 576]], 'the window at the screen\'s proportions: nothing flattened');
const plainBg = new BackgroundManager({monitor: 0});
Object.assign(plainBg.backgroundActor._walloraCopy._widget, {width: 1024, height: 576});
plainBg.backgroundActor._walloraCopy._widget.emit('notify::allocation');
assert.equal(plainBg.backgroundActor._walloraCopy._widget._clip, undefined, 'the desktop\'s copy is not cut');

// The shell animates a new window in, and the end of that effect shows its picture again: a
// window minimised in the middle of it was drawn over every other window. The effect is ended
// before the window is minimised, and a minimised window's picture shown again is hidden.
const winMapping = fakeWindow({title: '@wallora@HDMI-1', pid: 4646, monitor: 1});
const actorMapping = Object.assign(new Actor(), {meta_window: winMapping, visible: true, ended: 0});
actorMapping.remove_all_transitions = function () { this.ended++; };
actorMapping.hide = function () { this.visible = false; };
actorMapping.show = function () { this.visible = true; };
winMapping.get_compositor_private = () => actorMapping;
global.window_actors.unshift(actorMapping);
ext._manage(winMapping);
assert.equal(actorMapping.ended, 1, 'the map effect is ended before the window is minimised');
assert.ok(winMapping.minimized, 'the window is minimised');
assert.equal(actorMapping.visible, false, 'its picture is not drawn in front of the desktop');
actorMapping.show();
GLib.runDue();
assert.equal(actorMapping.visible, false, 'a picture shown again behind the extension\'s back is hidden again');
assert.ok(winMapping.minimized, 'and the window stays minimised');
winMapping.emit('unmanaged');
actorMapping.destroy();

assert.deepEqual(errors, [], 'nothing failed so far');

// A screen unplugged between two reads makes placing throw. The extension reports it and the
// shell's handler goes on: the window is still managed, and nothing reaches the shell.
const winUnplugged = fakeWindow({title: '@wallora@DP-1', pid: 7373});
add(winUnplugged);
const geometry = global.display.get_monitor_geometry;
global.display.get_monitor_geometry = () => { throw new Error('no such screen'); };
ext._manage(winUnplugged);
global.display.get_monitor_geometry = geometry;
// Keeping a window minimised runs in a shell signal handler too.
const winStuck = fakeWindow({title: '@wallora@DP-1', pid: 7474, minimize() { throw new Error('cannot minimise'); }});
add(winStuck);
ext._manage(winStuck);
winStuck.emit('notify::minimized');
assert.deepEqual(errors.map(e => e.replace('Wallora: ', '')), [
    'placing a window failed: Error: no such screen',
    'placing a window failed: Error: cannot minimise',
    'keeping a window minimised failed: Error: cannot minimise',
], `the failures are reported, none reaches the shell: ${JSON.stringify(errors)}`);

// disable(): every source is removed, every copy destroyed, and the windows it minimised are
// given back.
ext.disable();
assert.deepEqual(GLib.timersAlive(), [], 'every source removed');
assert.equal(ext._copies.size, 0, 'every copy destroyed');
assert.equal(Gio.state().exported, null, 'the D-Bus object is unexported');
assert.equal(winSwitch.minimized, false, 'the window it minimised is given back');
assert.equal(winHdmi.minimized, false, 'and the one it minimised last');
// A destroyed copy no longer follows its source: closing the window must not start it again.
actorSwitch.destroy();
actorHdmi.destroy();
assert.deepEqual(GLib.timersAlive(), [], 'a destroyed copy does not look for a window any more');
for (const c of copies)
    assert.equal(c._clone, null, 'no copy came back');
console.log('GetState and live copies: all assertions passed');
