export class Extension {}
export class InjectionManager {
    constructor() { this._saved = []; }
    overrideMethod(proto, name, factory) { const original = proto[name]; proto[name] = factory(original); this._saved.push([proto, name, original]); }
    clear() { for (const [proto, name, original] of this._saved) proto[name] = original; this._saved = []; }
}
