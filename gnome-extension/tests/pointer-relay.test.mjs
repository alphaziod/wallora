// Wallora — pointer relay of the GNOME extension, without GNOME Shell.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Runs the real extension.js in Node with stand-ins for the GNOME APIs it calls (stubs/), and
// drives its pointer relay: the player's mouse parallax and click effects depend on it, and the
// shell keeps an extension loaded until the next login, so a logic error here costs a session
// to find. This proves the extension's logic only — which signals it sends, when, and what it
// leaves running — not the GNOME APIs themselves: those were read from the shell's own
// introspection data, and the real session is the final judge.
//
//   node gnome-extension/tests/pointer-relay.test.mjs      (Node 22.15 or later)
//
// Not part of tools/check-all.sh: it needs Node, which building Wallora does not.

import assert from 'node:assert/strict';
import {registerHooks} from 'node:module';
const here = new URL('.', import.meta.url).href;
// What each shell module stub provides (the hook that builds them must stay synchronous).
const UI = {'background.js': ['BackgroundManager'], 'main.js': ['overview', 'layoutManager', 'overviewBackgrounds'], 'workspace.js': ['Workspace'], 'workspaceThumbnail.js': ['WorkspaceThumbnail']};
registerHooks({
    resolve(spec, _ctx, next) {
        if (spec.startsWith('gi://')) return {url: `${here}stubs/${spec.slice(5).toLowerCase()}.mjs`, shortCircuit: true};
        if (spec.startsWith('resource:///org/gnome/shell/')) {
            const file = spec.split('/').pop();
            return {url: `${here}stubs/${file === 'extension.js' ? 'extension.mjs' : 'shell-ui.mjs'}?for=${file}`, shortCircuit: true};
        }
        return next(spec);
    },
    load(url, ctx, next) {
        if (url.includes('shell-ui.mjs')) {
            const file = new URL(url).searchParams.get('for');
            const names = UI[file];
            if (!names)
                return next(url, ctx);
            return {format: 'module', shortCircuit: true,
                source: `import {byName} from ${JSON.stringify(`${here}stubs/shell-ui.mjs`)};\nconst m = byName[${JSON.stringify(file)}];\n${names.map(n => `export const ${n} = m.${n};`).join('\n')}\n`};
        }
        return next(url, ctx);
    },
});
const byName = (await import(`${here}stubs/shell-ui.mjs`)).byName;
const Clutter = (await import('gi://Clutter')).default;
const GLib = await import('gi://GLib');   // namespace: the helpers `timersAlive`/`runDue` are the harness's clock
const Gio = await import('gi://Gio');   // namespace: state()/taken() read what the stub received
const {Actor} = Clutter;

// The shell around the extension.
const laters = [];
const stageHandlers = new Map(); let stageNext = 1;
const fakeWindow = title => ({title, minimized: false, _h: new Map(), _n: 1, connect(s, f) { const id = this._n++; this._h.set(id, [s, f]); return id; },
    disconnect(id) { this._h.delete(id); }, emit(s, ...a) { for (const [sig, f] of [...this._h.values()]) if (sig === s) f(...a); },
    get_monitor: () => 0, move_to_monitor() {}, get_frame_rect: () => ({x: 0, y: 0, width: 2560, height: 1440}), move_resize_frame() {}, minimize() { this.minimized = true; }, unminimize() { this.minimized = false; }, get_pid: () => 4242});
const win = fakeWindow('@wallora@DP-1');
globalThis.global = {
    stage: {connect(s, f) { const id = stageNext++; stageHandlers.set(id, [s, f]); return id; }, disconnect(id) { if (!stageHandlers.delete(id)) throw new Error('stage.disconnect: no such id'); }},
    pointer: [100, 200], get_pointer() { return this.pointer; },
    backend: {get_monitor_manager: () => ({get_monitor_for_connector: c => c === 'DP-1' ? 0 : -1})},
    display: {get_monitor_geometry: () => ({x: 0, y: 0, width: 2048, height: 1152}), get_n_monitors: () => 1, get_monitor_scale: () => 1.25, focus_window: null},
    workspace_manager: {get_active_workspace: () => ({})},
    window_manager: {connect_after() { return 1; }, disconnect() {}},
    compositor: {get_laters: () => ({add: (_t, fn) => laters.push(fn)})},
    window_actors: [],
};
// Button events as the shell delivers them: the stage's capture phase, then the target.
const button = (type, b) => ({type: () => type, get_button: () => b});
const stageCapture = e => { let r = false; for (const [s, f] of [...stageHandlers.values()]) if (s === 'captured-event') r = f(global.stage, e) || r; return r; };
const pressOn = (target, b = Clutter.BUTTON_PRIMARY) => { const e = button(Clutter.EventType.BUTTON_PRESS, b); stageCapture(e); target.emit('button-press-event', e); };
const releaseOn = (target, b = Clutter.BUTTON_PRIMARY) => { const e = button(Clutter.EventType.BUTTON_RELEASE, b); stageCapture(e); target.emit('button-release-event', e); };

const Main = byName['main.js'];
// GNOME has drawn its backgrounds since `enable` asked for a reload.
const drawn = () => laters.splice(0).forEach(fn => fn());
// What the extension reports when its relay fails: it must never be anything.
const relayErrors = [];
globalThis.logError = (e, why) => relayErrors.push(`${why}: ${e}`);

const Extension = (await import(new URL('../wallora@wallora.github.io/extension.js', import.meta.url).href)).default;
const ext = new Extension();
ext.enable();
const tick = () => GLib.runDue();
assert.equal(GLib.timersAlive().filter(ms => ms === 16).length, 0, 'no Wallora window yet: nothing polls the pointer');
assert.equal(stageHandlers.size, 0, 'no Wallora window yet: no event hook');
assert.ok(Gio.state().xml.includes('name="Pointer"'), 'the D-Bus interface declares the signal');
assert.equal(JSON.parse(ext.GetState()).pointer, true, 'GetState tells the player this version reports the pointer');

// Wallora's window appears: the extension places it, minimises it, and starts the relay.
global.window_actors.push(Object.assign(new Actor(), {meta_window: win}));
ext._manage(win);
assert.ok(win.minimized, 'the window is minimised');
assert.deepEqual(GLib.timersAlive().filter(ms => ms === 16).length, 1, 'one 16 ms tick while a Wallora window exists');
assert.equal(stageHandlers.size, 1, 'one stage hook');
tick(); tick();
let sent = Gio.taken().map(s => s.json);
assert.deepEqual(sent.map(p => Object.keys(p).sort()).every(k => k.join() === 'left,right,x,y'), true, 'signal shape');
assert.deepEqual(sent.filter(p => p.x === 100).length, 2, 'the position is sent at once, and again after the window appeared');
assert.ok(sent.every(p => p.left === false && p.right === false));

// A move is reported on the next tick; an unmoving pointer costs no signal.
global.pointer = [300, 400];
tick();
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 300, y: 400, left: false, right: false}]);
tick(); assert.equal(Gio.taken().length, 0, 'nothing moved, nothing sent');

// The desktop copy takes presses: it is reactive, the overview's copies are not.
drawn();
Main.overviewBackgrounds(2);
const copies = [...ext._copies];
assert.equal(copies.length, 3, 'one copy per background GNOME made (1 desktop, 2 overview)');
const desktop = copies.find(c => c._widget.reactive), overviewCopy = copies.find(c => !c._widget.reactive);
assert.ok(desktop && overviewCopy, `copies: ${copies.length}, reactive: ${copies.filter(c => c._widget.reactive).length}`);
pressOn(desktop._widget);
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 300, y: 400, left: true, right: false}], 'a press on the wallpaper is sent at once');
releaseOn(desktop._widget);
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 300, y: 400, left: false, right: false}], 'its release clears it');
// A press elsewhere (a window, the panel): only the stage sees it — never a wallpaper click.
stageCapture(button(Clutter.EventType.BUTTON_PRESS, Clutter.BUTTON_PRIMARY));
assert.equal(Gio.taken().length, 0, 'a press that never reaches a copy is not a wallpaper click');
// Press on the wallpaper, released elsewhere: cleared by the release.
pressOn(desktop._widget); Gio.taken();
global.pointer = [900, 100]; releaseOn(new Actor());
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 900, y: 100, left: false, right: false}], 'a release anywhere clears the button');
// The right button, and a drag that moves the pointer while pressed.
pressOn(desktop._widget, Clutter.BUTTON_SECONDARY);
global.pointer = [950, 100]; tick();
const drag = Gio.taken().map(s => s.json);
assert.deepEqual(drag[0], {x: 900, y: 100, left: false, right: true}, 'the right press is sent at once, where it is');
assert.deepEqual(drag[1], {x: 950, y: 100, left: false, right: true}, 'the position keeps flowing while the button is held');
releaseOn(desktop._widget, Clutter.BUTTON_SECONDARY); assert.equal(Gio.taken()[0].json.right, false);
// In the overview, a press on a copy is not a wallpaper click.
Main.overview.visible = true; desktop._widget.emit('button-press-event', button(Clutter.EventType.BUTTON_PRESS, Clutter.BUTTON_PRIMARY));
assert.equal(Gio.taken().length, 0, 'no wallpaper click in the overview');
Main.overview.visible = false;
// Back on the desktop, the same press is a wallpaper click; the hooks never stop an event:
// the stage's capture says propagate, and the press still reaches the copy after it.
assert.equal(stageCapture(button(Clutter.EventType.BUTTON_PRESS, Clutter.BUTTON_PRIMARY)), false, 'the stage hook propagates');
assert.deepEqual(Gio.taken(), [], 'the capture alone is no wallpaper click');
pressOn(desktop._widget);
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 950, y: 100, left: true, right: false}], 'a press on the wallpaper outside the overview');
releaseOn(desktop._widget);
assert.deepEqual(Gio.taken().map(s => s.json), [{x: 950, y: 100, left: false, right: false}], 'released');

// The last Wallora window goes: the relay stops, the hook is gone.
win.emit('unmanaged');
assert.equal(stageHandlers.size, 0, 'no hook without a Wallora window');
global.pointer = [1, 1];
tick();
assert.equal(Gio.taken().length, 0, 'no signal without a Wallora window');
assert.equal(GLib.timersAlive().filter(ms => ms === 16).length, 0);
// It comes back with the next window, and re-sends the position.
const win2 = fakeWindow('@wallora@DP-1'); global.window_actors.push(Object.assign(new Actor(), {meta_window: win2})); ext._manage(win2);
tick();
tick();
tick(); tick(); assert.deepEqual(Gio.taken().map(s => s.json), [{x: 1, y: 1, left: false, right: false}, {x: 1, y: 1, left: false, right: false}], 'the new window gets the pointer, at once and again');
ext.disable();
assert.equal(stageHandlers.size, 0); assert.deepEqual(GLib.timersAlive(), [], 'every source removed');
assert.equal(ext._pointer, null);
assert.deepEqual(relayErrors, [], 'the relay never reported a failure');

// A relay that fails (a shell without something it calls) says so once, stops, and leaves the
// extension's own work alone: the window is still placed, and the copies still made.
const ext2 = new Extension();
global.get_pointer = () => {
    throw new Error('no pointer here');
};
ext2.enable();
const win3 = fakeWindow('@wallora@DP-1');
global.window_actors.push(Object.assign(new Actor(), {meta_window: win3}));
ext2._manage(win3);
assert.ok(win3.minimized, 'the window is placed although the relay fails');
tick(); tick();
assert.equal(GLib.timersAlive().filter(ms => ms === 16).length, 0, 'the ticks stop after a failure');
assert.equal(relayErrors.length, 1, `one failure reported: ${JSON.stringify(relayErrors)}`);
assert.match(relayErrors[0], /no pointer here/);
Main.overviewBackgrounds(1);
assert.ok([...ext2._copies].length >= 1, 'a background GNOME makes still gets its copy');
ext2.disable();
console.log('pointer relay logic: all assertions passed');
