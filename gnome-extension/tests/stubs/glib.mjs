// GLib with a manual clock: `runDue()` fires the timeouts in order.
const timers = new Map(); let next = 1;
export const PRIORITY_DEFAULT = 0, SOURCE_CONTINUE = true, SOURCE_REMOVE = false;
export function timeout_add(_prio, ms, fn) { const id = next++; timers.set(id, {ms, fn}); return id; }
export function source_remove(id) { if (!timers.delete(id)) throw new Error(`source_remove(${id}): no such source`); }
export function timersAlive() { return [...timers.values()].map(t => t.ms); }
// Fires every live timeout once; one that returns SOURCE_CONTINUE stays, as with GLib.
export function runDue() {
    let n = 0;
    for (const [id, t] of [...timers]) {
        timers.delete(id);
        if (t.fn() === true)
            timers.set(id, t);
        n++;
    }
    return n;
}
export class Variant { constructor(sig, value) { this.sig = sig; this.value = value; } }
export default {PRIORITY_DEFAULT, SOURCE_CONTINUE, SOURCE_REMOVE, timeout_add, source_remove, Variant};
