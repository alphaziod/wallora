// Wallora — a probe for the wallpaper change, off unless `~/.cache/wallora/swap-probe` exists.
//
// It logs, with a millisecond clock, what the extension does while a wallpaper changes (a new
// window, the copies following it, the old copy going, GNOME rebuilding its backgrounds) and
// what the screen shows meanwhile: a few pixels of every screen, read from the stage every
// 40 ms for 6 s. The two together say which picture shows when, and what put it there.
// Temporary: it goes once the change is understood.

import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

const BURST_MS = 6000;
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

// The pixels read on every screen: up to four points of a grid that no window covers (a
// window's picture is not the wallpaper's), below the top bar. Taken once, when the burst starts.
function points(monitors) {
    const covering = [];
    for (const a of global.get_window_actors()) {
        const w = a.meta_window;
        if (!w || w.minimized || !a.visible)
            continue;
        covering.push(w.get_frame_rect());
    }
    const free = (x, y) => !covering.some(r => x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height);
    const out = [];
    const names = [];
    for (const [i, m] of monitors.entries()) {
        let found = 0;
        for (let gy = 1; gy <= 7 && found < 4; gy++) {
            for (let gx = 1; gx <= 7 && found < 4; gx++) {
                const x = Math.round(m.x + m.width * gx / 8);
                const y = Math.round(m.y + 60 + (m.height - 60) * gy / 8);
                if (free(x, y)) {
                    out.push([x, y]);
                    names.push(`m${i}:${x},${y}`);
                    found++;
                }
            }
        }
        if (!found)
            names.push(`m${i}:covered`);
    }
    console.log(`Wallora probe ${now()} points ${names.join(' ')}`);
    return out;
}

async function sample(at) {
    if (busy)
        return;
    busy = true;
    try {
        shooter ??= new Shell.Screenshot();
        const colours = [];
        for (const [x, y] of at) {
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

// A new Wallora window: the screen is read for the next 6 s.
export function probeBurst(monitors) {
    if (!enabled())
        return;
    if (burstId) {
        // Another window during a burst: the burst goes on for 6 s from now.
        started = now();
        console.log(`Wallora probe ${started} burst extended`);
        return;
    }
    started = now();
    console.log(`Wallora probe ${started} burst start`);
    const at = points(monitors);
    burstId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, EVERY_MS, () => {
        sample(at);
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
