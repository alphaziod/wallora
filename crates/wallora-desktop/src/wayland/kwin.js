// KWin 6. Only the top application on each output is relevant. Never send titles.
const seen = new Set();
const windows = [];
for (const w of workspace.stackingOrder.slice().reverse()) {
    // Layer-shell backgrounds can be normalWindow on KWin 6.8.
    if (w.wantsInput === false && w.skipTaskbar && w.skipSwitcher) continue;
    if ((!w.normalWindow && !w.dialog) || w.minimized || w.hidden || w.deleted || !w.output ||
        (w.desktops.length && !w.desktops.includes(workspace.currentDesktop)) ||
        (w.activities.length && !w.activities.includes(workspace.currentActivity))) continue;
    const name = w.output.name;
    if (seen.has(name) && w !== workspace.activeWindow) continue;
    const top = !seen.has(name);
    seen.add(name);
    function rect(r) {
        return {x:r.x, y:r.y, width:r.width, height:r.height};
    }
    windows.push({top:top, connector:name, frame:rect(w.frameGeometry),
        area:rect(w.fullScreen ? w.output.geometry : workspace.clientArea(KWin.MaximizeArea, w)),
        fullscreen:w.fullScreen, focused:w === workspace.activeWindow,
        pid:w.pid, app:String(w.resourceClass)});
}
callDBus("WALLORA_RECEIVER", "/Wallora", "org.wallora.Windows", "Snapshot", JSON.stringify(windows));
