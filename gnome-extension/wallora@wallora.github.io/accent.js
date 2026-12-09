// Wallora — the wallpaper's own colour in GNOME Shell's interface.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// GNOME knows nine accent colours only. Wallpaper Engine colours the desktop with the
// wallpaper's exact « theme colour »: to do the same, the shell's own stylesheet is read, every
// rule that uses the accent (`-st-accent-color`, `-st-accent-fg-color`) is kept with only those
// declarations, the accent is written in as the exact colour, and that sheet is loaded on top of
// the theme. St does the shading itself (st-mix, st-lighten, st-transparentize take any colour).

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

// The rules of `css` that use the accent, with `color` and `fg` in its place. Comments are
// dropped first: a brace inside one must not cut a rule.
export function accentRules(css, color, fg) {
    const plain = css.replace(/\/\*[\s\S]*?\*\//g, '');
    const out = [];
    for (const m of plain.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
        // A statement before the selector (`@import …;`) is not part of it.
        const selector = m[1].split(';').pop().trim();
        // At-rules (@font-face…) carry no accent to repaint.
        if (!selector || selector.startsWith('@'))
            continue;
        const kept = m[2].split(';')
            .map(d => d.trim())
            .filter(d => d.includes('-st-accent-'))
            .map(d => d.replaceAll('-st-accent-fg-color', fg).replaceAll('-st-accent-color', color));
        if (kept.length)
            out.push(`${selector} { ${kept.join('; ')}; }`);
    }
    return out.join('\n');
}

// A colour as St reads it: `#rrggbb`, nothing else (the value comes from another program).
export function cssColor(text) {
    return /^#[0-9a-fA-F]{6}$/.test(text ?? '') ? text.toLowerCase() : null;
}

// The text colour on the accent: black on a light one, white on a dark one.
export function fgFor(color) {
    const c = [1, 3, 5].map(i => parseInt(color.slice(i, i + 2), 16) / 255)
        .map(v => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    const luminance = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    return luminance > 0.4 ? '#000000' : '#ffffff';
}

// The sheet on top of the shell's theme, made again when the theme changes (dark/light).
export class AccentPainter {
    constructor() {
        this._color = null;
        this._file = null;
        this._theme = null;
        this._source = null;
        this._context = St.ThemeContext.get_for_stage(global.stage);
        this._changedId = this._context.connect('changed', () => this._follow());
    }

    // `color`: `#rrggbb`, or '' to give the shell its own accent back.
    set(color) {
        this._color = cssColor(color);
        this._paint();
    }

    _follow() {
        // The sheet is loaded again only when the theme itself changed: loading it changes the
        // context too, and must not loop.
        const theme = this._context.get_theme();
        if (theme !== this._theme || theme?.application_stylesheet?.get_uri() !== this._source)
            this._paint();
    }

    _unload() {
        if (this._file && this._theme)
            this._theme.unload_stylesheet(this._file);
        this._theme = null;
        this._source = null;
    }

    _paint() {
        this._unload();
        if (!this._color)
            return;
        const theme = this._context.get_theme();
        const source = theme?.application_stylesheet;
        if (!source)
            return;
        const [, bytes] = source.load_contents(null);
        const rules = accentRules(new TextDecoder().decode(bytes), this._color, fgFor(this._color));
        // A new file name each time: St keeps the sheets it loaded by file.
        const dir = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'wallora']);
        GLib.mkdir_with_parents(dir, 0o700);
        const path = GLib.build_filenamev([dir, `accent-${Date.now()}.css`]);
        GLib.file_set_contents(path, rules);
        const old = this._file;
        this._file = Gio.File.new_for_path(path);
        try {
            old?.delete(null);
        } catch {
            // Already gone: nothing to clean.
        }
        this._theme = theme;
        this._source = source.get_uri();
        theme.load_stylesheet(this._file);
    }

    destroy() {
        if (this._changedId)
            this._context.disconnect(this._changedId);
        this._changedId = 0;
        this._unload();
        try {
            this._file?.delete(null);
        } catch {
            // Already gone.
        }
        this._file = null;
    }
}
