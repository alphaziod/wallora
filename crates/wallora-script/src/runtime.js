// Wallora's SceneScript runtime: the objects a wallpaper's scripts expect (engine, thisLayer,
// thisScene, shared, input, WEMath, Vec2/Vec3…), written from the public SceneScript documentation.
// The Rust side calls __walloraRun(JSON input) and gets a JSON result back.
'use strict';

class Vec2 {
	constructor(x = 0, y = undefined) {
		if (typeof x === 'object' && x !== null) { y = x.y; x = x.x; }
		this.x = +x || 0; this.y = y === undefined ? this.x : (+y || 0);
	}
	copy() { return new Vec2(this.x, this.y); }
	add(o) { return typeof o === 'number' ? new Vec2(this.x + o, this.y + o) : new Vec2(this.x + o.x, this.y + o.y); }
	subtract(o) { return typeof o === 'number' ? new Vec2(this.x - o, this.y - o) : new Vec2(this.x - o.x, this.y - o.y); }
	multiply(o) { return typeof o === 'number' ? new Vec2(this.x * o, this.y * o) : new Vec2(this.x * o.x, this.y * o.y); }
	divide(o) { return typeof o === 'number' ? new Vec2(this.x / o, this.y / o) : new Vec2(this.x / o.x, this.y / o.y); }
	dot(o) { return this.x * o.x + this.y * o.y; }
	length() { return Math.hypot(this.x, this.y); }
	lengthSqr() { return this.x * this.x + this.y * this.y; }
	normalize() { const l = this.length() || 1; return new Vec2(this.x / l, this.y / l); }
	perpendicular() { return new Vec2(-this.y, this.x); }
	reflect(n) { return this.subtract(n.multiply(2 * this.dot(n))); }
	mix(o, t) { return new Vec2(this.x + (o.x - this.x) * t, this.y + (o.y - this.y) * t); }
	min(o) { return new Vec2(Math.min(this.x, o.x), Math.min(this.y, o.y)); }
	max(o) { return new Vec2(Math.max(this.x, o.x), Math.max(this.y, o.y)); }
	abs() { return new Vec2(Math.abs(this.x), Math.abs(this.y)); }
	round() { return new Vec2(Math.round(this.x), Math.round(this.y)); }
	floor() { return new Vec2(Math.floor(this.x), Math.floor(this.y)); }
	ceil() { return new Vec2(Math.ceil(this.x), Math.ceil(this.y)); }
	equals(o) { return this.x === o.x && this.y === o.y; }
	toString() { return `${this.x} ${this.y}`; }
	static fromString(s) { const p = String(s).trim().split(/\s+/).map(Number); return new Vec2(p[0], p[1]); }
}

class Vec3 {
	constructor(x = 0, y = undefined, z = undefined) {
		if (typeof x === 'object' && x !== null) { z = x.z; y = x.y; x = x.x; }
		this.x = +x || 0;
		this.y = y === undefined ? this.x : (+y || 0);
		this.z = z === undefined ? (y === undefined ? this.x : 0) : (+z || 0);
	}
	copy() { return new Vec3(this.x, this.y, this.z); }
	add(o) { return typeof o === 'number' ? new Vec3(this.x + o, this.y + o, this.z + o) : new Vec3(this.x + o.x, this.y + o.y, this.z + (o.z || 0)); }
	subtract(o) { return typeof o === 'number' ? new Vec3(this.x - o, this.y - o, this.z - o) : new Vec3(this.x - o.x, this.y - o.y, this.z - (o.z || 0)); }
	multiply(o) { return typeof o === 'number' ? new Vec3(this.x * o, this.y * o, this.z * o) : new Vec3(this.x * o.x, this.y * o.y, this.z * (o.z === undefined ? 1 : o.z)); }
	divide(o) { return typeof o === 'number' ? new Vec3(this.x / o, this.y / o, this.z / o) : new Vec3(this.x / o.x, this.y / o.y, this.z / (o.z === undefined ? 1 : o.z)); }
	dot(o) { return this.x * o.x + this.y * o.y + this.z * o.z; }
	cross(o) { return new Vec3(this.y * o.z - this.z * o.y, this.z * o.x - this.x * o.z, this.x * o.y - this.y * o.x); }
	length() { return Math.hypot(this.x, this.y, this.z); }
	lengthSqr() { return this.dot(this); }
	normalize() { const l = this.length() || 1; return new Vec3(this.x / l, this.y / l, this.z / l); }
	reflect(n) { return this.subtract(n.multiply(2 * this.dot(n))); }
	mix(o, t) { return new Vec3(this.x + (o.x - this.x) * t, this.y + (o.y - this.y) * t, this.z + (o.z - this.z) * t); }
	min(o) { return new Vec3(Math.min(this.x, o.x), Math.min(this.y, o.y), Math.min(this.z, o.z)); }
	max(o) { return new Vec3(Math.max(this.x, o.x), Math.max(this.y, o.y), Math.max(this.z, o.z)); }
	abs() { return new Vec3(Math.abs(this.x), Math.abs(this.y), Math.abs(this.z)); }
	round() { return new Vec3(Math.round(this.x), Math.round(this.y), Math.round(this.z)); }
	floor() { return new Vec3(Math.floor(this.x), Math.floor(this.y), Math.floor(this.z)); }
	ceil() { return new Vec3(Math.ceil(this.x), Math.ceil(this.y), Math.ceil(this.z)); }
	equals(o) { return this.x === o.x && this.y === o.y && this.z === o.z; }
	xy() { return new Vec2(this.x, this.y); }
	toString() { return `${this.x} ${this.y} ${this.z}`; }
	static fromString(s) { const p = String(s).trim().split(/\s+/).map(Number); return new Vec3(p[0], p[1] || 0, p[2] || 0); }
}

class Vec4 {
	constructor(x = 0, y = undefined, z = undefined, w = undefined) {
		if (typeof x === 'object' && x !== null) { w = x.w; z = x.z; y = x.y; x = x.x; }
		this.x = +x || 0;
		this.y = y === undefined ? this.x : (+y || 0);
		this.z = z === undefined ? (y === undefined ? this.x : 0) : (+z || 0);
		this.w = w === undefined ? (y === undefined ? this.x : 0) : (+w || 0);
	}
	copy() { return new Vec4(this.x, this.y, this.z, this.w); }
	add(o) { return typeof o === 'number' ? new Vec4(this.x + o, this.y + o, this.z + o, this.w + o) : new Vec4(this.x + o.x, this.y + o.y, this.z + o.z, this.w + o.w); }
	subtract(o) { return typeof o === 'number' ? new Vec4(this.x - o, this.y - o, this.z - o, this.w - o) : new Vec4(this.x - o.x, this.y - o.y, this.z - o.z, this.w - o.w); }
	multiply(o) { return typeof o === 'number' ? new Vec4(this.x * o, this.y * o, this.z * o, this.w * o) : new Vec4(this.x * o.x, this.y * o.y, this.z * o.z, this.w * o.w); }
	divide(o) { return typeof o === 'number' ? new Vec4(this.x / o, this.y / o, this.z / o, this.w / o) : new Vec4(this.x / o.x, this.y / o.y, this.z / o.z, this.w / o.w); }
	dot(o) { return this.x * o.x + this.y * o.y + this.z * o.z + this.w * o.w; }
	length() { return Math.hypot(this.x, this.y, this.z, this.w); }
	normalize() { const l = this.length() || 1; return this.divide(l); }
	mix(o, t) { return this.add(o.subtract(this).multiply(t)); }
	equals(o) { return this.x === o.x && this.y === o.y && this.z === o.z && this.w === o.w; }
	toString() { return `${this.x} ${this.y} ${this.z} ${this.w}`; }
	static fromString(s) { const p = String(s).trim().split(/\s+/).map(Number); return new Vec4(p[0], p[1] || 0, p[2] || 0, p[3] || 0); }
}

// Event objects and constants scripts compare against.
const MediaPlaybackEvent = { PLAYBACK_STOPPED: 0, PLAYBACK_PLAYING: 1, PLAYBACK_PAUSED: 2 };
const MediaPropertiesEvent = {};
const MediaThumbnailEvent = {};
const MediaStatusEvent = {};
const MediaTimelineEvent = {};
const CursorEvent = {};
const IModelData = { POSITION: 0, NORMAL: 1, TANGENT: 2, UV: 3, UV2: 4, COLOR: 5, BLENDINDICES: 6, BLENDWEIGHTS: 7 };

const WEMath = {
	PI: Math.PI, deg2rad: Math.PI / 180, rad2deg: 180 / Math.PI,
	mix(a, b, t) { return a + (b - a) * t; },
	lerp(a, b, t) { return a + (b - a) * t; },
	clamp(x, lo, hi) { return Math.min(Math.max(x, lo), hi); },
	smoothStep(e0, e1, x) { const t = Math.min(Math.max((x - e0) / (e1 - e0), 0), 1); return t * t * (3 - 2 * t); },
	step(e, x) { return x < e ? 0 : 1; },
	fract(x) { return x - Math.floor(x); },
	sign(x) { return Math.sign(x); },
};
const WEVector = { Vec2, Vec3, Vec4 };
const WEColor = {
	rgb2hsv(c) {
		const r = c.x, g = c.y, b = c.z, mx = Math.max(r, g, b), mn = Math.min(r, g, b), d = mx - mn;
		let h = 0;
		if (d) h = mx === r ? ((g - b) / d) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
		return new Vec3(((h / 6) + 1) % 1, mx ? d / mx : 0, mx);
	},
	hsv2rgb(c) {
		const h = c.x * 6, s = c.y, v = c.z, i = Math.floor(h), f = h - i;
		const p = v * (1 - s), q = v * (1 - s * f), t = v * (1 - s * (1 - f));
		const m = [[v, t, p], [q, v, p], [p, v, t], [p, q, v], [t, p, v], [v, p, q]][((i % 6) + 6) % 6];
		return new Vec3(m[0], m[1], m[2]);
	},
	normalizeColor(c) { return c.divide(255); },
	expandColor(c) { return c.multiply(255); },
};

function createScriptProperties() {
	const values = {};
	const b = {};
	for (const kind of ['addCheckbox', 'addSlider', 'addCombo', 'addText', 'addTextInput', 'addColor', 'addFile', 'addDirectory']) {
		b[kind] = (def) => {
			if (def && def.name !== undefined) {
				let v = def.value;
				if (kind === 'addColor' && typeof v === 'string') v = Vec3.fromString(v);
				if (kind === 'addCombo' && v === undefined && def.options && def.options.length) v = def.options[0].value;
				values[def.name] = v;
			}
			return b;
		};
	}
	b.finish = () => values;
	return b;
}

// ---- state shared with the host ----
const __log = [];
const __timers = [];
let __timerId = 1;
const __store = {};

const console = {
	log: (...a) => { if (__log.length < 200) __log.push(a.map(String).join(' ')); },
};
console.info = console.log; console.warn = console.log; console.error = console.log; console.debug = console.log;

var shared = {}; // `var`: scripts may replace it (`shared = {…}`), as in Wallpaper Engine
const localStorage = {
	LOCATION_GLOBAL: 0, LOCATION_SCREEN: 1,
	get(k) { return __store[k]; },
	set(k, v) { __store[k] = v; },
	delete(k) { delete __store[k]; },
	clear() { for (const k of Object.keys(__store)) delete __store[k]; },
};
const input = {
	cursorScreenPosition: new Vec2(0, 0),
	cursorWorldPosition: new Vec3(0, 0, 0),
	cursorLeftDown: false, cursorRightDown: false,
};

const __audioBuffers = [];
function __audio(n) {
	n = [16, 32, 64].includes(n) ? n : 16;
	const z = () => new Float32Array(n);
	const b = { resolution: n, left: z(), right: z(), average: z() };
	__audioBuffers.push(b);
	return b;
}
// Copies the spectrum of this frame ({"16": [left, right], ...}) into every registered buffer.
function __setAudio(spectra) {
	for (const b of __audioBuffers) {
		const s = spectra && spectra[b.resolution];
		for (let i = 0; i < b.resolution; i++) {
			const l = s ? +s[0][i] || 0 : 0, r = s ? +s[1][i] || 0 : 0;
			b.left[i] = l; b.right[i] = r; b.average[i] = (l + r) / 2;
		}
	}
}

const engine = {
	frametime: 1 / 30, runtime: 0, timeOfDay: 0, userProperties: {},
	screenResolution: new Vec2(1920, 1080), canvasSize: new Vec2(1920, 1080),
	AUDIO_RESOLUTION_16: 16, AUDIO_RESOLUTION_32: 32, AUDIO_RESOLUTION_64: 64,
	registerAudioBuffers: (n) => __audio(n || 16),
	registerAsset: (path) => ({ path: String(path) }),
	isDesktopDevice: () => true, isMobileDevice: () => false, isTabletDevice: () => false,
	isWallpaper: () => true, isScreensaver: () => false, isRunningInEditor: () => false,
	isPortrait: () => engine.screenResolution.y > engine.screenResolution.x,
	isLandscape: () => engine.screenResolution.y <= engine.screenResolution.x,
	setTimeout(f, ms) { const id = __timerId++; __timers.push({ id, f, at: engine.runtime + (ms || 0) / 1000 }); return id; },
	setInterval(f, ms) { const id = __timerId++; __timers.push({ id, f, at: engine.runtime + (ms || 0) / 1000, every: Math.max((ms || 0) / 1000, 1 / 60) }); return id; },
	clearTimeout(id) { const i = __timers.findIndex(t => t.id === id); if (i >= 0) __timers.splice(i, 1); },
	clearInterval(id) { engine.clearTimeout(id); },
	openUserShortcut() {}, colorScheme: 0,
};

function __noopObject() {
	return new Proxy({}, { get: (t, k) => (k in t ? t[k] : (k === Symbol.toPrimitive ? undefined : () => __noopObject())), set: (t, k, v) => { t[k] = v; return true; } });
}

// ---- layers ----
const __vecFields = { origin: 3, scale: 3, angles: 3, color: 3, size: 2, parallaxDepth: 2 };
function __toJs(field, v) {
	if (typeof v === 'string' && __vecFields[field] !== undefined) {
		return __vecFields[field] === 2 ? Vec2.fromString(v) : Vec3.fromString(v);
	}
	if (typeof v === 'string' && /^-?[\d.e+-]+(\s+-?[\d.e+-]+){1,3}$/.test(v.trim())) {
		const n = v.trim().split(/\s+/).length;
		return n === 2 ? Vec2.fromString(v) : n === 4 ? Vec4.fromString(v) : Vec3.fromString(v);
	}
	return v;
}
// Angles: radians in the scene file, degrees for scripts (as in the engine).
const __RAD = Math.PI / 180;
function __angles(field, v, k) {
	return field === 'angles' && v instanceof Vec3 ? new Vec3(v.x * k, v.y * k, v.z * k) : v;
}
function __toJson(v) {
	if (v instanceof Vec4 || v instanceof Vec3 || v instanceof Vec2) return v.toString();
	if (v && typeof v === 'object' && 'x' in v && 'y' in v) return 'w' in v ? `${v.x} ${v.y} ${v.z} ${v.w}` : 'z' in v ? `${v.x} ${v.y} ${v.z}` : `${v.x} ${v.y}`;
	if (typeof v === 'number' || typeof v === 'boolean' || typeof v === 'string' || v === null) return v;
	return undefined;
}

const __layers = [];

function __makeEffect(desc) {
	const materials = new Map();
	let visible = desc.visible;
	let visibilityWritten = false;
	return {
		name: desc.name,
		get visible() { return visible; },
		set visible(value) { visible = !!value; visibilityWritten = true; },
		getMaterialCount: () => Math.max(1, desc.passes.length),
		getMaterial(index) {
			if (!Number.isSafeInteger(index) || index < 0) return __noopObject();
			if (!materials.has(index)) {
				const initial = desc.passes[index] || {};
				const properties = Object.create(null);
				for (const [k, v] of Object.entries(initial)) properties[k] = __toJs(k, v);
				const written = new Set();
				const material = new Proxy(properties, {
					set(target, key, value) {
						if (typeof key === 'string') written.add(key);
						return Reflect.set(target, key, value);
					},
				});
				Object.defineProperties(properties, {
					getValue: { value: (key) => material[key] },
					setValue: { value: (key, value) => { material[key] = value; } },
				});
				materials.set(index, { initial, material, written });
			}
			return materials.get(index).material;
		},
		__changes() {
			const changes = {};
			if (visibilityWritten) changes.visible = visible;
			const passes = [];
			for (const [index, { initial, material, written }] of materials) {
				const values = Object.create(null);
				for (const [key, value] of Object.entries(material)) {
					const json = Array.isArray(value) && value.every(Number.isFinite) ? value : __toJson(value);
					if (json == null || (typeof json === 'number' && !Number.isFinite(json))) continue;
					if (written.has(key) || JSON.stringify(json) !== JSON.stringify(initial[key])) values[key] = json;
				}
				if (Object.keys(values).length) passes.push({ index, values });
			}
			if (passes.length) changes.passes = passes;
			return Object.keys(changes).length ? changes : null;
		},
	};
}

function __makeLayer(desc) {
	const layer = {
		name: desc.name, id: desc.id, debug: false, solid: true, horizontalalign: 'center', verticalalign: 'center',
		pointsize: 32, rate: 1, perspective: false,
	};
	for (const [k, v] of Object.entries(desc.fields || {})) layer[k] = __angles(k, __toJs(k, v), 1 / __RAD);
	for (const k of ['origin', 'scale', 'angles']) if (!(layer[k] instanceof Vec3)) layer[k] = k === 'scale' ? new Vec3(1, 1, 1) : new Vec3(0, 0, 0);
	if (!(layer.size instanceof Vec2)) layer.size = new Vec2(0, 0);
	if (layer.visible === undefined) layer.visible = true;
	if (layer.alpha === undefined) layer.alpha = 1;
	const effects = (desc.effects || []).map(__makeEffect);
	Object.assign(layer, {
		getEffect: (i) => (typeof i === 'number' ? effects[i] : effects.find(e => e.name === i)) || __noopObject(),
		getEffectCount: () => effects.length,
		getTextureAnimation: () => ({ play() {}, pause() {}, stop() {}, setFrame() {}, getFrame: () => 0, frameCount: 1, rate: 1, isPlaying: () => true }),
		getAnimation: () => __noopObject(), getAnimationLayer: () => __noopObject(), getAnimationLayerCount: () => 0,
		getParent: () => null, setParent() {}, getChildren: () => [],
		play() {}, pause() {}, stop() {}, isPlaying: () => true,
		getVideoTexture: () => __noopObject(),
		getLocalTransform: () => __noopObject(),
		applyData() {},
		setText(t) { layer.text = t; },
	});
	layer.__effects = effects;
	layer.__initial = {};
	for (const k of ['origin', 'scale', 'angles', 'alpha', 'visible', 'color', 'text', 'brightness', 'size', 'pointsize', 'horizontalalign', 'verticalalign']) {
		if (layer[k] !== undefined) layer.__initial[k] = __toJson(layer[k]);
	}
	return layer;
}

// ---- models and layers made by scripts ----
// A model keeps the script's own typed arrays; `applyData` marks them changed, and the host
// copies the changed ones after each frame (`__walloraCreated`).
let __modelId = 1;
function __shape(d) {
	const material = d && d.material;
	return {
		format: Array.from((d && d.vertexFormat) || [IModelData.POSITION, IModelData.UV, IModelData.COLOR], Number),
		material: typeof material === 'string' ? material : (material && material.path) || '',
		vertices: d && d.vertexBuffer || new Float32Array(0),
		indices: d && d.indexBuffer || new Uint16Array(0),
		dirty: true,
	};
}
function __createModel(cfg) {
	const model = {
		__id: __modelId++,
		__shapes: ((cfg && cfg.shapes) || []).map(__shape),
		applyData(data, index = 0) {
			if (!data) return;
			if (Array.isArray(data.shapes)) { data.shapes.forEach((d, i) => model.applyData(d, i)); return; }
			const shape = model.__shapes[index];
			if (!shape) return;
			if (data.vertexBuffer) shape.vertices = data.vertexBuffer;
			if (data.indexBuffer) shape.indices = data.indexBuffer;
			shape.dirty = true;
		},
		getShapeCount: () => model.__shapes.length,
	};
	return model;
}
function __createLayer(cfg) {
	cfg = cfg || {};
	const l = __makeLayer({ name: cfg.name || '', id: -1, fields: {} });
	l.__created = true;
	l.__model = cfg.model || null;
	l.__parent = null;
	for (const k of ['origin', 'scale', 'angles']) if (cfg[k]) l[k] = new Vec3(cfg[k]);
	if (cfg.visible !== undefined) l.visible = !!cfg.visible;
	if (cfg.perspective !== undefined) l.perspective = !!cfg.perspective;
	l.setParent = (p) => { l.__parent = p || null; };
	l.getParent = () => l.__parent;
	return l;
}
// Created layers for the host, as JSON: where each is drawn, and the model buffers changed since
// the last call, as indices into `__walloraBuffers` (the typed arrays themselves, read as bytes).
globalThis.__walloraBuffers = [];
function __walloraCreated() {
	const out = [];
	const buffers = globalThis.__walloraBuffers = [];
	const keep = (b) => { if (!b || !ArrayBuffer.isView(b)) return null; buffers.push(b); return buffers.length - 1; };
	let anchor = null;
	for (let i = __layers.length - 1; i >= 0; i--) {
		const l = __layers[i];
		if (!l.__created) { anchor = l.id; continue; }
		if (!l.__model) continue;
		const vec = (v, d) => (v && typeof v === 'object' ? [+v.x || 0, +v.y || 0, v.z === undefined ? d : +v.z || 0] : [d, d, d]);
		const parent = l.__parent && !l.__parent.__created ? l.__parent.id : null;
		out.push({
			name: l.name, model: l.__model.__id, before: anchor, parent, visible: l.visible !== false,
			origin: vec(l.origin, 0), scale: vec(l.scale, 1), angles: vec(l.angles, 0),
			color: l.color && typeof l.color === 'object' ? vec(l.color, 1) : [1, 1, 1], alpha: l.alpha === undefined ? 1 : +l.alpha,
			shapes: l.__model.__shapes.map(sh => {
				const r = { format: sh.format, material: sh.material, vertices: sh.dirty ? keep(sh.vertices) : null, indices: sh.dirty ? keep(sh.indices) : null,
					vertexType: sh.vertices instanceof Float32Array ? 'f32' : 'other', indexType: sh.indices instanceof Uint16Array ? 'u16' : sh.indices instanceof Uint32Array ? 'u32' : 'other' };
				sh.dirty = false;
				return r;
			}),
		});
	}
	return JSON.stringify(out.reverse());
}
globalThis.__walloraCreated = __walloraCreated;

const thisScene = {
	getLayer: (n) => __layers.find(l => l.name === n || l.id === n) || null,
	getLayerIndex: (n) => __layers.findIndex(l => l === n || l.name === n || l.id === n),
	getLayerCount: () => __layers.length,
	enumerateLayers: () => __layers.slice(),
	createLayer: (cfg) => { const l = __createLayer(cfg); __layers.push(l); return l; },
	destroyLayer: (l) => { const i = __layers.indexOf(l); if (i >= 0) __layers.splice(i, 1); },
	// Moves a layer to `index` of the drawing order (the engine's semantics: the index counted
	// after taking the layer out).
	sortLayer(l, index) {
		const i = __layers.indexOf(l);
		if (i < 0) return;
		__layers.splice(i, 1);
		__layers.splice(Math.max(0, Math.min(__layers.length, index | 0)), 0, l);
	},
	createModelData: (cfg) => __createModel(cfg), destroyModelData() {},
	getInitialLayerConfig: (l) => ({ name: l && l.name }),
	getCameraTransforms: () => __noopObject(),
	bloomStrength: 1, bloomThreshold: 0.65, clearColor: new Vec3(0, 0, 0),
};

// A script as a plain function: ES `import` / `export` rewritten (no module loader needed).
function __compile(src) {
	let s = String(src);
	s = s.replace(/import\s*\*\s*as\s+([\w$]+)\s+from\s*['"](\w+)['"];?/g, (m, name, mod) => `const ${name} = __modules[${JSON.stringify(mod)}];`);
	s = s.replace(/import\s*\{([^}]*)\}\s*from\s*['"](\w+)['"];?/g, (m, names, mod) =>
		`const {${names.replace(/\s+as\s+/g, ': ')}} = __modules[${JSON.stringify(mod)}];`);
	s = s.replace(/import\s+([\w$]+)\s+from\s*['"](\w+)['"];?/g, (m, name, mod) => `const ${name} = __modules[${JSON.stringify(mod)}];`);
	const names = [];
	s = s.replace(/export\s+(async\s+)?function\s*\*?\s*([\w$]+)/g, (m, a, n) => { names.push(n); return `${a || ''}function ${n}`; });
	s = s.replace(/export\s+(let|var|const|class)\s+([\w$]+)/g, (m, kw, n) => { names.push(n); return `${kw} ${n}`; });
	s = s.replace(/export\s+default\s+/g, 'var __default = ');
	const exportsObj = names.map(n => `${JSON.stringify(n)}: (typeof ${n} === 'undefined' ? undefined : ${n})`).join(', ');
	// Getters keep `let` exports live; functions are captured.
	const getters = names.map(n => `get ${n}() { return typeof ${n} === 'undefined' ? undefined : ${n}; }`).join(', ');
	void exportsObj;
	return (0, eval)(`(function() { ${s}\n;return { ${getters} }; })`);
}
const __modules = { WEMath, WEVector, WEColor };

// input: {width, height, time, fps, user: {...}, layers: [{id, name, fields, effects}],
//         scripts: [{layer, field, value, properties, source, effect?, pass?}]}
let __state = null;

// Sets up every script (compile, init, user properties). Returns the errors so far as JSON.
function __walloraInit(json) {
	const inp = JSON.parse(json);
	engine.screenResolution = new Vec2(inp.width, inp.height);
	engine.canvasSize = new Vec2(inp.width, inp.height);
	engine.userProperties = inp.user || {};
	const now = new Date();
	engine.timeOfDay = (now.getHours() * 3600 + now.getMinutes() * 60 + now.getSeconds()) / 86400;
	for (const d of inp.layers) __layers.push(__makeLayer(d));
	const byId = new Map(__layers.map(l => [l.id, l]));
	const errors = [];
	const runs = [];
	inp.scripts.forEach((sc, index) => {
		const layer = byId.get(sc.layer) || __makeLayer({ name: '', id: sc.layer });
		globalThis.thisLayer = layer; globalThis.thisObject = layer;
		try {
			const ex = __compile(sc.source)();
			if (ex.scriptProperties && sc.properties && typeof sc.properties === 'object') {
				for (const [k, v] of Object.entries(sc.properties)) ex.scriptProperties[k] = __toJs(k, v);
			}
			runs.push({ index, sc, layer, ex, value: __angles(sc.field, __toJs(sc.field, sc.value), 1 / __RAD), failed: false });
		} catch (e) {
			errors.push(`script ${index} (${layer.name}.${sc.field}): ${e && e.message || e}`);
		}
	});
	__state = { runs, errors, time: 0, frames: 0 };
	for (const r of runs) __keep(r, __call(r, 'init', r.value));
	for (const r of runs) __call(r, 'applyUserProperties', engine.userProperties);
	return JSON.stringify({ errors });
}

function __call(r, name, ...args) {
	if (r.failed || typeof r.ex[name] !== 'function') return undefined;
	globalThis.thisLayer = r.layer; globalThis.thisObject = r.layer;
	try { return r.ex[name](...args); } catch (e) {
		r.failed = true;
		__state.errors.push(`script ${r.index} (${r.layer.name}.${r.sc.field}) ${name}: ${e && e.message || e}`);
		return undefined;
	}
}

function __keep(r, v) {
	if (v === undefined) return;
	r.value = v;
	if (r.sc.effect === undefined && r.sc.field) r.layer[r.sc.field] = v;
}

// One frame of `dt` seconds. With `collect`, returns the results as JSON (errors since the last
// collect, every script's value, layer fields changed since the start).
// Pointer of this frame: {screen: [x, y] pixels from the top left, world: [x, y] scene pixels y up,
// left, right: buttons down}. Scripts get input.* updated and cursor* events.
function __setInput(p) {
	const st = __state;
	const moved = p.screen[0] !== input.cursorScreenPosition.x || p.screen[1] !== input.cursorScreenPosition.y;
	const wasDown = input.cursorLeftDown;
	input.cursorScreenPosition = new Vec2(p.screen[0], p.screen[1]);
	input.cursorWorldPosition = new Vec3(p.world[0], p.world[1], 0);
	input.cursorLeftDown = !!p.left;
	input.cursorRightDown = !!p.right;
	const ev = () => ({ worldPosition: input.cursorWorldPosition.copy(), screenPosition: input.cursorScreenPosition.copy() });
	const fire = (name) => { for (const r of st.runs) __call(r, name, ev()); };
	if (moved) fire('cursorMove');
	if (p.left && !wasDown) fire('cursorDown');
	if (!p.left && wasDown) { fire('cursorUp'); fire('cursorClick'); }
}

function __walloraStep(dt, collect, audio, pointer) {
	const st = __state;
	if (audio !== undefined) __setAudio(audio);
	if (pointer) __setInput(pointer);
	engine.frametime = dt;
	engine.runtime = st.time;
	for (const t of __timers.slice()) {
		if (t.at <= engine.runtime) {
			try { t.f(); } catch (e) { st.errors.push(`timer: ${e && e.message || e}`); }
			if (t.every) t.at += t.every; else engine.clearTimeout(t.id);
		}
	}
	for (const r of st.runs) __keep(r, __call(r, 'update', r.value));
	st.time += dt;
	st.frames += 1;
	if (!collect) return '';
	const out = { values: [], layers: [], log: __log.splice(0), errors: st.errors.splice(0), frames: st.frames };
	for (const r of st.runs) out.values.push({ index: r.index, value: __toJson(__angles(r.sc.field, r.value, __RAD)) });
	for (const l of __layers) {
		if (l.__created) continue;
		const changed = {};
		for (const [k, v0] of Object.entries(l.__initial)) {
			const v = __toJson(l[k]);
			if (v !== undefined && JSON.stringify(v) !== JSON.stringify(v0)) changed[k] = __toJson(__angles(k, l[k], __RAD));
		}
		if (l.visible !== undefined && l.__initial.visible === undefined) changed.visible = !!l.visible;
		const effects = [];
		l.__effects.forEach((effect, index) => {
			const change = effect.__changes();
			if (change) effects.push({ index, ...change });
		});
		if (Object.keys(changed).length || effects.length) out.layers.push({ id: l.id, fields: changed, effects });
	}
	return JSON.stringify(out);
}

// Whole run in one call: init, then frames up to `time`.
function __walloraRun(json) {
	const inp = JSON.parse(json);
	__walloraInit(json);
	const frames = Math.max(1, Math.min(inp.maxFrames || 900, Math.round((inp.time || 0) * (inp.fps || 30)) + 1));
	const dt = 1 / (inp.fps || 30);
	let out = '';
	for (let f = 0; f < frames; f++) out = __walloraStep(dt, f === frames - 1);
	return out;
}
globalThis.__walloraInit = __walloraInit;
globalThis.__walloraStep = __walloraStep;
globalThis.__walloraRun = __walloraRun;
