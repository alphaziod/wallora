// Wallora — a probe for the wallpaper change, off unless `~/.cache/wallora/swap-probe` exists.
//
// It logs, with a millisecond clock, what the extension does while a wallpaper changes (a new
// window, the copies following it, the old copy going, GNOME rebuilding its backgrounds) and
// what the screen shows meanwhile: a few pixels of every screen, read from the stage every
// 40 ms for 4 s. The two together say which picture shows when, and what put it there.
// Temporary: it goes once the change is understood.

import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

const BURST_MS = 4000;
const EVERY_MS = 40;

let started = 0;
let burstId = 0;
let shooter = null;
let busy = false;

function enabled() {
    const home = GLib.get_home_dir?.();
    return Boolean(home) && GLib.file_test?.(`${home}/.cache/wallora/swap-probe`, GLib.FileTest.EXISTS);
}

function now() {
    return Math.round(GLib.get_monotonic_time() / 1000);
}

// One line of the probe, when it is on.
export function probeEvent(text) {
    if (!enabled())
        return;
    console.log(`Wallora probe ${now()} ${text}`);
}

function hex(c) {
    if (!c)
        return '?';
    if (typeof c.to_string === 'function')
        return c.to_string().slice(0, 7);
    const b = v => Math.round(v > 1 ? v : v * 255).toString(16).padStart(2, '0');
    return `#${b(c.red)}${b(c.green)}${b(c.blue)}`;
}

// The pixels read on every screen: the middle and two points on its diagonal.
function points(monitors) {
    const out = [];
    for (const m of monitors) {
        for (const [fx, fy] of [[0.5, 0.5], [0.25, 0.3], [0.75, 0.7]])
            out.push([Math.round(m.x + m.width * fx), Math.round(m.y + m.height * fy)]);
    }
    return out;
}

async function sample(monitors) {
    if (busy)
        return;
    busy = true;
    try {
        shooter ??= new Shell.Screenshot();
        const colours = [];
        for (const [x, y] of points(monitors)) {
            const [c] = await shooter.pick_color(x, y);
            colours.push(hex(c));
        }
        console.log(`Wallora probe ${now()} screen ${colours.join(' ')}`);
    } catch (e) {
        console.log(`Wallora probe ${now()} screen unreadable: ${e}`);
    } finally {
        busy = false;
    }
}

// A new Wallora window: the screen is read for the next 4 s (a burst already running goes on).
export function probeBurst(monitors) {
    if (!enabled() || burstId)
        return;
    started = now();
    console.log(`Wallora probe ${started} burst start`);
    burstId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, EVERY_MS, () => {
        sample(monitors);
        if (now() - started < BURST_MS)
            return GLib.SOURCE_CONTINUE;
        burstId = 0;
        console.log(`Wallora probe ${now()} burst end`);
        return GLib.SOURCE_REMOVE;
    });
}

export function probeStop() {
    if (burstId)
        GLib.source_remove(burstId);
    burstId = 0;
    shooter = null;
}
