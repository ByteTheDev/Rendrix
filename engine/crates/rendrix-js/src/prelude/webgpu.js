// WebGPU over the session's own device (native side: webgpu.rs). Evaluated the first time an
// application touches `navigator.gpu` or `rendrix.gfx`; `env` carries what it needs of the prelude.
'use strict';
const { N, EventTarget, Event, DOMException, ID, HTMLCanvasElement, HTMLImageElement, ImageData, ImageBitmap, OffscreenCanvas, canvasFlush, console } = env;

const call = (op, ...args) => {
  try { return N(op, ...args); } catch (e) {
    const m = /^(\w+Error): ?([\s\S]*)$/.exec((e && e.message) || '');
    if (m) throw m[1] === 'TypeError' ? new TypeError(m[2]) : new DOMException(m[2], m[1]);
    throw e;
  }
};
const fail = (name, message) => { throw new DOMException(message, name); };
const words = list => new Uint8Array(new Float64Array(list).buffer);

class GPUError { constructor(message) { this.message = String(message); } }
class GPUValidationError extends GPUError {}
class GPUOutOfMemoryError extends GPUError {}
class GPUInternalError extends GPUError {}
class GPUPipelineError extends DOMException {
  constructor(message = '', options) { super(message, 'GPUPipelineError'); this.reason = options && options.reason; }
}
class GPUUncapturedErrorEvent extends Event {
  constructor(type, init) { super(type, { cancelable: true, ...init }); this.error = init.error; }
}
class GPUDeviceLostInfo { constructor(reason, message) { this.reason = reason; this.message = message; } }
const ERRORS = { validation: GPUValidationError, 'out-of-memory': GPUOutOfMemoryError, internal: GPUInternalError };

const released = new FinalizationRegistry(h => N('gpu_drop', words([h])));
class GPUObject {
  constructor(device, handle, label) {
    this.label = label === undefined ? '' : String(label);
    Object.defineProperties(this, { _d: { value: device }, _h: { value: handle, writable: true } });
    if (handle) released.register(this, handle);
  }
}

// Descriptors cross as JSON with every GPU object replaced by its handle. `refs`, when given,
// collects them so that recorded commands keep what they use alive.
function pack(v, refs) {
  if (v === null || typeof v !== 'object') return typeof v === 'bigint' ? Number(v) : v;
  if (v instanceof GPUObject) { if (refs) refs.push(v); return v._h; }
  if (Array.isArray(v)) return v.map(x => pack(x, refs));
  if (typeof v[Symbol.iterator] === 'function') return Array.from(v, x => pack(x, refs));
  const out = {};
  for (const k in v) out[k] = pack(v[k], refs);
  return out;
}
const describe = (d, refs) => JSON.stringify(pack(d || {}, refs));

// Completion of asynchronous native work, by token.
const pending = new Map();
let nextToken = 1;
function wait(start) {
  const token = nextToken++;
  return new Promise((resolve, reject) => { pending.set(token, { resolve, reject }); start(token); });
}

class GPUBuffer extends GPUObject {
  constructor(d, h, desc) {
    super(d, h, desc.label);
    this.size = +desc.size; this.usage = desc.usage >>> 0;
    this._state = desc.mappedAtCreation ? 'mapped' : 'unmapped';
    this._mapped = desc.mappedAtCreation ? { from: 0, to: this.size, write: true, fresh: true } : null;
    this._ranges = []; this._map = 0;
  }
  get mapState() { return this._state; }
  mapAsync(mode, offset = 0, size = Math.max(0, this.size - offset)) {
    const d = this._d;
    const refuse = m => { d._report('validation', m); return Promise.reject(new DOMException(m, 'OperationError')); };
    if (this._state !== 'unmapped') return refuse(`mapAsync: the buffer is ${this._state === 'pending' ? 'being mapped' : 'already mapped'}`);
    if (mode !== 1 && mode !== 2) return refuse('mapAsync: mode must be GPUMapMode.READ or GPUMapMode.WRITE');
    if (offset % 8 || size % 4) return refuse('mapAsync: the offset must be a multiple of 8 and the size a multiple of 4');
    if (d._gone) return Promise.reject(new DOMException('The device is lost', 'AbortError'));
    const id = ++this._map;
    this._state = 'pending';
    const p = new Promise((resolve, reject) => {
      this._cancel = reject;
      const token = nextToken++;
      pending.set(token, {
        resolve: () => {
          if (this._map !== id) return;
          this._state = 'mapped'; this._cancel = null;
          this._mapped = { from: offset, to: offset + size, write: mode === 2, fresh: false };
          resolve();
        },
        reject: () => {
          if (this._map !== id) return;
          this._state = 'unmapped'; this._cancel = null;
          reject(new DOMException('The buffer could not be mapped', 'OperationError'));
        },
      });
      const e = call('gpu_map', d._h, this._h, mode, offset, size, token);
      if (e) d._report(e[0], e[1]);
      // Validation failures that never reached the driver have no completion of their own.
      if (e && !this._h) { const w = pending.get(token); pending.delete(token); w.reject(); }
    });
    return p;
  }
  getMappedRange(offset = 0, size = Math.max(0, this.size - offset)) {
    const m = this._mapped;
    if (this._state !== 'mapped') fail('OperationError', 'getMappedRange: the buffer is not mapped');
    if (offset % 8 || size % 4) fail('OperationError', 'getMappedRange: the offset must be a multiple of 8 and the size a multiple of 4');
    if (offset < m.from || offset + size > m.to) fail('OperationError', 'getMappedRange: the range is outside the mapped range');
    if (this._ranges.some(r => offset < r[0] + r[1].byteLength && r[0] < offset + size)) fail('OperationError', 'getMappedRange: the range overlaps one that was already returned');
    const data = m.fresh || !size || this._d._gone ? new ArrayBuffer(size) : call('gpu_mapped', this._d._h, this._h, offset, size);
    this._ranges.push([offset, data]);
    return data;
  }
  unmap() {
    if (this._state === 'unmapped') return;
    const was = this._state, ranges = this._mapped && this._mapped.write ? this._ranges.flat() : [];
    this._map++;
    this._state = 'unmapped'; this._mapped = null;
    if (this._h && !this._d._gone) this._d._check(call('gpu_unmap', this._d._h, this._h, ranges));
    for (const [, data] of this._ranges) if (data.transfer) data.transfer(); // detaches it
    this._ranges = [];
    if (was === 'pending') { this._cancel(new DOMException('The buffer was unmapped', 'AbortError')); this._cancel = null; }
  }
  destroy() { this.unmap(); if (!this._d._gone) call('gpu_destroy', this._d._h, this._h); }
}

const dimension = (size, i, key) => { const v = Symbol.iterator in Object(size) ? [...size][i] : size[key]; return v === undefined ? 1 : v >>> 0; };
class GPUTexture extends GPUObject {
  constructor(d, h, desc) {
    super(d, h, desc.label);
    this.width = dimension(desc.size, 0, 'width'); this.height = dimension(desc.size, 1, 'height');
    this.depthOrArrayLayers = dimension(desc.size, 2, 'depthOrArrayLayers');
    this.mipLevelCount = desc.mipLevelCount === undefined ? 1 : desc.mipLevelCount;
    this.sampleCount = desc.sampleCount === undefined ? 1 : desc.sampleCount;
    this.dimension = desc.dimension || '2d'; this.format = desc.format; this.usage = desc.usage >>> 0;
  }
  createView(desc) { return this._d._make(GPUTextureView, 'gpu_view', desc, this._h); }
  destroy() { if (!this._d._gone) call('gpu_destroy', this._d._h, this._h); }
}
class GPUTextureView extends GPUObject {}
class GPUSampler extends GPUObject {}
class GPUBindGroupLayout extends GPUObject {}
class GPUPipelineLayout extends GPUObject {}
class GPUBindGroup extends GPUObject {}
class GPUCommandBuffer extends GPUObject {}
class GPURenderBundle extends GPUObject {}
class GPUQuerySet extends GPUObject {
  constructor(d, h, desc) { super(d, h, desc.label); this.type = desc.type; this.count = desc.count; }
  destroy() { if (!this._d._gone && this._h) { N('gpu_drop', words([this._h])); this._h = 0; } }
}
class GPUCompilationInfo { constructor(messages) { this.messages = messages; } }
class GPUShaderModule extends GPUObject {
  getCompilationInfo() {
    const { code, messages } = this._info;
    // Native offsets count UTF-8 bytes; the API counts UTF-16 units.
    const ascii = !/[^\x00-\x7f]/.test(code);
    const units = bytes => {
      if (ascii) return bytes;
      let i = 0;
      for (let b = 0; b < bytes && i < code.length; i++) {
        const c = code.charCodeAt(i);
        b += c < 0x80 ? 1 : c < 0x800 ? 2 : c >= 0xd800 && c < 0xe000 ? 2 : 3;
      }
      return i;
    };
    return Promise.resolve(new GPUCompilationInfo(messages.map(m => {
      const from = units(m.offset);
      return Object.freeze({ ...m, offset: from, length: units(m.offset + m.length) - from, linePos: ascii || !m.linePos ? m.linePos : from - code.lastIndexOf('\n', from - 1) });
    })));
  }
}
class GPUPipelineBase extends GPUObject {
  getBindGroupLayout(index) { return this._d._make(GPUBindGroupLayout, 'gpu_pipeline_bind_group_layout', null, this._h, index >>> 0); }
}
class GPURenderPipeline extends GPUPipelineBase {}
class GPUComputePipeline extends GPUPipelineBase {}

// ----- command recording: numbers and strings replayed by `gpu_encode` (opcodes in webgpu.rs) -----
class Recorder {
  constructor(device) { this.d = device; this.words = []; this.strings = []; this.refs = []; this.error = null; this.open = null; this.done = false; }
  text(s) { return this.strings.push(s) - 1; }
  json(d) { return this.text(describe(d, this.refs)); }
  bad(m) { if (!this.error) this.error = m; }
  // Whether `who` may record now: the encoder itself, or its open pass.
  ready(who) {
    if (this.done) { this.d._report('validation', 'the encoder is finished'); return false; }
    if (this.open !== who) { this.bad(who ? 'a command was recorded in a pass that has ended' : 'a command was recorded on the encoder while a pass is open'); return false; }
    return true;
  }
  use(o, Type) {
    if (!(o instanceof Type)) throw new TypeError(`expected a ${Type.name}`);
    this.refs.push(o);
    return o._h;
  }
}
class Commands extends GPUObject {
  constructor(rec, label) { super(rec.d, 0, label); Object.defineProperty(this, '_r', { value: rec }); }
  _on() { return this._r.ready(null); }
  pushDebugGroup(label) { if (this._on()) this._r.words.push(10, this._r.text(String(label))); }
  popDebugGroup() { if (this._on()) this._r.words.push(11); }
  insertDebugMarker(label) { if (this._on()) this._r.words.push(12, this._r.text(String(label))); }
}
class PassCommands extends Commands {
  _on() { return this._r.ready(this); }
  setBindGroup(index, group, offsets, start, length) {
    if (!this._on()) return;
    const r = this._r, list = offsets === undefined ? [] : start === undefined ? Array.from(offsets) : Array.from(offsets.subarray(start, start + length));
    r.words.push(21, index, group === null || group === undefined ? -1 : r.use(group, GPUBindGroup), list.length, ...list);
  }
  end() {
    if (!this._on()) return;
    this._r.words.push(3); this._r.open = null;
  }
}
const drawCommands = {
  setPipeline(p) { if (this._on()) this._r.words.push(20, this._r.use(p, GPURenderPipeline)); },
  setVertexBuffer(slot, buffer, offset = 0, size = -1) {
    if (!this._on()) return;
    if (buffer === null || buffer === undefined) fail('NotSupportedError', 'setVertexBuffer: unbinding a slot is not supported');
    this._r.words.push(22, slot, this._r.use(buffer, GPUBuffer), offset, size);
  },
  setIndexBuffer(buffer, format, offset = 0, size = -1) {
    if (format !== 'uint16' && format !== 'uint32') throw new TypeError(`'${format}' is not an index format`);
    if (this._on()) this._r.words.push(23, this._r.use(buffer, GPUBuffer), format === 'uint16' ? 0 : 1, offset, size);
  },
  draw(vertices, instances = 1, firstVertex = 0, firstInstance = 0) { if (this._on()) this._r.words.push(24, vertices, instances, firstVertex, firstInstance); },
  drawIndexed(indices, instances = 1, firstIndex = 0, baseVertex = 0, firstInstance = 0) { if (this._on()) this._r.words.push(25, indices, instances, firstIndex, baseVertex, firstInstance); },
  drawIndirect(buffer, offset) { if (this._on()) this._r.words.push(26, this._r.use(buffer, GPUBuffer), offset); },
  drawIndexedIndirect(buffer, offset) { if (this._on()) this._r.words.push(27, this._r.use(buffer, GPUBuffer), offset); },
};
const mixin = (Type, methods) => { for (const k of Object.keys(methods)) Object.defineProperty(Type.prototype, k, { value: methods[k], writable: true, configurable: true }); };
class GPURenderPassEncoder extends PassCommands {
  setViewport(x, y, w, h, near, far) { if (this._on()) this._r.words.push(28, x, y, w, h, near, far); }
  setScissorRect(x, y, w, h) { if (this._on()) this._r.words.push(29, x, y, w, h); }
  setBlendConstant(c) { const v = Symbol.iterator in Object(c) ? [...c] : [c.r, c.g, c.b, c.a]; if (this._on()) this._r.words.push(30, ...v); }
  setStencilReference(v) { if (this._on()) this._r.words.push(31, v); }
  beginOcclusionQuery(i) { if (this._on()) this._r.words.push(33, i); }
  endOcclusionQuery() { if (this._on()) this._r.words.push(34); }
  executeBundles(bundles) { if (this._on()) { const h = [...bundles].map(b => this._r.use(b, GPURenderBundle)); this._r.words.push(32, h.length, ...h); } }
}
mixin(GPURenderPassEncoder, drawCommands);
class GPUComputePassEncoder extends PassCommands {
  setPipeline(p) { if (this._on()) this._r.words.push(20, this._r.use(p, GPUComputePipeline)); }
  dispatchWorkgroups(x, y = 1, z = 1) { if (this._on()) this._r.words.push(35, x, y, z); }
  dispatchWorkgroupsIndirect(buffer, offset) { if (this._on()) this._r.words.push(36, this._r.use(buffer, GPUBuffer), offset); }
}
class GPURenderBundleEncoder extends PassCommands {
  constructor(d, desc) { super(new Recorder(d), desc.label); this._r.open = this; this._desc = desc; }
  finish(desc) {
    const r = this._r, d = this._d;
    if (!r.ready(this)) return new GPURenderBundle(d, 0);
    r.done = true;
    if (r.error) { d._report('validation', r.error); return new GPURenderBundle(d, 0); }
    return d._make(GPURenderBundle, 'gpu_bundle', { ...this._desc, label: (desc && desc.label) || this.label }, words(r.words));
  }
}
delete GPURenderBundleEncoder.prototype.end;
Object.defineProperty(GPURenderBundleEncoder.prototype, 'end', { value: undefined });
mixin(GPURenderBundleEncoder, drawCommands);
class GPUCommandEncoder extends Commands {
  _pass(Type, op, desc) {
    const r = this._r, p = new Type(r, desc && desc.label);
    if (r.ready(null)) { r.words.push(op, r.json(desc)); r.open = p; }
    return p;
  }
  beginRenderPass(desc) {
    if (!desc || !desc.colorAttachments) throw new TypeError('beginRenderPass: colorAttachments is required');
    return this._pass(GPURenderPassEncoder, 1, desc);
  }
  beginComputePass(desc) { return this._pass(GPUComputePassEncoder, 2, desc); }
  copyBufferToBuffer(src, a, b, c, d) {
    // (source, destination, size?) or (source, sourceOffset, destination, destinationOffset, size?)
    const [from, dst, to, size] = a instanceof GPUBuffer ? [0, a, 0, b] : [a, b, c, d];
    if (this._on()) this._r.words.push(4, this._r.use(src, GPUBuffer), from, this._r.use(dst, GPUBuffer), to, size === undefined ? -1 : size);
  }
  _copy(op, src, dst, size) { if (this._on()) this._r.words.push(op, this._r.json({ src, dst, size })); }
  copyBufferToTexture(src, dst, size) { this._copy(5, src, dst, size); }
  copyTextureToBuffer(src, dst, size) { this._copy(6, src, dst, size); }
  copyTextureToTexture(src, dst, size) { this._copy(7, src, dst, size); }
  clearBuffer(buffer, offset = 0, size = -1) { if (this._on()) this._r.words.push(8, this._r.use(buffer, GPUBuffer), offset, size); }
  resolveQuerySet(set, first, count, dst, offset) { if (this._on()) this._r.words.push(9, this._r.use(set, GPUQuerySet), first, count, this._r.use(dst, GPUBuffer), offset); }
  finish(desc) {
    const r = this._r, d = this._d;
    if (r.open) r.bad('finish: a pass is still open');
    if (r.done) { d._report('validation', 'the encoder is finished'); return new GPUCommandBuffer(d, 0); }
    r.done = true;
    const label = (desc && desc.label) || this.label;
    if (r.error) { d._report('validation', r.error); return new GPUCommandBuffer(d, 0, label); }
    if (d._gone) return new GPUCommandBuffer(d, 0, label);
    const out = d._take(GPUCommandBuffer, call('gpu_encode', d._h, words(r.words), r.strings, label || undefined), { label });
    r.refs = r.words = r.strings = null;
    return out;
  }
}

const bytesOf = (data, offset = 0, size) => {
  const view = ArrayBuffer.isView(data), unit = view && data.BYTES_PER_ELEMENT ? data.BYTES_PER_ELEMENT : 1;
  if (!view && !(data instanceof ArrayBuffer)) throw new TypeError('expected an ArrayBuffer or a view of one');
  const from = (view ? data.byteOffset : 0) + offset * unit, room = data.byteLength - offset * unit;
  const n = size === undefined ? room : size * unit;
  if (room < 0 || n > room) fail('OperationError', 'the source data is too small');
  return new Uint8Array(view ? data.buffer : data, from, n);
};
class GPUQueue extends GPUObject {
  submit(buffers) {
    const d = this._d, list = [...buffers];
    canvasFlush();
    if (d._gone) return;
    for (const b of list) {
      if (!(b instanceof GPUCommandBuffer)) throw new TypeError('submit: expected GPUCommandBuffer objects');
      if (b._used) return d._report('validation', 'submit: a command buffer can only be submitted once');
    }
    const e = call('gpu_submit', d._h, words(list.map(b => b._h)));
    for (const b of list) b._used = true;
    d._check(e);
  }
  onSubmittedWorkDone() {
    if (this._d._gone) return Promise.resolve();
    return wait(token => call('gpu_work_done', this._d._h, token));
  }
  writeBuffer(buffer, offset, data, dataOffset, size) {
    const src = bytesOf(data, dataOffset, size);
    if (src.byteLength % 4) fail('OperationError', 'writeBuffer: the number of bytes written must be a multiple of 4');
    if (!(buffer instanceof GPUBuffer)) throw new TypeError('writeBuffer: expected a GPUBuffer');
    if (buffer._state !== 'unmapped') return this._d._report('validation', 'writeBuffer: the buffer is mapped');
    if (!this._d._gone) this._d._check(call('gpu_write_buffer', this._d._h, buffer._h, offset, src));
  }
  writeTexture(dst, data, layout, size) {
    if (!this._d._gone) this._d._check(call('gpu_write_texture', this._d._h, describe({ dst, layout, size }), bytesOf(data)));
  }
  copyExternalImageToTexture(src, dst, size) {
    const w = dimension(size, 0, 'width'), h = dimension(size, 1, 'height');
    const o = src.origin || {}, x = (Array.isArray(o) ? o[0] : o.x) || 0, y = (Array.isArray(o) ? o[1] : o.y) || 0;
    if (!w || !h || this._d._gone) return;
    const px = pixelsOf(src.source, x, y, w, h);
    if (src.flipY) for (let a = 0, b = h - 1, row = w * 4; a < b; a++, b--) {
      const top = px.slice(a * row, (a + 1) * row);
      px.copyWithin(a * row, b * row, (b + 1) * row); px.set(top, b * row);
    }
    this._d._check(call('gpu_write_image', this._d._h, describe({ dst, size: [w, h], premultiplied: !!dst.premultipliedAlpha }), px));
  }
}
function pixelsOf(source, x, y, w, h) {
  const inside = (W, H) => { if (x < 0 || y < 0 || x + w > W || y + h > H) fail('OperationError', 'copyExternalImageToTexture: the rectangle is outside the source'); };
  if (source instanceof OffscreenCanvas) source = source._el;
  if (source instanceof HTMLCanvasElement || source instanceof ImageBitmap) {
    inside(source.width, source.height);
    env.settleCanvas(source);
    return new Uint8Array(call('canvas_get_data', source[ID], x, y, w, h));
  }
  if (source instanceof ImageData) {
    inside(source.width, source.height);
    const out = new Uint8Array(w * h * 4);
    for (let r = 0; r < h; r++) { const at = ((y + r) * source.width + x) * 4; out.set(source.data.subarray(at, at + w * 4), r * w * 4); }
    return out;
  }
  if (source instanceof HTMLImageElement) {
    if (!source.complete || !source.naturalWidth) fail('InvalidStateError', 'copyExternalImageToTexture: the image has not loaded');
    inside(source.naturalWidth, source.naturalHeight);
    return new Uint8Array(call('canvas_image_data', source.getAttribute('src'), x, y, w, h));
  }
  throw new TypeError('copyExternalImageToTexture: the source must be a canvas, ImageBitmap, ImageData or loaded image');
}

const devices = new Set();
class GPUDevice extends EventTarget {
  constructor(handle, adapter, desc) {
    super();
    const { supported, defaults } = adapter._raw, wanted = desc.requiredLimits || {}, limits = {};
    for (const k of Object.keys(supported)) {
      const lower = k.startsWith('min'), base = lower ? Math.max(defaults[k], supported[k]) : Math.min(defaults[k], supported[k]);
      limits[k] = wanted[k] === undefined ? base : lower ? Math.min(base, wanted[k]) : Math.max(base, wanted[k]);
    }
    Object.defineProperties(this, { _h: { value: handle }, _scopes: { value: [] }, _gone: { value: false, writable: true }, _lose: { value: null, writable: true } });
    this.label = desc.label || '';
    this.features = new Set(desc.requiredFeatures || []); this.limits = Object.freeze(limits); this.adapterInfo = adapter.info;
    this.lost = new Promise(resolve => { this._lose = (reason, message) => { if (!this._gone) { this._gone = true; devices.delete(ref); resolve(new GPUDeviceLostInfo(reason, message)); } }; });
    this.queue = new GPUQueue(this, 0, desc.defaultQueue && desc.defaultQueue.label);
    const ref = new WeakRef(this);
    devices.add(ref);
    this.onuncapturederror = null;
  }
  // ----- errors -----
  _report(kind, message) {
    if (this._gone) return;
    const error = new (ERRORS[kind] || GPUInternalError)(message);
    for (let i = this._scopes.length - 1; i >= 0; i--) if (this._scopes[i].filter === kind) { if (!this._scopes[i].error) this._scopes[i].error = error; return; }
    queueMicrotask(() => {
      const ev = new GPUUncapturedErrorEvent('uncapturederror', { error });
      const own = typeof this.onuncapturederror === 'function' && this.onuncapturederror(ev);
      if (this.dispatchEvent(ev) && own !== false && !ev.defaultPrevented) console.error(`[webgpu] ${error.constructor.name}: ${message}`);
    });
  }
  _check(e) { if (e) this._report(e[0], e[1]); }
  _take(Type, [handle, kind, message], desc) {
    if (kind) this._report(kind, message);
    return new Type(this, handle, Type === GPUBuffer || Type === GPUTexture || Type === GPUQuerySet ? desc : desc && desc.label);
  }
  // Create through a native op taking (device, ...head, descriptor, ...tail) with the descriptor last
  // for views and first otherwise.
  _make(Type, op, desc, ...rest) {
    if (this._gone) return this._take(Type, [0], desc || {});
    const json = describe(desc);
    const args = op === 'gpu_view' ? [rest[0], json] : desc === null ? rest : [json, ...rest];
    return this._take(Type, call(op, this._h, ...args), desc || {});
  }
  pushErrorScope(filter) {
    if (!ERRORS[filter]) throw new TypeError(`'${filter}' is not an error filter`);
    this._scopes.push({ filter, error: null });
  }
  popErrorScope() {
    if (this._gone) return Promise.resolve(null);
    const s = this._scopes.pop();
    return s ? Promise.resolve(s.error) : Promise.reject(new DOMException('popErrorScope: no error scope is active', 'OperationError'));
  }
  destroy() {
    if (this._gone) return;
    call('gpu_device_destroy', this._h);
    this._lose('destroyed', 'The device was destroyed');
  }
  // ----- resources -----
  createBuffer(desc) {
    if (!desc || desc.size === undefined || desc.usage === undefined) throw new TypeError('createBuffer: size and usage are required');
    if (desc.mappedAtCreation && desc.size % 4) throw new RangeError('createBuffer: a buffer mapped at creation must have a size that is a multiple of 4');
    return this._make(GPUBuffer, 'gpu_buffer', desc);
  }
  createTexture(desc) {
    if (!desc || desc.size === undefined || desc.usage === undefined) throw new TypeError('createTexture: size, format and usage are required');
    return this._make(GPUTexture, 'gpu_texture', desc);
  }
  createSampler(desc) { return this._make(GPUSampler, 'gpu_sampler', desc || {}); }
  createBindGroupLayout(desc) { return this._make(GPUBindGroupLayout, 'gpu_bind_group_layout', desc); }
  createPipelineLayout(desc) { return this._make(GPUPipelineLayout, 'gpu_pipeline_layout', desc); }
  createBindGroup(desc) { return this._make(GPUBindGroup, 'gpu_bind_group', desc); }
  createQuerySet(desc) { return this._make(GPUQuerySet, 'gpu_query_set', desc); }
  importExternalTexture() { fail('NotSupportedError', 'External textures are not supported'); }
  createShaderModule(desc) {
    if (!desc || desc.code === undefined) throw new TypeError('createShaderModule: code is required');
    const code = String(desc.code), made = this._gone ? [0] : call('gpu_shader', this._h, code, desc.label === undefined ? undefined : String(desc.label));
    const m = this._take(GPUShaderModule, made, desc);
    Object.defineProperty(m, '_info', { value: { code, messages: made[3] ? JSON.parse(made[3]) : [] } });
    return m;
  }
  createRenderPipeline(desc) { return this._make(GPURenderPipeline, 'gpu_render_pipeline', desc); }
  createComputePipeline(desc) { return this._make(GPUComputePipeline, 'gpu_compute_pipeline', desc); }
  // Compilation happens on this thread; failures reject instead of reaching the error scopes.
  _later(Type, op, desc) {
    try {
      const made = this._gone ? [0] : call(op, this._h, describe(desc));
      if (made[1]) return Promise.reject(new GPUPipelineError(made[2], { reason: made[1] === 'validation' ? 'validation' : 'internal' }));
      return Promise.resolve(this._take(Type, made, desc));
    } catch (e) { return Promise.reject(e); }
  }
  createRenderPipelineAsync(desc) { return this._later(GPURenderPipeline, 'gpu_render_pipeline', desc); }
  createComputePipelineAsync(desc) { return this._later(GPUComputePipeline, 'gpu_compute_pipeline', desc); }
  createCommandEncoder(desc) { return new GPUCommandEncoder(new Recorder(this), desc && desc.label); }
  createRenderBundleEncoder(desc) {
    if (!desc || !desc.colorFormats) throw new TypeError('createRenderBundleEncoder: colorFormats is required');
    return new GPURenderBundleEncoder(this, desc);
  }
}

class GPUAdapterInfo {}
class GPUAdapter {
  constructor(raw) {
    this.features = new Set(raw.features); this.limits = Object.freeze({ ...raw.limits }); this.isFallbackAdapter = raw.fallback;
    this.info = Object.freeze(Object.assign(new GPUAdapterInfo(), { vendor: raw.vendor, architecture: '', device: raw.device, description: raw.description, backend: raw.backend, type: raw.type, driver: raw.driver, isFallbackAdapter: raw.fallback }));
    Object.defineProperty(this, '_raw', { value: { supported: raw.limits, defaults: raw.defaults } });
  }
  async requestDevice(desc = {}) {
    const wanted = [...(desc.requiredFeatures || [])];
    for (const f of wanted) if (!this.features.has(f)) throw new TypeError(`requestDevice: the adapter does not support '${f}'`);
    for (const [k, v] of Object.entries(desc.requiredLimits || {})) {
      if (v === undefined) continue;
      const have = this.limits[k];
      if (have === undefined) fail('OperationError', `requestDevice: '${k}' is not a limit`);
      if (k.startsWith('min') ? v < have || (v & (v - 1)) : v > have) fail('OperationError', `requestDevice: ${k} ${v} is beyond the adapter's ${have}`);
    }
    return new GPUDevice(call('gpu_device', JSON.stringify(wanted)), this, desc);
  }
}
let waitingForAdapter = [];
class GPU {
  constructor() { this.wgslLanguageFeatures = new Set(['readonly_and_readwrite_storage_textures']); }
  requestAdapter(options) {
    const answer = () => {
      const raw = N('gpu_adapter');
      if (!raw) return undefined;
      const info = JSON.parse(raw);
      return options && options.forceFallbackAdapter && !info.fallback ? null : new GPUAdapter(info);
    };
    const now = answer();
    // Startup scripts of a headless session run before its device is ready.
    return now !== undefined ? Promise.resolve(now) : new Promise(resolve => waitingForAdapter.push(() => resolve(answer() || null)));
  }
  getPreferredCanvasFormat() { return 'bgra8unorm'; }
}

class GPUCanvasContext {
  constructor(canvas) { this.canvas = canvas; Object.defineProperties(this, { _config: { value: null, writable: true }, _now: { value: null, writable: true } }); }
  configure(config) {
    if (!config || !(config.device instanceof GPUDevice)) throw new TypeError('configure: a GPUDevice is required');
    if (config.colorSpace !== undefined && config.colorSpace !== 'srgb') throw new TypeError(`configure: colour space '${config.colorSpace}' is not supported`);
    if (config.toneMapping && config.toneMapping.mode && config.toneMapping.mode !== 'standard') throw new TypeError('configure: extended tone mapping is not supported');
    const { device, format, usage = 16, viewFormats = [], alphaMode = 'opaque' } = config;
    if (alphaMode !== 'opaque' && alphaMode !== 'premultiplied') throw new TypeError(`'${alphaMode}' is not a canvas alpha mode`);
    if (!device._gone) call('gpu_canvas_configure', device._h, this.canvas[ID], JSON.stringify({ format, usage, viewFormats: [...viewFormats], alphaMode }));
    this._config = { device, format, usage, viewFormats: [...viewFormats], colorSpace: 'srgb', toneMapping: { mode: 'standard' }, alphaMode }; this._now = null;
  }
  unconfigure() { this._config = this._now = null; N('gpu_canvas_unconfigure', this.canvas[ID]); }
  getConfiguration() { return this._config && { ...this._config }; }
  getCurrentTexture() {
    const c = this._config;
    if (!c) fail('InvalidStateError', 'getCurrentTexture: the context is not configured');
    if (this._now && N('gpu_alive', this._now._h)) return this._now;
    const desc = { label: 'canvas', size: [this.canvas.width, this.canvas.height], format: c.format, usage: c.usage };
    const made = c.device._gone ? [0] : call('gpu_canvas_texture', c.device._h, this.canvas[ID]);
    return this._now = c.device._take(GPUTexture, made, desc);
  }
  // The canvas changed size: its content is gone and the next texture has the new size.
  _resized() { const c = this._config; if (c) { N('gpu_canvas_unconfigure', this.canvas[ID]); this.configure(c); } }
}

function event(kind, data, reason) {
  if (kind === 'done') {
    for (let i = 0; i < data.length; i += 2) {
      const w = pending.get(data[i]);
      pending.delete(data[i]);
      if (w) data[i + 1] ? w.resolve() : w.reject();
    }
    return;
  }
  if (reason !== undefined) {
    const all = [...pending.values()];
    pending.clear();
    for (const ref of [...devices]) { const d = ref.deref(); if (d) d._lose('unknown', reason); }
    for (const w of all) w.resolve === w.reject ? 0 : w.reject(new DOMException(reason, 'AbortError'));
  }
  const list = waitingForAdapter;
  waitingForAdapter = [];
  for (const f of list) f();
}

const classes = {
  GPU, GPUAdapter, GPUAdapterInfo, GPUDevice, GPUBuffer, GPUTexture, GPUTextureView, GPUSampler, GPUBindGroupLayout, GPUBindGroup, GPUPipelineLayout, GPUShaderModule, GPUCompilationInfo,
  GPUComputePipeline, GPURenderPipeline, GPUCommandBuffer, GPUCommandEncoder, GPUComputePassEncoder, GPURenderPassEncoder, GPURenderBundle, GPURenderBundleEncoder, GPUQueue, GPUQuerySet,
  GPUCanvasContext, GPUDeviceLostInfo, GPUError, GPUValidationError, GPUOutOfMemoryError, GPUInternalError, GPUPipelineError, GPUUncapturedErrorEvent,
};
const gpu = new GPU();
