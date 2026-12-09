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
