// Run with node --test crates/wallora-desktop/tests/kwin.test.mjs
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const source = readFileSync(new URL('../src/wayland/kwin.js', import.meta.url), 'utf8');
test('KWin layer surfaces never pause an empty screen or hide the focused app', () => {
    const area = {x: 0, y: 0, width: 800, height: 600};
    const app = {
        normalWindow: true, desktops: [], activities: [], output: {name: 'Virtual-0', geometry: area},
        frameGeometry: area, fullScreen: true, wantsInput: true, pid: 7, resourceClass: 'test-window',
    };
    // KWin 6.8 reports a layer-shell background as a normal window.
    const background = {...app, wantsInput: false, skipTaskbar: true, skipSwitcher: true,
        resourceClass: 'background', fullScreen: false, output: {name: 'Virtual-1'}};
    const workspace = {
        activeWindow: app, currentDesktop: 1, currentActivity: 'work', clientArea: () => area,
        stackingOrder: [background, app, {...app, minimized: true}, {...app, desktops: [2]},
                        {...app, activities: ['other']}, {...app, hidden: true}],
    };
    let rows;
    const callDBus = (_, path, iface, method, json) => { rows = JSON.parse(json); };
    runInNewContext(source, {workspace, KWin: {MaximizeArea: 1}, callDBus});
    assert.equal(rows.length, 1);
    assert.equal(rows[0].connector, 'Virtual-0');
    assert.equal(rows[0].focused, true);
    assert.equal(rows[0].top, true);
    assert.equal(rows[0].fullscreen, true);
    workspace.stackingOrder.push({...app, resourceClass: 'unfocused-dialog', fullScreen: false});
    runInNewContext(source, {workspace, KWin: {MaximizeArea: 1}, callDBus});
    assert.equal(rows[0].top, true);
    assert.equal(rows[1].top, false);
    assert.equal(rows[1].focused, true);
});
