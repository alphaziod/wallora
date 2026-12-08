// Wallora — loads the real GNOME extension in Node, against stand-ins for GNOME Shell.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The extension's `gi://` and `resource:///org/gnome/shell/…` imports are resolved to stubs/
// (each stub says what it stands for), so a test drives the extension's own logic — which
// signals it sends, what it reports, what it leaves running — without a shell. It proves that
// logic only, not the GNOME APIs themselves: those were read from the shell's own introspection
// data, and the real session is the final judge.
//
//   const {Extension, Clutter, GLib, Gio, Meta, Shell, Main, Actor, byName} = await loadExtension();
//
// Node 22.15 or later. Not part of tools/check-all.sh: it needs Node, which building Wallora
// does not.

import {registerHooks} from 'node:module';

const here = new URL('.', import.meta.url).href;
// What each shell module stub provides (the hook that builds them must stay synchronous).
const UI = {
    'background.js': ['BackgroundManager'],
    'main.js': ['overview', 'layoutManager', 'overviewBackgrounds'],
    'workspace.js': ['Workspace'],
    'workspaceThumbnail.js': ['WorkspaceThumbnail'],
};

export async function loadExtension() {
    registerHooks({
        resolve(spec, _ctx, next) {
            if (spec.startsWith('gi://'))
                return {url: `${here}stubs/${spec.slice(5).toLowerCase()}.mjs`, shortCircuit: true};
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
    // Namespaces: GLib's helpers `timersAlive`/`runDue` are the harness's clock, Gio's
    // `state()`/`taken()` read what the stub received.
    const GLib = await import('gi://GLib');
    const Gio = await import('gi://Gio');
    const Meta = (await import('gi://Meta')).default;
    const Shell = (await import('gi://Shell')).default;
    const Extension = (await import(`${here}../wallora@wallora.github.io/extension.js`)).default;
    return {Extension, Clutter, GLib, Gio, Meta, Shell, Main: byName['main.js'], Actor: Clutter.Actor, byName};
}
