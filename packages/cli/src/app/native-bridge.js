// Included verbatim in each generated ES module. Only JS owns listeners and timers.
function call(index, args, binary, background) {
  let bytes = null;
  if (binary >= 0) {
    const value = args[binary];
    if (value instanceof ArrayBuffer) bytes = value;
    else if (ArrayBuffer.isView(value)) {
      bytes = value.byteOffset === 0 && value.byteLength === value.buffer.byteLength
        ? value.buffer : value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength);
    } else throw new TypeError('Expected ArrayBuffer or typed array');
    args[binary] = null;
  }
  function unwrap([kind, data]) {
    if (kind === 2) throw Object.assign(new Error(data.message), { code: data.code });
    return kind === 1 ? new Uint8Array(data) : data;
  }
  const begin = () => bridge('call', index, JSON.stringify(args), bytes);
  if (!background) return unwrap(begin());
  let id, done = false;
  const listeners = new Set();
  const promise = new Promise((resolve, reject) => {
    id = begin();
    const timer = setInterval(() => {
      try {
        const packet = bridge('poll', id, '', null);
        if (!packet) return;
        if (packet[0] === 3) {
          for (const fn of [...listeners]) {
            try { fn(packet[1]); } catch (error) { console.error(error); }
          }
          return;
        }
        resolve(unwrap(packet));
      } catch (error) { reject(error); }
      done = true;
      listeners.clear();
      clearInterval(timer);
    }, 4);
  });
  return Object.assign(promise, {
    cancel() { if (id && !done) { listeners.clear(); bridge('cancel', id, '', null); } },
    onProgress(fn) {
      if (id && !done) listeners.add(fn);
      return () => listeners.delete(fn);
    }
  });
}
