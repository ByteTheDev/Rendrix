// Rendrix Web Platform Expansion Prelude:
// Streams (ReadableStream/WritableStream/TransformStream), CompressionStream/DecompressionStream,
// MessageChannel/MessagePort, BroadcastChannel, URLPattern, PerformanceObserver, EventSource,
// full SubtleCrypto (backed by `ring`), and enhanced structuredClone / crypto.getRandomValues.

// ----- WHATWG Streams -------------------------------------------------------------------------

class CountQueuingStrategy {
  constructor({ highWaterMark } = {}) {
    if (highWaterMark === undefined) throw new TypeError('highWaterMark is required');
    this.highWaterMark = Number(highWaterMark);
  }
  size() { return 1; }
}

class ByteLengthQueuingStrategy {
  constructor({ highWaterMark } = {}) {
    if (highWaterMark === undefined) throw new TypeError('highWaterMark is required');
    this.highWaterMark = Number(highWaterMark);
  }
  size(chunk) { return chunk ? chunk.byteLength : 0; }
}

function __streamAbortErr(reason) {
  return reason !== undefined ? reason : new DOMException('The operation was aborted.', 'AbortError');
}

class ReadableStreamDefaultReader {
  constructor(stream) {
    if (!(stream instanceof ReadableStream)) throw new TypeError('Expected a ReadableStream');
    if (stream.locked) throw new TypeError('ReadableStream is locked to a reader');
    this._stream = stream;
    stream._reader = this;
    this._closedResolve = null; this._closedReject = null;
    this.closed = new Promise((res, rej) => { this._closedResolve = res; this._closedReject = rej; });
    if (stream._state === 'closed') this._closedResolve(undefined);
    else if (stream._state === 'errored') this._closedReject(stream._storedError);
  }
  read() {
    const s = this._stream;
    if (!s) return Promise.reject(new TypeError('Reader has been released'));
    if (s._queue.length > 0) {
      const entry = s._queue.shift();
      s._queueTotalSize = Math.max(0, s._queueTotalSize - entry.size);
      if (s._queue.length === 0 && s._controller._closeRequested) s._close();
      else s._maybePull();
      return Promise.resolve({ value: entry.value, done: false });
    }
    if (s._state === 'closed') return Promise.resolve({ value: undefined, done: true });
    if (s._state === 'errored') return Promise.reject(s._storedError);
    return new Promise((res, rej) => {
      s._readRequests.push({ res, rej });
      s._maybePull();
    });
  }
  cancel(reason) {
    const s = this._stream;
    if (!s) return Promise.reject(new TypeError('Reader has been released'));
    return s._cancel(reason);
  }
  releaseLock() {
    const s = this._stream;
    if (!s) return;
    while (s._readRequests.length) s._readRequests.shift().rej(new TypeError('Reader lock released'));
    s._reader = null;
    this._stream = null;
  }
}

class ReadableStreamDefaultController {
  constructor(stream, underlyingSource, strategy) {
    this._stream = stream;
    this._source = underlyingSource;
    this._strategySize = strategy && typeof strategy.size === 'function' ? strategy.size : () => 1;
    this._hwm = strategy && strategy.highWaterMark !== undefined ? Number(strategy.highWaterMark) : 1;
    this._closeRequested = false;
  }
  get desiredSize() {
    const s = this._stream;
    if (s._state === 'errored') return null;
    if (s._state === 'closed') return 0;
    return this._hwm - s._queueTotalSize;
  }
  enqueue(chunk) {
    const s = this._stream;
    if (s._state !== 'readable' || this._closeRequested) throw new TypeError('Cannot enqueue into a non-readable stream');
    if (s._readRequests.length > 0) {
      s._readRequests.shift().res({ value: chunk, done: false });
    } else {
      let sz = 1;
      try { sz = Number(this._strategySize(chunk)) || 0; } catch (e) { this.error(e); throw e; }
      s._queue.push({ value: chunk, size: sz });
      s._queueTotalSize += sz;
    }
  }
  close() {
    const s = this._stream;
    if (s._state !== 'readable' || this._closeRequested) return;
    this._closeRequested = true;
    if (s._queue.length === 0) s._close();
  }
  error(e) {
    this._stream._error(e);
  }
}

class ReadableStream {
  constructor(underlyingSource = {}, strategy = {}) {
    this._state = 'readable';
    this._storedError = undefined;
    this._queue = [];
    this._queueTotalSize = 0;
    this._readRequests = [];
    this._reader = null;
    this._pulling = false;
    this._pullAgain = false;
    this._source = underlyingSource || {};
    this._controller = new ReadableStreamDefaultController(this, this._source, strategy);
    if (typeof this._source.start === 'function') {
      try {
        Promise.resolve(this._source.start(this._controller)).then(
          () => this._maybePull(),
          e => this._error(e),
        );
      } catch (e) { this._error(e); }
    } else {
      this._maybePull();
    }
  }
  get locked() { return this._reader !== null; }
  _maybePull() {
    if (this._state !== 'readable' || this._controller._closeRequested) return;
    if (typeof this._source.pull !== 'function') return;
    const needPull = this._readRequests.length > 0 || (this._controller.desiredSize !== null && this._controller.desiredSize > 0);
    if (!needPull) return;
    if (this._pulling) { this._pullAgain = true; return; }
    this._pulling = true;
    Promise.resolve().then(() => {
      try { return this._source.pull(this._controller); } catch (e) { this._error(e); }
    }).then(() => {
      this._pulling = false;
      if (this._pullAgain) { this._pullAgain = false; this._maybePull(); }
    }, e => { this._pulling = false; this._error(e); });
  }
  _close() {
    if (this._state !== 'readable') return;
    this._state = 'closed';
    while (this._readRequests.length) this._readRequests.shift().res({ value: undefined, done: true });
    if (this._reader && this._reader._closedResolve) this._reader._closedResolve(undefined);
  }
  _error(e) {
    if (this._state !== 'readable') return;
    this._state = 'errored';
    this._storedError = e;
    this._queue.length = 0;
    this._queueTotalSize = 0;
    while (this._readRequests.length) this._readRequests.shift().rej(e);
    if (this._reader && this._reader._closedReject) this._reader._closedReject(e);
  }
  _cancel(reason) {
    if (this._state === 'closed') return Promise.resolve();
    if (this._state === 'errored') return Promise.reject(this._storedError);
    this._queue.length = 0;
    this._queueTotalSize = 0;
    this._close();
    if (typeof this._source.cancel === 'function') {
      try { return Promise.resolve(this._source.cancel(reason)).then(() => undefined); }
      catch (e) { return Promise.reject(e); }
    }
    return Promise.resolve();
  }
  getReader() { return new ReadableStreamDefaultReader(this); }
  cancel(reason) {
    if (this.locked) return Promise.reject(new TypeError('Cannot cancel a locked stream'));
    return this._cancel(reason);
  }
  tee() {
    const reader = this.getReader();
    let c1, c2, canceled1 = false, canceled2 = false, reading = false;
    const cancelBoth = reason => {
      if (canceled1 && canceled2) return reader.cancel(reason);
      return Promise.resolve();
    };
    const pull = () => {
      if (reading) return Promise.resolve();
      reading = true;
      return reader.read().then(({ value, done }) => {
        reading = false;
        if (done) {
          if (!canceled1) c1.close();
          if (!canceled2) c2.close();
          return;
        }
        if (!canceled1) c1.enqueue(value);
        if (!canceled2) c2.enqueue(value);
      }, e => {
        reading = false;
        if (!canceled1) c1.error(e);
        if (!canceled2) c2.error(e);
      });
    };
    const s1 = new ReadableStream({
      start(c) { c1 = c; },
      pull,
      cancel(r) { canceled1 = true; return cancelBoth(r); },
    });
    const s2 = new ReadableStream({
      start(c) { c2 = c; },
      pull,
      cancel(r) { canceled2 = true; return cancelBoth(r); },
    });
    return [s1, s2];
  }
  pipeThrough(transform, options) {
    if (!transform || !transform.writable || !transform.readable) throw new TypeError('pipeThrough requires a TransformStream-like object');
    this.pipeTo(transform.writable, options).catch(() => {});
    return transform.readable;
  }
  pipeTo(dest, options = {}) {
    const preventClose = !!options.preventClose;
    const preventAbort = !!options.preventAbort;
    const preventCancel = !!options.preventCancel;
    const signal = options.signal;
    const reader = this.getReader();
    const writer = dest.getWriter();
    let aborted = false;
    const onAbort = () => {
      aborted = true;
      const err = __streamAbortErr(signal.reason);
      if (!preventAbort) writer.abort(err).catch(() => {});
      if (!preventCancel) reader.cancel(err).catch(() => {});
    };
    if (signal) {
      if (signal.aborted) { onAbort(); return Promise.reject(__streamAbortErr(signal.reason)); }
      signal.addEventListener('abort', onAbort, { once: true });
    }
    const pump = () => {
      if (aborted) return Promise.reject(__streamAbortErr(signal && signal.reason));
      return reader.read().then(({ value, done }) => {
        if (done) {
          if (!preventClose) return writer.close();
          return undefined;
        }
        return writer.ready.then(() => writer.write(value)).then(pump);
      });
    };
    return pump().catch(e => {
      if (!preventAbort) writer.abort(e).catch(() => {});
      if (!preventCancel) reader.cancel(e).catch(() => {});
      throw e;
    }).finally(() => {
      if (signal) signal.removeEventListener('abort', onAbort);
      try { reader.releaseLock(); } catch (_) {}
      try { writer.releaseLock(); } catch (_) {}
    });
  }
  [Symbol.asyncIterator]({ preventCancel } = {}) {
    const reader = this.getReader();
    return {
      next() {
        return reader.read().then(res => {
          if (res.done) reader.releaseLock();
          return res;
        });
      },
      return() {
        const p = preventCancel ? Promise.resolve() : reader.cancel();
        reader.releaseLock();
        return p.then(() => ({ value: undefined, done: true }));
      },
      [Symbol.asyncIterator]() { return this; },
    };
  }
  static from(asyncIterable) {
    let it;
    return new ReadableStream({
      start() {
        it = asyncIterable[Symbol.asyncIterator] ? asyncIterable[Symbol.asyncIterator]() : asyncIterable[Symbol.iterator]();
      },
      pull(controller) {
        return Promise.resolve(it.next()).then(({ value, done }) => {
          if (done) controller.close();
          else controller.enqueue(value);
        });
      },
      cancel(reason) {
        if (it && typeof it.return === 'function') return it.return(reason);
      },
    });
  }
}

class WritableStreamDefaultWriter {
  constructor(stream) {
    if (!(stream instanceof WritableStream)) throw new TypeError('Expected a WritableStream');
    if (stream.locked) throw new TypeError('WritableStream is locked to a writer');
    this._stream = stream;
    stream._writer = this;
    this.closed = new Promise((res, rej) => { this._closedRes = res; this._closedRej = rej; });
    this.ready = Promise.resolve();
    if (stream._state === 'closed') this._closedRes(undefined);
    else if (stream._state === 'errored') this._closedRej(stream._storedError);
  }
  get desiredSize() {
    const s = this._stream;
    if (!s || s._state !== 'writable') return null;
    return s._controller._hwm - s._inFlight;
  }
  write(chunk) {
    if (!this._stream) return Promise.reject(new TypeError('Writer has been released'));
    return this._stream._write(chunk);
  }
  close() {
    if (!this._stream) return Promise.reject(new TypeError('Writer has been released'));
    return this._stream._close();
  }
  abort(reason) {
    if (!this._stream) return Promise.reject(new TypeError('Writer has been released'));
    return this._stream._abort(reason);
  }
  releaseLock() {
    if (!this._stream) return;
    this._stream._writer = null;
    this._stream = null;
  }
}

class WritableStreamDefaultController {
  constructor(stream, strategy) {
    this._stream = stream;
    this._hwm = strategy && strategy.highWaterMark !== undefined ? Number(strategy.highWaterMark) : 1;
    this._size = strategy && typeof strategy.size === 'function' ? strategy.size : () => 1;
  }
  error(e) { this._stream._error(e); }
}

class WritableStream {
  constructor(underlyingSink = {}, strategy = {}) {
    this._sink = underlyingSink || {};
    this._state = 'writable';
    this._storedError = undefined;
    this._writer = null;
    this._inFlight = 0;
    this._queue = Promise.resolve();
    this._controller = new WritableStreamDefaultController(this, strategy);
    this._started = typeof this._sink.start === 'function'
      ? Promise.resolve().then(() => this._sink.start(this._controller))
      : Promise.resolve();
    this._started.catch(e => this._error(e));
  }
  get locked() { return this._writer !== null; }
  _write(chunk) {
    if (this._state === 'errored') return Promise.reject(this._storedError);
    if (this._state !== 'writable') return Promise.reject(new TypeError('WritableStream is closed'));
    let sz = 1;
    try { sz = Number(this._controller._size(chunk)) || 0; } catch (e) { this._error(e); return Promise.reject(e); }
    this._inFlight += sz;
    const p = this._queue.then(() => this._started).then(() => {
      if (this._state === 'errored') throw this._storedError;
      if (typeof this._sink.write === 'function') return this._sink.write(chunk, this._controller);
    }).then(() => {
      this._inFlight = Math.max(0, this._inFlight - sz);
    }, e => {
      this._inFlight = Math.max(0, this._inFlight - sz);
      this._error(e);
      throw e;
    });
    this._queue = p.catch(() => {});
    return p;
  }
  _close() {
    if (this._state === 'errored') return Promise.reject(this._storedError);
    if (this._state === 'closed') return Promise.resolve();
    this._state = 'closing';
    return this._queue.then(() => this._started).then(() => {
      if (typeof this._sink.close === 'function') return this._sink.close(this._controller);
    }).then(() => {
      this._state = 'closed';
      if (this._writer) this._writer._closedRes(undefined);
    }, e => { this._error(e); throw e; });
  }
  _error(e) {
    if (this._state === 'errored') return;
    this._state = 'errored';
    this._storedError = e;
    if (this._writer) this._writer._closedRej(e);
  }
  _abort(reason) {
    if (this._state === 'closed') return Promise.resolve();
    this._error(reason);
    if (typeof this._sink.abort === 'function') {
      try { return Promise.resolve(this._sink.abort(reason)).then(() => undefined); }
      catch (e) { return Promise.reject(e); }
    }
    return Promise.resolve();
  }
  getWriter() { return new WritableStreamDefaultWriter(this); }
  close() {
    if (this.locked) return Promise.reject(new TypeError('Cannot close a locked stream'));
    return this._close();
  }
  abort(reason) {
    if (this.locked) return Promise.reject(new TypeError('Cannot abort a locked stream'));
    return this._abort(reason);
  }
}

class TransformStream {
  constructor(transformer = {}, writableStrategy = {}, readableStrategy = {}) {
    const t = transformer || {};
    let rc;
    const tc = {
      get desiredSize() { return rc ? rc.desiredSize : 0; },
      enqueue(chunk) { rc.enqueue(chunk); },
      error(e) { rc.error(e); },
      terminate() { rc.close(); },
    };
    this.readable = new ReadableStream({
      start(c) { rc = c; },
    }, readableStrategy);
    this.writable = new WritableStream({
      start() {
        if (typeof t.start === 'function') return t.start(tc);
      },
      write(chunk) {
        if (typeof t.transform === 'function') return t.transform(chunk, tc);
        tc.enqueue(chunk);
      },
      close() {
        return Promise.resolve(typeof t.flush === 'function' ? t.flush(tc) : undefined).then(() => rc.close());
      },
      abort(reason) { rc.error(reason); },
    }, writableStrategy);
  }
}

// ----- CompressionStream / DecompressionStream (backed by flate2) -----------------------------

function __chunkToBytes(chunk) {
  if (chunk instanceof Uint8Array) return chunk;
  if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
  if (ArrayBuffer.isView(chunk)) return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
  throw new TypeError('Stream chunk must be a BufferSource');
}

function __concatBytes(parts) {
  const total = parts.reduce((n, p) => n + p.byteLength, 0);
  const out = new Uint8Array(total);
  let off = 0;
  for (const p of parts) { out.set(p, off); off += p.byteLength; }
  return out;
}

class CompressionStream extends TransformStream {
  constructor(format) {
    const fmt = String(format || '').toLowerCase();
    if (fmt !== 'gzip' && fmt !== 'deflate' && fmt !== 'deflate-raw') {
      throw new TypeError(`Unsupported compression format: ${format}`);
    }
    const chunks = [];
    super({
      transform(chunk) { chunks.push(__chunkToBytes(chunk)); },
      flush(controller) {
        const out = b64ToBytes(N('compress_encode', fmt, bytesToB64(__concatBytes(chunks))));
        if (out.byteLength > 0) controller.enqueue(out);
      },
    });
    this.format = fmt;
  }
}

class DecompressionStream extends TransformStream {
  constructor(format) {
    const fmt = String(format || '').toLowerCase();
    if (fmt !== 'gzip' && fmt !== 'deflate' && fmt !== 'deflate-raw') {
      throw new TypeError(`Unsupported compression format: ${format}`);
    }
    const chunks = [];
    super({
      transform(chunk) { chunks.push(__chunkToBytes(chunk)); },
      flush(controller) {
        const out = b64ToBytes(N('compress_decode', fmt, bytesToB64(__concatBytes(chunks))));
        if (out.byteLength > 0) controller.enqueue(out);
      },
    });
    this.format = fmt;
  }
}

// ----- MessageChannel / MessagePort / BroadcastChannel ----------------------------------------

function __detachTransferables(transfer) {
  if (!Array.isArray(transfer)) return;
  for (const item of transfer) {
    if (item instanceof ArrayBuffer && typeof item.transfer === 'function') {
      try { item.transfer(); } catch (_) {}
    }
  }
}

class MessagePort extends EventTarget {
  constructor() {
    super();
    this._peer = null;
    this._closed = false;
    this._started = false;
    this._queue = [];
    this._onmessage = null;
    this.onmessageerror = null;
  }
  get onmessage() { return this._onmessage; }
  set onmessage(fn) {
    this._onmessage = fn;
    if (typeof fn === 'function') this.start();
  }
  start() {
    if (this._started || this._closed) return;
    this._started = true;
    const pending = this._queue.splice(0);
    for (const ev of pending) this._deliver(ev);
  }
  close() {
    this._closed = true;
    this._queue.length = 0;
  }
  _deliver(ev) {
    if (this._closed) return;
    if (typeof this._onmessage === 'function') {
      try { this._onmessage.call(this, ev); } catch (e) { reportError(e); }
    }
    this.dispatchEvent(ev);
  }
  postMessage(message, transferOrOpts) {
    if (this._closed || !this._peer || this._peer._closed) return;
    const transfer = Array.isArray(transferOrOpts) ? transferOrOpts : (transferOrOpts && transferOrOpts.transfer);
    const cloned = structuredCloneImpl(message);
    if (transfer) __detachTransferables(transfer);
    const peer = this._peer;
    queueMicrotask(() => {
      if (peer._closed) return;
      const ev = new MessageEvent('message', { data: cloned, origin: locationObj.origin });
      if (peer._started) peer._deliver(ev);
      else peer._queue.push(ev);
    });
  }
}

class MessageChannel {
  constructor() {
    this.port1 = new MessagePort();
    this.port2 = new MessagePort();
    this.port1._peer = this.port2;
    this.port2._peer = this.port1;
  }
}

const __broadcastChannels = new Map(); // name -> Set<BroadcastChannel>

class BroadcastChannel extends EventTarget {
  constructor(name) {
    super();
    this.name = String(name);
    this._closed = false;
    this.onmessage = null;
    this.onmessageerror = null;
    let set = __broadcastChannels.get(this.name);
    if (!set) { set = new Set(); __broadcastChannels.set(this.name, set); }
    set.add(this);
  }
  postMessage(message) {
    if (this._closed) throw new DOMException('BroadcastChannel is closed', 'InvalidStateError');
    const set = __broadcastChannels.get(this.name);
    if (!set) return;
    const payload = structuredCloneImpl(message);
    const targets = [...set].filter(ch => ch !== this && !ch._closed);
    for (const ch of targets) {
      queueMicrotask(() => {
        if (ch._closed) return;
        const ev = new MessageEvent('message', { data: structuredCloneImpl(payload), origin: locationObj.origin });
        if (typeof ch.onmessage === 'function') {
          try { ch.onmessage.call(ch, ev); } catch (e) { reportError(e); }
        }
        ch.dispatchEvent(ev);
      });
    }
  }
  close() {
    this._closed = true;
    const set = __broadcastChannels.get(this.name);
    if (set) { set.delete(this); if (set.size === 0) __broadcastChannels.delete(this.name); }
  }
}

// ----- URLPattern -----------------------------------------------------------------------------

function __escapeRegex(s) { return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'); }

function __compilePatternPart(pattern, isPath = false) {
  const names = [];
  if (pattern === undefined || pattern === null || pattern === '*') {
    names.push('0');
    return { regex: /^(.*)$/, names, input: pattern ?? '*' };
  }
  let src = '';
  let i = 0;
  let anon = 0;
  const s = String(pattern);
  while (i < s.length) {
    const ch = s[i];
    if (ch === '\\' && i + 1 < s.length) {
      src += __escapeRegex(s[i + 1]);
      i += 2;
    } else if (ch === ':') {
      i++;
      let name = '';
      while (i < s.length && /[a-zA-Z0-9_$]/.test(s[i])) name += s[i++];
      if (!name) name = String(anon++);
      let group = isPath ? '([^/]+)' : '([^.?&=#]+)';
      if (s[i] === '(') {
        let depth = 1, j = i + 1;
        while (j < s.length && depth > 0) { if (s[j] === '(') depth++; else if (s[j] === ')') depth--; j++; }
        group = '(' + s.slice(i + 1, j - 1) + ')';
        i = j;
      }
      let mod = '';
      if (s[i] === '?' || s[i] === '+' || s[i] === '*') mod = s[i++];
      names.push(name);
      src += mod === '?' ? `(?:${group})?` : mod === '+' ? `(${group.slice(1, -1)}(?:/${group.slice(1, -1)})*)` : mod === '*' ? `(?:${group})*` : group;
    } else if (ch === '*') {
      names.push(String(anon++));
      src += '(.*)';
      i++;
    } else if (ch === '(') {
      let depth = 1, j = i + 1;
      while (j < s.length && depth > 0) { if (s[j] === '(') depth++; else if (s[j] === ')') depth--; j++; }
      names.push(String(anon++));
      src += '(' + s.slice(i + 1, j - 1) + ')';
      i = j;
    } else {
      src += __escapeRegex(ch);
      i++;
    }
  }
  return { regex: new RegExp('^' + src + '$'), names, input: s };
}

class URLPattern {
  constructor(input = {}, baseURL) {
    let init = {};
    if (typeof input === 'string') {
      const m = /^([a-zA-Z*][a-zA-Z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(?:\?([^#]*))?(?:#(.*))?$/.exec(input);
      if (m) {
        init.protocol = m[1];
        const hp = m[2];
        const colon = hp.lastIndexOf(':');
        if (colon >= 0 && !hp.endsWith(']')) { init.hostname = hp.slice(0, colon); init.port = hp.slice(colon + 1); }
        else init.hostname = hp;
        init.pathname = m[3] || '/';
        if (m[4] !== undefined) init.search = m[4];
        if (m[5] !== undefined) init.hash = m[5];
      } else if (baseURL) {
        const u = new URL(input, baseURL);
        init = { protocol: u.protocol.slice(0, -1), hostname: u.hostname, port: u.port, pathname: u.pathname, search: u.search.slice(1), hash: u.hash.slice(1) };
      } else {
        init.pathname = input;
      }
    } else {
      init = { ...input };
      if (baseURL && init.baseURL === undefined) init.baseURL = baseURL;
    }
    this._parts = {
      protocol: __compilePatternPart(init.protocol ?? '*'),
      username: __compilePatternPart(init.username ?? '*'),
      password: __compilePatternPart(init.password ?? '*'),
      hostname: __compilePatternPart(init.hostname ?? '*'),
      port: __compilePatternPart(init.port ?? '*'),
      pathname: __compilePatternPart(init.pathname ?? '*', true),
      search: __compilePatternPart(init.search ?? '*'),
      hash: __compilePatternPart(init.hash ?? '*'),
    };
    for (const k of Object.keys(this._parts)) this[k] = this._parts[k].input;
    this.hasRegExpGroups = Object.values(this._parts).some(p => /\(.*\)/.test(p.input));
  }
  exec(input = '', baseURL) {
    let u;
    if (typeof input === 'string') {
      try { u = new URL(input, baseURL || locationObj.href); } catch (_) { return null; }
    } else if (input && typeof input === 'object') {
      try { u = new URL(input.pathname || '/', `${input.protocol || 'https'}://${input.hostname || 'localhost'}${input.port ? ':' + input.port : ''}`); }
      catch (_) { return null; }
    } else { return null; }
    const vals = {
      protocol: u.protocol.replace(/:$/, ''),
      username: u.username,
      password: u.password,
      hostname: u.hostname,
      port: u.port,
      pathname: u.pathname,
      search: u.search.replace(/^\?/, ''),
      hash: u.hash.replace(/^#/, ''),
    };
    const result = { inputs: baseURL ? [input, baseURL] : [input] };
    for (const k of Object.keys(this._parts)) {
      const part = this._parts[k];
      const m = part.regex.exec(vals[k]);
      if (!m) return null;
      const groups = {};
      for (let i = 0; i < part.names.length; i++) groups[part.names[i]] = m[i + 1];
      result[k] = { input: vals[k], groups };
    }
    return result;
  }
  test(input, baseURL) { return this.exec(input, baseURL) !== null; }
}

// ----- PerformanceObserver & User Timing ------------------------------------------------------

const __perfEntries = [];
const __perfObservers = new Set();

class PerformanceEntry {
  constructor(name, entryType, startTime, duration = 0) {
    this.name = String(name);
    this.entryType = String(entryType);
    this.startTime = Number(startTime);
    this.duration = Number(duration);
  }
  toJSON() { return { name: this.name, entryType: this.entryType, startTime: this.startTime, duration: this.duration }; }
}
class PerformanceMark extends PerformanceEntry {
  constructor(name, opts = {}) {
    super(name, 'mark', opts.startTime !== undefined ? opts.startTime : performanceObj.now(), 0);
    this.detail = opts.detail !== undefined ? structuredCloneImpl(opts.detail) : null;
  }
}
class PerformanceMeasure extends PerformanceEntry {
  constructor(name, startTime, duration, detail = null) {
    super(name, 'measure', startTime, duration);
    this.detail = detail !== undefined ? structuredCloneImpl(detail) : null;
  }
}

function __emitPerfEntry(entry) {
  __perfEntries.push(entry);
  if (__perfEntries.length > 5000) __perfEntries.splice(0, 1000);
  for (const obs of __perfObservers) obs._enqueue(entry);
}

class PerformanceObserverEntryList {
  constructor(entries) { this._entries = entries; }
  getEntries() { return this._entries.slice(); }
  getEntriesByType(t) { return this._entries.filter(e => e.entryType === t); }
  getEntriesByName(n, t) { return this._entries.filter(e => e.name === n && (!t || e.entryType === t)); }
}

class PerformanceObserver {
  constructor(callback) {
    if (typeof callback !== 'function') throw new TypeError('PerformanceObserver requires a callback');
    this._cb = callback;
    this._types = new Set();
    this._buffer = [];
    this._scheduled = false;
  }
  static get supportedEntryTypes() { return ['mark', 'measure', 'resource', 'longtask']; }
  observe(opts = {}) {
    if (opts.type) this._types.add(String(opts.type));
    if (Array.isArray(opts.entryTypes)) for (const t of opts.entryTypes) this._types.add(String(t));
    if (this._types.size === 0) throw new TypeError('observe() requires type or entryTypes');
    __perfObservers.add(this);
    if (opts.buffered) {
      for (const e of __perfEntries) if (this._types.has(e.entryType)) this._enqueue(e);
    }
  }
  _enqueue(entry) {
    if (!this._types.has(entry.entryType)) return;
    this._buffer.push(entry);
    if (!this._scheduled) {
      this._scheduled = true;
      queueMicrotask(() => {
        this._scheduled = false;
        const list = this._buffer.splice(0);
        if (list.length) this._cb(new PerformanceObserverEntryList(list), this);
      });
    }
  }
  takeRecords() { return this._buffer.splice(0); }
  disconnect() { __perfObservers.delete(this); this._types.clear(); this._buffer.length = 0; }
}

performanceObj.mark = (name, opts) => {
  const m = new PerformanceMark(name, opts);
  __emitPerfEntry(m);
  return m;
};
performanceObj.measure = (name, startOrOpts, endMark) => {
  let start = 0, end = performanceObj.now(), detail = null;
  if (typeof startOrOpts === 'object' && startOrOpts !== null) {
    detail = startOrOpts.detail ?? null;
    if (startOrOpts.start !== undefined) {
      start = typeof startOrOpts.start === 'number' ? startOrOpts.start : (__perfEntries.findLast(e => e.entryType === 'mark' && e.name === startOrOpts.start)?.startTime ?? 0);
    }
    if (startOrOpts.end !== undefined) {
      end = typeof startOrOpts.end === 'number' ? startOrOpts.end : (__perfEntries.findLast(e => e.entryType === 'mark' && e.name === startOrOpts.end)?.startTime ?? end);
    } else if (startOrOpts.duration !== undefined) {
      end = start + Number(startOrOpts.duration);
    }
  } else {
    if (typeof startOrOpts === 'string') {
      const m = __perfEntries.findLast(e => e.entryType === 'mark' && e.name === startOrOpts);
      if (m) start = m.startTime;
    }
    if (typeof endMark === 'string') {
      const m = __perfEntries.findLast(e => e.entryType === 'mark' && e.name === endMark);
      if (m) end = m.startTime;
    }
  }
  const entry = new PerformanceMeasure(name, start, end - start, detail);
  __emitPerfEntry(entry);
  return entry;
};
performanceObj.getEntries = () => __perfEntries.slice();
performanceObj.getEntriesByType = t => __perfEntries.filter(e => e.entryType === t);
performanceObj.getEntriesByName = (n, t) => __perfEntries.filter(e => e.name === n && (!t || e.entryType === t));
performanceObj.clearMarks = name => {
  for (let i = __perfEntries.length - 1; i >= 0; i--) if (__perfEntries[i].entryType === 'mark' && (!name || __perfEntries[i].name === name)) __perfEntries.splice(i, 1);
};
performanceObj.clearMeasures = name => {
  for (let i = __perfEntries.length - 1; i >= 0; i--) if (__perfEntries[i].entryType === 'measure' && (!name || __perfEntries[i].name === name)) __perfEntries.splice(i, 1);
};

// ----- Full SubtleCrypto (backed by `ring`) ---------------------------------------------------

function __bufBytes(data, label) {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError(`${label}: expected BufferSource`);
}

function __algObj(alg) {
  return typeof alg === 'string' ? { name: alg } : { ...(alg || {}) };
}

function __algWithB64(alg) {
  const out = __algObj(alg);
  if (out.hash && typeof out.hash === 'object') out.hash = out.hash.name;
  for (const field of ['iv', 'additionalData', 'salt', 'info']) {
    if (out[field] !== undefined && (out[field] instanceof ArrayBuffer || ArrayBuffer.isView(out[field]))) {
      out[field] = bytesToB64(__bufBytes(out[field], field));
    }
  }
  return out;
}

class CryptoKey {
  constructor(meta) {
    this._id = meta.id;
    this.type = meta.type;
    this.extractable = !!meta.extractable;
    this.algorithm = Object.freeze(meta.algorithm);
    this.usages = Object.freeze(Array.isArray(meta.usages) ? meta.usages.slice() : []);
  }
}

cryptoObj.getRandomValues = function getRandomValues(arr) {
  if (!ArrayBuffer.isView(arr) || arr instanceof DataView || arr instanceof Float32Array || arr instanceof Float64Array) {
    throw new TypeError('crypto.getRandomValues: expected an integer TypedArray');
  }
  if (arr.byteLength > 65536) throw new DOMException('Quota exceeded (max 65536 bytes)', 'QuotaExceededError');
  const target = new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength);
  if (target.byteLength > 0) {
    const out = b64ToBytes(N('crypto_random_bytes', target.byteLength));
    target.set(out);
  }
  return arr;
};

Object.assign(cryptoObj.subtle, {
  generateKey(algorithm, extractable, keyUsages) {
    return new Promise((res, rej) => {
      try {
        const raw = JSON.parse(N('crypto_generate_key', JSON.stringify(__algWithB64(algorithm)), !!extractable, JSON.stringify([...keyUsages])));
        if (raw.privateKey && raw.publicKey) res({ privateKey: new CryptoKey(raw.privateKey), publicKey: new CryptoKey(raw.publicKey) });
        else res(new CryptoKey(raw));
      } catch (e) { rej(e); }
    });
  },
  importKey(format, keyData, algorithm, extractable, keyUsages) {
    return new Promise((res, rej) => {
      try {
        const bytes = format === 'jwk' ? new TextEncoder().encode(JSON.stringify(keyData)) : __bufBytes(keyData, 'importKey');
        const meta = JSON.parse(N('crypto_import_key', String(format), bytesToB64(bytes), JSON.stringify(__algWithB64(algorithm)), !!extractable, JSON.stringify([...keyUsages])));
        res(new CryptoKey(meta));
      } catch (e) { rej(e); }
    });
  },
  exportKey(format, key) {
    return new Promise((res, rej) => {
      try {
        if (!(key instanceof CryptoKey)) throw new TypeError('exportKey: expected CryptoKey');
        const out = JSON.parse(N('crypto_export_key', String(format), key._id));
        if (out.kind === 'jwk') res(out.data);
        else res(b64ToBytes(out.data).buffer);
      } catch (e) { rej(e); }
    });
  },
  sign(algorithm, key, data) {
    return new Promise((res, rej) => {
      try {
        if (!(key instanceof CryptoKey)) throw new TypeError('sign: expected CryptoKey');
        const sig = b64ToBytes(N('crypto_sign', JSON.stringify(__algWithB64(algorithm)), key._id, bytesToB64(__bufBytes(data, 'sign'))));
        res(sig.buffer);
      } catch (e) { rej(e); }
    });
  },
  verify(algorithm, key, signature, data) {
    return new Promise((res, rej) => {
      try {
        if (!(key instanceof CryptoKey)) throw new TypeError('verify: expected CryptoKey');
        res(!!N('crypto_verify', JSON.stringify(__algWithB64(algorithm)), key._id, bytesToB64(__bufBytes(signature, 'verify')), bytesToB64(__bufBytes(data, 'verify'))));
      } catch (e) { rej(e); }
    });
  },
  encrypt(algorithm, key, data) {
    return new Promise((res, rej) => {
      try {
        if (!(key instanceof CryptoKey)) throw new TypeError('encrypt: expected CryptoKey');
        const ct = b64ToBytes(N('crypto_encrypt', JSON.stringify(__algWithB64(algorithm)), key._id, bytesToB64(__bufBytes(data, 'encrypt'))));
        res(ct.buffer);
      } catch (e) { rej(e); }
    });
  },
  decrypt(algorithm, key, data) {
    return new Promise((res, rej) => {
      try {
        if (!(key instanceof CryptoKey)) throw new TypeError('decrypt: expected CryptoKey');
        const pt = b64ToBytes(N('crypto_decrypt', JSON.stringify(__algWithB64(algorithm)), key._id, bytesToB64(__bufBytes(data, 'decrypt'))));
        res(pt.buffer);
      } catch (e) { rej(e); }
    });
  },
  deriveBits(algorithm, baseKey, length) {
    return new Promise((res, rej) => {
      try {
        if (!(baseKey instanceof CryptoKey)) throw new TypeError('deriveBits: expected CryptoKey');
        const out = b64ToBytes(N('crypto_derive_bits', JSON.stringify(__algWithB64(algorithm)), baseKey._id, Number(length)));
        res(out.buffer);
      } catch (e) { rej(e); }
    });
  },
  deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
    const dk = __algObj(derivedKeyType);
    const len = dk.length || 256;
    return this.deriveBits(algorithm, baseKey, len).then(bits => this.importKey('raw', bits, dk, extractable, keyUsages));
  },
  wrapKey(format, key, wrappingKey, wrapAlgorithm) {
    return this.exportKey(format, key).then(exported => {
      const bytes = format === 'jwk' ? new TextEncoder().encode(JSON.stringify(exported)) : exported;
      return this.encrypt(wrapAlgorithm, wrappingKey, bytes);
    });
  },
  unwrapKey(format, wrappedKey, unwrappingKey, unwrapAlgorithm, unwrappedKeyAlgorithm, extractable, keyUsages) {
    return this.decrypt(unwrapAlgorithm, unwrappingKey, wrappedKey).then(raw => {
      const data = format === 'jwk' ? JSON.parse(new TextDecoder().decode(raw)) : raw;
      return this.importKey(format, data, unwrappedKeyAlgorithm, extractable, keyUsages);
    });
  },
});

// ----- Enhanced structuredClone with { transfer } --------------------------------------------

const __baseStructuredClone = structuredCloneImpl;
function __enhancedStructuredClone(value, options) {
  let cloned;
  if (value instanceof DataView) cloned = new DataView(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
  else if (value instanceof Blob) cloned = value instanceof File ? new File([value._bytes], value.name, { type: value.type, lastModified: value.lastModified }) : new Blob([value._bytes], { type: value.type });
  else if (value instanceof URL) cloned = new URL(value.href);
  else if (value instanceof URLSearchParams) cloned = new URLSearchParams(value.toString());
  else cloned = __baseStructuredClone(value);
  if (options && Array.isArray(options.transfer)) __detachTransferables(options.transfer);
  return cloned;
}

// ----- EventSource (Server-Sent Events) -------------------------------------------------------

class EventSource extends EventTarget {
  static CONNECTING = 0; static OPEN = 1; static CLOSED = 2;
  get CONNECTING() { return 0; } get OPEN() { return 1; } get CLOSED() { return 2; }
  constructor(url, init = {}) {
    super();
    this.url = new URL(String(url), locationObj.href).href;
    this.withCredentials = !!init.withCredentials;
    this.readyState = 0;
    this.onopen = null; this.onmessage = null; this.onerror = null;
    this._lastEventId = '';
    this._retryMs = 3000;
    this._closed = false;
    this._abort = null;
    this._timer = null;
    this._connect();
  }
  _connect() {
    if (this._closed) return;
    this.readyState = 0;
    this._abort = new AbortController();
    const headers = { Accept: 'text/event-stream' };
    if (this._lastEventId) headers['Last-Event-ID'] = this._lastEventId;
    fetch(this.url, { headers, signal: this._abort.signal }).then(async resp => {
      if (this._closed) return;
      if (!resp.ok) throw new Error(`EventSource failed with HTTP ${resp.status}`);
      this.readyState = 1;
      const openEv = new Event('open');
      if (typeof this.onopen === 'function') this.onopen(openEv);
      this.dispatchEvent(openEv);
      const text = await resp.text();
      this._parseSSE(text);
      if (!this._closed) {
        this.readyState = 0;
        this._timer = setTimeout(() => this._connect(), this._retryMs);
      }
    }).catch(() => {
      if (this._closed) return;
      this.readyState = 0;
      const ev = new Event('error');
      if (typeof this.onerror === 'function') this.onerror(ev);
      this.dispatchEvent(ev);
    });
  }
  _parseSSE(text) {
    let data = [], eventName = 'message', id = this._lastEventId;
    const flush = () => {
      if (!data.length) { eventName = 'message'; return; }
      this._lastEventId = id;
      const ev = new MessageEvent(eventName, { data: data.join('\n'), origin: new URL(this.url).origin, lastEventId: id });
      if (eventName === 'message' && typeof this.onmessage === 'function') this.onmessage(ev);
      this.dispatchEvent(ev);
      data = []; eventName = 'message';
    };
    for (const rawLine of String(text).split(/\r\n|\r|\n/)) {
      if (rawLine === '') { flush(); continue; }
      if (rawLine.startsWith(':')) continue;
      const idx = rawLine.indexOf(':');
      const field = idx < 0 ? rawLine : rawLine.slice(0, idx);
      let val = idx < 0 ? '' : rawLine.slice(idx + 1);
      if (val.startsWith(' ')) val = val.slice(1);
      if (field === 'data') data.push(val);
      else if (field === 'event') eventName = val || 'message';
      else if (field === 'id' && !val.includes('\0')) id = val;
      else if (field === 'retry' && /^\d+$/.test(val)) this._retryMs = Number(val);
    }
    flush();
  }
  close() {
    this._closed = true;
    this.readyState = 2;
    if (this._timer) { clearTimeout(this._timer); this._timer = null; }
    if (this._abort) { this._abort.abort(); this._abort = null; }
  }
}

for (const [k, v] of Object.entries({
  ReadableStream, WritableStream, TransformStream,
  ReadableStreamDefaultReader, WritableStreamDefaultWriter,
  CountQueuingStrategy, ByteLengthQueuingStrategy,
  CompressionStream, DecompressionStream,
  MessageChannel, MessagePort, BroadcastChannel,
  URLPattern,
  PerformanceObserver, PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformanceObserverEntryList,
  CryptoKey, EventSource,
  structuredClone: __enhancedStructuredClone,
})) define(k, v);
