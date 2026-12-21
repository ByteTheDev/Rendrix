
// ----- rendrix.gfx: shader effects on elements, compute, and GPU statistics -----------------------
// Continues webgpu.js, whose names are in scope. The WGSL contract is in rendrix-gfx's effects.rs.
const { settleCanvas } = env;

/** A shader that did not compile. `messages` locates every problem in the application's code. */
class ShaderError extends Error {
  constructor(label, code, messages, fallback) {
    const lines = code.split('\n');
    const found = messages.filter(m => m.type === 'error').map(m => {
      const own = m.lineNum > 0 && m.lineNum <= lines.length;
      return { type: m.type, message: m.message, line: own ? m.lineNum : 0, column: own ? m.linePos : 0 };
    });
    if (!found.length) found.push({ type: 'error', message: fallback || 'unknown error', line: 0, column: 0 });
    const text = found.map(m => m.line ? `  ${m.line}:${m.column} ${m.message}\n    | ${lines[m.line - 1]}\n    | ${' '.repeat(Math.max(0, m.column - 1))}^` : `  ${m.message}`);
    super(`${label ? `shader '${label}'` : 'shader'} does not compile\n${text.join('\n')}`);
    this.name = 'ShaderError';
    this.messages = found;
  }
}

// ----- uniforms: WGSL types inferred from default values, laid out by the uniform rules -----
const VECTORS = { 1: ['f32', 4, 4], 2: ['vec2f', 8, 8], 3: ['vec3f', 16, 12], 4: ['vec4f', 16, 16], 16: ['mat4x4f', 16, 64] };
function numbers(name, v) {
  if (typeof v === 'string') {
    const c = N('canvas_color', v);
    if (!c) throw new TypeError(`uniform '${name}': '${v}' is not a colour`);
    return c;
  }
  const list = typeof v === 'number' ? [v] : typeof v === 'boolean' ? [+v] : Array.isArray(v) || ArrayBuffer.isView(v) ? Array.from(v, Number) : null;
  if (!list || !VECTORS[list.length] || (list.length === 1 && typeof v === 'object')) throw new TypeError(`uniform '${name}': expected a number, a colour, or 2, 3, 4 or 16 numbers`);
  return list;
}
function uniformLayout(defaults) {
  const fields = new Map();
  let at = 0, align = 16;
  for (const [name, value] of Object.entries(defaults || {})) {
    const count = numbers(name, value).length, [type, a, size] = VECTORS[count];
    at = Math.ceil(at / a) * a;
    fields.set(name, { type, at, count });
    at += size; align = Math.max(align, a);
  }
  return { fields, size: Math.ceil(at / align) * align };
}
function writeUniforms(layout, values, view) {
  for (const [name, value] of Object.entries(values || {})) {
    const f = layout.fields.get(name);
    if (!f) throw new TypeError(`the shader has no uniform '${name}'`);
    const list = numbers(name, value);
    if (list.length !== f.count) throw new TypeError(`uniform '${name}' is a ${f.type}`);
    view.set(list, f.at / 4);
  }
}

// ----- textures -----
const CLEAR = { width: 1, height: 1 };
function upload(source, into) {
  if (source instanceof GPUTexture) return source._h;
  if (source === CLEAR) return handleOf(call('gfx_texture', 1, 1, new Uint8Array(4), into || 0));
  const w = source instanceof HTMLImageElement ? source.naturalWidth : source && source.width, h = source instanceof HTMLImageElement ? source.naturalHeight : source && source.height;
  return handleOf(call('gfx_texture', w, h, pixelsOf(source, 0, 0, w, h), into || 0));
}
function handleOf([handle, kind, message]) {
  if (kind) fail('OperationError', message);
  return handle;
}

const everyShader = new Set();
const ready = () => N('gpu_ready');
const whenReady = f => { if (ready()) f(); else waitingForAdapter.push(() => ready() && f()); };

class Shader {
  constructor(desc) {
    if (!desc || typeof desc.code !== 'string') throw new TypeError('createShader: code is required');
    if (!/\bfn\s+effect\s*\(/.test(desc.code)) throw new TypeError('createShader: the code must define fn effect(in: EffectInput) -> vec4f');
    const textures = Array.isArray(desc.textures) ? Object.fromEntries(desc.textures.map(n => [n, null])) : { ...desc.textures };
    const layout = uniformLayout(desc.uniforms);
    if (layout.size > 4096) throw new RangeError('createShader: uniforms are limited to 4096 bytes');
    this.label = desc.label === undefined ? '' : String(desc.label);
    const state = { code: desc.code, layout, defaults: { ...desc.uniforms }, textures, animate: desc.animate === undefined ? /\.\s*time\b/.test(desc.code) : !!desc.animate, handle: 0, waiting: [], effects: new Set(), disposed: false };
    Object.defineProperty(this, '_s', { value: state });
    this.ready = new Promise((resolve, reject) => { state.resolve = resolve; state.reject = reject; });
    this.ready.catch(() => {}); // reported below, whether or not anyone waits
    everyShader.add(new WeakRef(this));
    whenReady(() => this._compile());
  }
  _compile() {
    const s = this._s;
    if (s.disposed) return;
    const fields = [...s.layout.fields].map(([name, f]) => [name, f.type]);
    const [handle, kind, message, info] = call('gfx_program', s.code, JSON.stringify(fields), s.layout.size, JSON.stringify(Object.keys(s.textures)), this.label);
    if (kind) {
      const error = new ShaderError(this.label, s.code, info ? JSON.parse(info) : [], message);
      console.error(`[rendrix.gfx] ${error.message}`);
      s.waiting = [];
      return s.reject(error);
    }
    s.handle = handle;
    const waiting = s.waiting;
    s.waiting = [];
    for (const e of waiting) e._attach();
    s.resolve(this);
  }
  /** Draw `element` through this shader. An element has one effect; a new one replaces it. */
  apply(element, options = {}) {
    if (!element || !element[ID] || element.nodeType !== 1) throw new TypeError('apply: an element is required');
    if (this._s.disposed) fail('InvalidStateError', 'apply: the shader was disposed');
    const e = new Effect(this, element, options);
    if (element._gfxEffect) element._gfxEffect.dispose();
    Object.defineProperty(element, '_gfxEffect', { value: e, configurable: true, writable: true });
    this._s.effects.add(new WeakRef(e));
    if (this._s.handle) e._attach(); else this._s.waiting.push(e);
    return e;
  }
  /** Remove the shader from every element and free it. */
  dispose() {
    const s = this._s;
    if (s.disposed) return;
    for (const r of [...s.effects]) { const e = r.deref(); if (e) e.dispose(); }
    s.disposed = true;
    if (s.handle) N('gpu_drop', words([s.handle]));
    s.handle = 0;
  }
}

const releasedTextures = new FinalizationRegistry(list => N('gpu_drop', words([list.effect, ...list.owned])));
class Effect {
  constructor(shader, element, { uniforms, textures, animate, margin = 0 }) {
    const s = shader._s;
    this.shader = shader; this.element = element;
    const state = { data: new Float32Array(s.layout.size / 4), sources: {}, held: { effect: 0, owned: [] }, animate: animate === undefined ? s.animate : !!animate, margin: +margin || 0, disposed: false };
    Object.defineProperty(this, '_s', { value: state });
    writeUniforms(s.layout, s.defaults, state.data);
    writeUniforms(s.layout, uniforms, state.data);
    for (const name of Object.keys(s.textures)) state.sources[name] = s.textures[name] || CLEAR;
    this._sources(textures);
    releasedTextures.register(this, state.held, state);
  }
  _sources(textures) {
    const changed = [];
    for (const [name, source] of Object.entries(textures || {})) {
      if (!(name in this._s.sources)) throw new TypeError(`the shader has no texture '${name}'`);
      this._s.sources[name] = source || CLEAR;
      changed.push(name);
    }
    return changed;
  }
  // Texture handles in declaration order, uploading what `names` lists. Uploads go into the
  // texture the name already has when the size allows.
  _textures(names) {
    const s = this._s, old = s.handles || {}, now = {};
    for (const name of Object.keys(s.sources)) {
      const own = old[name] && old[name].own ? old[name].h : 0;
      if (old[name] && !names.includes(name)) { now[name] = old[name]; continue; }
      const h = upload(s.sources[name], own);
      now[name] = { h, own: !(s.sources[name] instanceof GPUTexture) };
    }
    const keep = new Set(Object.values(now).map(t => t.h)), gone = s.held.owned.filter(h => !keep.has(h));
    if (gone.length) N('gpu_drop', words(gone));
    s.handles = now;
    s.held.owned = Object.values(now).filter(t => t.own).map(t => t.h);
    return Object.values(now).map(t => t.h);
  }
  _attach() {
    const s = this._s;
    if (s.disposed) return;
    s.handles = null; s.held.owned = []; s.held.effect = 0;
    const textures = this._textures(Object.keys(s.sources));
    s.held.effect = call('gfx_effect', this.shader._s.handle, this.element[ID], new Uint8Array(s.data.buffer), textures, s.animate, s.margin);
  }
  /** Change uniforms and textures; the others keep their values. */
  set({ uniforms, textures } = {}) {
    const s = this._s;
    if (s.disposed) return this;
    writeUniforms(this.shader._s.layout, uniforms, s.data);
    const changed = this._sources(textures);
    if (s.held.effect) call('gfx_effect_set', s.held.effect, uniforms ? new Uint8Array(s.data.buffer) : null, changed.length ? this._textures(changed) : null);
    return this;
  }
  /** Draw the element without the shader again. */
  dispose() {
    const s = this._s;
    if (s.disposed) return;
    s.disposed = true;
    releasedTextures.unregister(s);
    for (const r of this.shader._s.effects) if (r.deref() === this) this.shader._s.effects.delete(r);
    this.shader._s.waiting = this.shader._s.waiting.filter(e => e !== this);
    if (this.element._gfxEffect === this) this.element._gfxEffect = null;
    if (s.held.effect) N('gfx_detach', this.element[ID], s.held.effect);
    if (s.held.owned.length) N('gpu_drop', words(s.held.owned));
    s.held.effect = 0; s.held.owned = [];
  }
}

// The device was replaced: compile every shader again and put it back on its elements.
function restoreShaders() {
  for (const ref of [...everyShader]) {
    const shader = ref.deref();
    if (!shader || shader._s.disposed) { everyShader.delete(ref); continue; }
    const s = shader._s;
    s.handle = 0;
    s.waiting = [...s.effects].map(r => r.deref()).filter(Boolean);
    shader._compile();
  }
}

// ----- compute -----
let computeDevice = null;
async function deviceForCompute() {
  if (!computeDevice || computeDevice._gone) {
    const adapter = await gpu.requestAdapter();
    if (!adapter) fail('NotSupportedError', 'no GPU is available');
    computeDevice = await adapter.requestDevice({ label: 'rendrix.gfx' });
  }
  return computeDevice;
}
class Compute {
  constructor(desc) {
    if (!desc || typeof desc.code !== 'string') throw new TypeError('createCompute: code is required');
    this.label = desc.label === undefined ? '' : String(desc.label);
    Object.defineProperty(this, '_s', { value: { code: desc.code, entryPoint: desc.entryPoint, constants: desc.constants, built: null, idle: new Map() } });
    this.ready = this._build().then(() => this);
    this.ready.catch(() => {});
  }
  _build() {
    const s = this._s;
    if (s.built && !(s.device && s.device._gone)) return s.built;
    s.device = null;
    s.idle.clear();
    return s.built = deviceForCompute().then(async device => {
      s.device = device;
      device.pushErrorScope('validation');
      const module = device.createShaderModule({ code: s.code, label: this.label }), info = await module.getCompilationInfo();
      const bad = await device.popErrorScope();
      if (bad) throw new ShaderError(this.label, s.code, info.messages, bad.message);
      return { device, pipeline: await device.createComputePipelineAsync({ label: this.label, layout: 'auto', compute: { module, entryPoint: s.entryPoint, constants: s.constants } }) };
    });
  }
  _buffer(device, size, usage) {
    const key = usage + ':' + size, idle = this._s.idle.get(key);
    return { key, buffer: (idle && idle.pop()) || device.createBuffer({ size, usage }) };
  }
  /**
   * Run the shader over `workgroups` with one array per binding of group 0, and resolve with
   * their contents afterwards. `{ uniform: array }` binds a uniform buffer, which is not returned.
   */
  async run(workgroups, buffers = []) {
    const { device, pipeline } = await this._build(), s = this._s;
    const [x, y = 1, z = 1] = typeof workgroups === 'number' ? [workgroups] : workgroups;
    const used = [], take = (size, usage) => { const b = this._buffer(device, size, usage); used.push(b); return b.buffer; };
    const inputs = buffers.map(b => {
      const uniform = !!b && !ArrayBuffer.isView(b), data = uniform ? b.uniform : b;
      if (!ArrayBuffer.isView(data)) throw new TypeError('run: buffers must be typed arrays');
      const size = Math.ceil(data.byteLength / (uniform ? 16 : 4)) * (uniform ? 16 : 4);
      let bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
      if (size !== bytes.length) { const padded = new Uint8Array(size); padded.set(bytes); bytes = padded; }
      return { data, size, bytes, uniform };
    });
    device.pushErrorScope('validation'); device.pushErrorScope('out-of-memory');
    for (const i of inputs) {
      i.gpu = take(i.size, i.uniform ? 0x48 : 0x8c);
      if (i.size) device.queue.writeBuffer(i.gpu, 0, i.bytes);
      if (!i.uniform) i.read = take(i.size, 0x9);
    }
    const encoder = device.createCommandEncoder(), pass = encoder.beginComputePass();
    pass.setPipeline(pipeline);
    if (inputs.length) pass.setBindGroup(0, device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: inputs.map((i, binding) => ({ binding, resource: { buffer: i.gpu } })) }));
    pass.dispatchWorkgroups(x, y, z);
    pass.end();
    for (const i of inputs) if (i.read) encoder.copyBufferToBuffer(i.gpu, 0, i.read, 0, i.size);
    device.queue.submit([encoder.finish()]);
    const [memory, invalid] = await Promise.all([device.popErrorScope(), device.popErrorScope()]);
    if (memory || invalid) fail('OperationError', (memory || invalid).message);
    const results = await Promise.all(inputs.filter(i => i.read).map(async i => {
      await i.read.mapAsync(1);
      const Type = i.data.constructor === DataView ? Uint8Array : i.data.constructor;
      const out = new Type(i.read.getMappedRange().slice(0, i.data.byteLength));
      i.read.unmap();
      return out;
    }));
    // Only buffers of a finished run are used again.
    if (!s.disposed) for (const { key, buffer } of used) s.idle.set(key, [...(s.idle.get(key) || []), buffer].slice(-4));
    return results;
  }
  dispose() {
    const s = this._s;
    s.disposed = true;
    for (const list of s.idle.values()) for (const b of list) b.destroy();
    s.idle.clear();
  }
}

const gfx = {
  get supported() { return ready(); },
  get adapter() { const raw = N('gpu_adapter'); return raw ? new GPUAdapter(JSON.parse(raw)).info : null; },
  stats: () => JSON.parse(N('gpu_stats')),
  get memoryBudget() { return N('gpu_budget', 0); },
  set memoryBudget(bytes) {
    if (!(bytes > 0)) throw new RangeError('memoryBudget must be a positive number of bytes');
    N('gpu_budget', +bytes);
  },
  createShader: desc => new Shader(desc),
  createCompute: desc => new Compute(desc),
};
return { gpu, classes, gfx, event: (kind, data, reason) => { event(kind, data, reason); if (kind === 'attached' && reason !== undefined) restoreShaders(); } };
