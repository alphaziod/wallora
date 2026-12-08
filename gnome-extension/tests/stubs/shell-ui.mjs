// One stub for every `resource:///org/gnome/shell/ui/*.js` module, picked by `byName`.
import {Actor} from './clutter.mjs';

class BackgroundManager {
    constructor(params = {}) {
        this._vignette = params.vignette ?? false;
        this._monitor = params.monitor ?? 0;
        this.backgroundActor = this._createBackgroundActor();
    }
    _createBackgroundActor() {
        return new Actor({monitor: this._monitor});
    }
}

export const byName = {
    'background.js': {BackgroundManager},
    // GNOME creates the desktop's backgrounds on `_updateBackgrounds`; `overviewBackgrounds`
    // stands for the ones the overview and its previews make (with the vignette).
    'main.js': {
        overview: {visible: false},
        layoutManager: {
            made: [],
            // Once per screen, as the layout manager does.
            _updateBackgrounds() { if (!this.made.length) this.made.push(new BackgroundManager({container: {}})); },
        },
        overviewBackgrounds(n = 1) { for (let i = 0; i < n; i++) new BackgroundManager({vignette: true}); },
    },
    'workspace.js': {Workspace: class {}},
    'workspaceThumbnail.js': {WorkspaceThumbnail: class {}},
};
