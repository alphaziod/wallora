// Minimal stand-in for Clutter: actors as plain objects with GNOME-style signal handlers.
export class Actor {
    constructor(o = {}) {
        Object.assign(this, {reactive: false, x_expand: false, y_expand: false, monitor: 0}, o);
        this._h = new Map(); this._next = 1; this.children = []; this.parent = null;
    }
    connect(sig, fn) { const id = this._next++; if (!this._h.has(sig)) this._h.set(sig, new Map()); this._h.get(sig).set(id, fn); return id; }
    connect_after(sig, fn) { return this.connect(sig, fn); }
    disconnect(id) { for (const m of this._h.values()) m.delete(id); }
    emit(sig, ...args) { for (const fn of [...(this._h.get(sig)?.values() ?? [])]) fn(this, ...args); }
    add_child(c) { c.parent = this; this.children.push(c); }
    set_size(w, h) { this._size = [w, h]; }
    set_position(x, y) { this._position = [x, y]; }
    // As in Clutter: unsetting the fixed position lets the layout place the actor again.
    set fixed_position_set(on) { if (!on) this._position = null; }
    get_parent() { return this.parent; }
    // GNOME drops a destroyed window actor from the window list, but only once it is gone: it
    // is still listed while its handlers run, which is what the extension's `gone` argument
    // is for.
    destroy() {
        this.emit('destroy');
        // A destroyed actor leaves its parent, as in Clutter.
        if (this.parent) {
            this.parent.children = this.parent.children.filter(c => c !== this);
            this.parent = null;
        }
        const actors = globalThis.global?.window_actors;
        const i = actors ? actors.indexOf(this) : -1;
        if (i >= 0)
            actors.splice(i, 1);
    }
}
export class BinLayout {}
export class FixedLayout {}
export const ActorAlign = {FILL: 0, START: 1};
export class Clone extends Actor {}
export const EventType = {BUTTON_PRESS: 4, BUTTON_RELEASE: 7};
export const BUTTON_PRIMARY = 1, BUTTON_SECONDARY = 3;
export const EVENT_PROPAGATE = false, EVENT_STOP = true;
export default {Actor, ActorAlign, BinLayout, FixedLayout, Clone, EventType, BUTTON_PRIMARY, BUTTON_SECONDARY, EVENT_PROPAGATE, EVENT_STOP};
