// Wallora — the shell's accent rules, rewritten with the wallpaper's exact colour.
// SPDX-License-Identifier: GPL-3.0-or-later
//
//   node gnome-extension/tests/accent.test.mjs [path/to/gnome-shell-dark.css]
//
// With a real stylesheet of the shell, it also checks that every accent use in it is kept.

import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {loadExtension} from './harness.mjs';

await loadExtension();
const {accentRules, cssColor, fgFor} = await import('../wallora@wallora.github.io/accent.js');

const css = `/* a { -st-accent-color } */
.toggle:checked { background-color: -st-accent-color; color: -st-accent-fg-color; border-radius: 9px; }
.plain { color: red; }
@import url("other.css");
.slider, .bar:hover { box-shadow: inset 0 0 0 2px st-transparentize(-st-accent-color, 0.5) !important; }
`;
const out = accentRules(css, '#221835', '#ffffff');
assert.equal(out, [
    '.toggle:checked { background-color: #221835; color: #ffffff; }',
    '.slider, .bar:hover { box-shadow: inset 0 0 0 2px st-transparentize(#221835, 0.5) !important; }',
].join('\n'), 'only the accent declarations, with the exact colour, selectors and !important kept');
assert.ok(!out.includes('red') && !out.includes('radius') && !out.includes('@import'), 'nothing else is repainted');

assert.equal(cssColor('#A0B1C2'), '#a0b1c2');
for (const bad of ['', 'red', '#abc', '#12345g', '#123456; } * { color: red', null])
    assert.equal(cssColor(bad), null, `refused: ${bad}`);
assert.equal(fgFor('#221835'), '#ffffff', 'white text on a dark accent');
assert.equal(fgFor('#f6d32d'), '#000000', 'black text on a light accent');

// The painter, against a shell whose theme is GNOME's own sheet only (no user theme: its
// `application_stylesheet` is null — the case a first version missed, so nothing was painted).
{
    const {mkdtempSync, readFileSync: read, existsSync, writeFileSync, mkdirSync, rmSync} = await import('node:fs');
    const {tmpdir} = await import('node:os');
    const {join} = await import('node:path');
    const runtime = mkdtempSync(join(tmpdir(), 'wallora-accent-'));
    const GLib = (await import('gi://GLib')).default;
    const Gio = (await import('gi://Gio')).default;
    const St = (await import('gi://St')).default;
    Object.assign(GLib, {
        get_user_runtime_dir: () => runtime,
        build_filenamev: parts => join(...parts),
        mkdir_with_parents: d => mkdirSync(d, {recursive: true}),
        file_set_contents: (path, text) => writeFileSync(path, text),
    });
    const fileFor = (path, text = null) => ({
        path, get_uri: () => `file://${path}`,
        load_contents: () => [true, new TextEncoder().encode(text ?? read(path, 'utf8')), null],
        delete() { rmSync(path); },
    });
    Gio.File = {new_for_path: path => fileFor(path)};
    globalThis.log = () => {};
    const makeTheme = sheet => ({
        default_stylesheet: fileFor('/gnome-shell-dark.css', sheet), application_stylesheet: null,
        loaded: [],
        load_stylesheet(f) { this.loaded.push(f); return true; },
        unload_stylesheet(f) { this.loaded = this.loaded.filter(x => x.path !== f.path); },
    });
    let theme = makeTheme('.toggle:checked { background-color: -st-accent-color; }');
    const context = {handlers: [], get_theme: () => theme, connect(_s, f) { this.handlers.push(f); return 1; }, disconnect() {}};
    St.ThemeContext = {get_for_stage: () => context};
    globalThis.global = Object.assign(globalThis.global ?? {}, {stage: {}});
    const {AccentPainter} = await import('../wallora@wallora.github.io/accent.js');
    const painter = new AccentPainter();
    painter.set('#262644');
    assert.equal(theme.loaded.length, 1, 'a sheet is loaded on the theme');
    assert.equal(read(theme.loaded[0].path, 'utf8'), '.toggle:checked { background-color: #262644; }', 'read from GNOME\'s own sheet');
    // The context changes when the sheet is loaded: nothing is loaded again.
    context.handlers.forEach(f => f());
    assert.equal(theme.loaded.length, 1, 'no loop when the context changes for our own sheet');
    // Another colour replaces the sheet.
    painter.set('#e01b8a');
    assert.equal(theme.loaded.length, 1, 'one sheet, not two');
    assert.ok(read(theme.loaded[0].path, 'utf8').includes('#e01b8a'));
    // A new theme (dark/light) that took our sheet along: it is painted again, once.
    const before = theme.loaded[0];
    theme = Object.assign(makeTheme('.toggle:checked { background-color: -st-accent-color; color: white; }'), {loaded: [before]});
    context.handlers.forEach(f => f());
    assert.equal(theme.loaded.length, 1, 'the sheet carried over is replaced, not doubled');
    assert.ok(!existsSync(before.path), 'the old file is removed');
    // '' gives the shell its own accent back.
    painter.set('');
    assert.equal(theme.loaded.length, 0, 'nothing of Wallora left on the theme');
    painter.destroy();
    rmSync(runtime, {recursive: true, force: true});
}

const real = process.argv[2];
if (real) {
    const text = readFileSync(real, 'utf8');
    const uses = (text.replace(/\/\*[\s\S]*?\*\//g, '').match(/-st-accent-/g) ?? []).length;
    // Colours the shell's sheet does not use, so that each one counts a repainted use.
    const sheet = accentRules(text, '#0a0b0c', '#0d0e0f');
    assert.equal((sheet.match(/-st-accent-/g) ?? []).length, 0, 'no accent left unreplaced');
    const kept = (sheet.match(/#0a0b0c|#0d0e0f/g) ?? []).length;
    assert.equal(kept, uses, `every accent use of the shell's sheet is repainted (${kept} of ${uses})`);
    console.log(`real sheet: ${uses} accent uses repainted, ${sheet.split('\n').length} rules`);
}
console.log('accent rules: all assertions passed');
