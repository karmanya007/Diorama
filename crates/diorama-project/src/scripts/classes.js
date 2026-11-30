// What scripts of Diorama's own wallpapers build on: vectors, and what the
// sandbox's prelude (crates/diorama-script/src/prelude.js) expects. Written
// for Diorama.

class Vec2 {
	constructor(x, y) {
		if (typeof x === 'string') [x, y] = x.trim().split(/\s+/).map(Number);
		else if (x && typeof x === 'object') [x, y] = [x.x, x.y];
		this.x = Number(x ?? 0);
		this.y = Number(y ?? this.x);
	}
	copy() { return new Vec2(this.x, this.y); }
	add(o) { o = new Vec2(o); return new Vec2(this.x + o.x, this.y + o.y); }
	subtract(o) { o = new Vec2(o); return new Vec2(this.x - o.x, this.y - o.y); }
	multiply(o) { o = new Vec2(o); return new Vec2(this.x * o.x, this.y * o.y); }
	length() { return Math.hypot(this.x, this.y); }
	toString() { return `${this.x} ${this.y}`; }
}

class Vec3 {
	constructor(x, y, z) {
		if (typeof x === 'string') [x, y, z] = x.trim().split(/\s+/).map(Number);
		else if (x && typeof x === 'object') [x, y, z] = [x.x, x.y, x.z];
		this.x = Number(x ?? 0);
		this.y = Number(y ?? this.x);
		this.z = Number(z ?? this.x);
	}
	copy() { return new Vec3(this.x, this.y, this.z); }
	add(o) { o = new Vec3(o); return new Vec3(this.x + o.x, this.y + o.y, this.z + o.z); }
	subtract(o) { o = new Vec3(o); return new Vec3(this.x - o.x, this.y - o.y, this.z - o.z); }
	multiply(o) { o = new Vec3(o); return new Vec3(this.x * o.x, this.y * o.y, this.z * o.z); }
	length() { return Math.hypot(this.x, this.y, this.z); }
	toString() { return `${this.x} ${this.y} ${this.z}`; }
}

class Vec4 {
	constructor(x, y, z, w) {
		if (typeof x === 'string') [x, y, z, w] = x.trim().split(/\s+/).map(Number);
		this.x = Number(x ?? 0);
		this.y = Number(y ?? this.x);
		this.z = Number(z ?? this.x);
		this.w = Number(w ?? this.x);
	}
	toString() { return `${this.x} ${this.y} ${this.z} ${this.w}`; }
}

this._Internal = {
	// `{name: {value}}` → `{name: value}`; colours as `#rrggbb`.
	convertUserProperties(json) {
		const all = JSON.parse(json || '{}');
		const out = {};
		for (const [name, p] of Object.entries(all)) {
			let v = p && typeof p === 'object' && 'value' in p ? p.value : p;
			if (p && p.type === 'color' && typeof v === 'string' && !v.startsWith('#')) {
				const c = v.trim().split(/\s+/).map((n) => Math.round(Math.min(1, Math.max(0, Number(n) || 0)) * 255));
				v = '#' + c.slice(0, 3).map((n) => n.toString(16).padStart(2, '0')).join('');
			}
			out[name] = v;
		}
		return out;
	},
	updateScriptProperties() {},
};

this.createScriptProperties = function () {
	const values = {};
	const add = (o) => { values[o.name] = o.value; return builder; };
	const builder = { addText: add, addCheckbox: add, addSlider: add, addColor: add, addCombo: add, finish: () => values };
	return builder;
};

// Turning what a script returns into numbers.
this.__num = (v) => {
	const n = Number(v);
	if (!Number.isFinite(n)) throw new Error('not a number: ' + v);
	return n;
};
this.__pair = (v) => {
	if (typeof v === 'number') return [v, v];
	if (Array.isArray(v)) return [__num(v[0]), __num(v[1] ?? v[0])];
	if (v && typeof v === 'object') return [__num(v.x), __num(v.y ?? v.x)];
	throw new Error('not two numbers: ' + v);
};
this.__rgba = (v) => {
	if (typeof v === 'string') {
		const hex = v.trim().replace(/^#/, '');
		const full = hex.length === 3 ? [...hex].map((c) => c + c).join('') : hex;
		if (!/^[0-9a-f]{6}([0-9a-f]{2})?$/i.test(full)) throw new Error('not a colour: ' + v);
		const byte = (i) => parseInt(full.slice(2 * i, 2 * i + 2), 16) / 255;
		return [byte(0), byte(1), byte(2), full.length === 8 ? byte(3) : 1];
	}
	if (Array.isArray(v)) return [0, 1, 2, 3].map((i) => (i === 3 && v[3] === undefined ? 1 : Math.min(1, Math.max(0, __num(v[i])))));
	throw new Error('not a colour: ' + v);
};
this.__copy = (v) => (v === null || typeof v !== 'object' ? v : JSON.parse(JSON.stringify(v)));
// The sound, by range (64 bands, bass first).
this.__sound = (() => {
	let buffer = null;
	return () => {
		buffer ??= engine.registerAudioBuffers(64);
		const a = buffer.average;
		const mean = (lo, hi) => { let s = 0; for (let i = lo; i < hi; i++) s += a[i] || 0; return s / (hi - lo); };
		return { bass: mean(0, 19), middle: mean(19, 51), treble: mean(51, 64), all: mean(0, 64) };
	};
})();
