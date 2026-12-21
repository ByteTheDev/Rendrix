// Rendrix Native Platform APIs Prelude:
// Exposes sys, env, process, ipc, app, extended fs, async SQLite db, kv, preferences, credentials,
// net, http, ws server, menu, mobile, media, security, permissions, features, runtime, and indexedDB.

// ----- Shared async completion router for db_* and net_* -------------------------------------
const __asyncPending = new Map(); // id -> { res, rej }
let __asyncSeq = 100000;
function __asyncCall(startFn) {
  return new Promise((res, rej) => {
    const id = __asyncSeq++;
    __asyncPending.set(id, { res, rej });
    try { startFn(id); } catch (e) { __asyncPending.delete(id); rej(e); }
  });
}
function __asyncResolve(id, status, bodyB64, err) {
  const p = __asyncPending.get(id);
  if (!p) return;
  __asyncPending.delete(id);
  if (err) p.rej(new Error(err));
  else {
    try {
      const txt = new TextDecoder().decode(b64ToBytes(bodyB64));
      p.res(txt ? JSON.parse(txt) : null);
    } catch (e) { p.rej(e); }
  }
}

// ----- Extended Filesystem --------------------------------------------------------------------
const fsExt = Object.freeze({
  ...rendrixPublic.fs,
  readFile: p => new Promise((res, rej) => { try { res(b64ToBytes(N('fs_read_bytes', String(p)))); } catch (e) { rej(e); } }),
  writeFile: (p, data) => new Promise((res, rej) => { try { N('fs_write_bytes', String(p), bytesToB64(bodyToBytes(data) || new Uint8Array(0))); res(); } catch (e) { rej(e); } }),
  writeFileAtomic: (p, data) => new Promise((res, rej) => { try { N('fs_write_atomic', String(p), bytesToB64(bodyToBytes(data) || new Uint8Array(0))); res(); } catch (e) { rej(e); } }),
  appendFile: (p, data) => new Promise((res, rej) => { try { N('fs_append_bytes', String(p), bytesToB64(bodyToBytes(data) || new Uint8Array(0))); res(); } catch (e) { rej(e); } }),
  stat: p => new Promise((res, rej) => { try { res(JSON.parse(N('fs_stat', String(p)))); } catch (e) { rej(e); } }),
  lstat: p => new Promise((res, rej) => { try { res(JSON.parse(N('fs_lstat', String(p)))); } catch (e) { rej(e); } }),
  mkdir: (p, opts = {}) => new Promise((res, rej) => { try { N('fs_mkdir', String(p), !!opts.recursive); res(); } catch (e) { rej(e); } }),
  remove: (p, opts = {}) => new Promise((res, rej) => { try { N('fs_remove', String(p), !!opts.recursive); res(); } catch (e) { rej(e); } }),
  rename: (from, to) => new Promise((res, rej) => { try { N('fs_rename', String(from), String(to)); res(); } catch (e) { rej(e); } }),
  copyFile: (from, to) => new Promise((res, rej) => { try { res(N('fs_copy_file', String(from), String(to))); } catch (e) { rej(e); } }),
  chmod: (p, mode) => new Promise((res, rej) => { try { N('fs_chmod', String(p), Number(mode)); res(); } catch (e) { rej(e); } }),
  mkdtemp: (base = '', prefix = 'rendrix-') => new Promise((res, rej) => { try { res(N('fs_mkdtemp', String(base), String(prefix))); } catch (e) { rej(e); } }),
  createTempFile: (base = '', prefix = 'rendrix-', ext = '.tmp') => new Promise((res, rej) => { try { res(N('fs_create_temp_file', String(base), String(prefix), String(ext))); } catch (e) { rej(e); } }),
  cleanupTemp: () => Promise.resolve(N('fs_cleanup_temp')),
  checksum: (p, alg = 'sha-256') => new Promise((res, rej) => { try { res(N('fs_checksum', String(p), String(alg))); } catch (e) { rej(e); } }),
  dirSize: p => new Promise((res, rej) => { try { res(JSON.parse(N('fs_dir_size', String(p)))); } catch (e) { rej(e); } }),
  walkDir: (p, opts = {}) => new Promise((res, rej) => { try { res(JSON.parse(N('fs_walk_dir', String(p), opts.maxDepth ?? 16))); } catch (e) { rej(e); } }),
  trash: p => new Promise((res, rej) => { try { res(N('fs_trash', String(p))); } catch (e) { rej(e); } }),
  gzip: (src, dst) => new Promise((res, rej) => { try { res(N('fs_gzip', String(src), String(dst))); } catch (e) { rej(e); } }),
  gunzip: (src, dst) => new Promise((res, rej) => { try { res(N('fs_gunzip', String(src), String(dst))); } catch (e) { rej(e); } }),
  zipCreate: (src, dst) => new Promise((res, rej) => { try { res(N('fs_zip_create', String(src), String(dst))); } catch (e) { rej(e); } }),
  zipList: p => new Promise((res, rej) => { try { res(JSON.parse(N('fs_zip_list', String(p)))); } catch (e) { rej(e); } }),
  zipExtract: (src, dst) => new Promise((res, rej) => { try { res(JSON.parse(N('fs_zip_extract', String(src), String(dst)))); } catch (e) { rej(e); } }),
  tarCreate: (src, dst, opts = {}) => new Promise((res, rej) => { try { res(N('fs_tar_create', String(src), String(dst), !!opts.gzip)); } catch (e) { rej(e); } }),
  tarList: (p, opts = {}) => new Promise((res, rej) => { try { res(JSON.parse(N('fs_tar_list', String(p), !!opts.gzip))); } catch (e) { rej(e); } }),
  tarExtract: (src, dst, opts = {}) => new Promise((res, rej) => { try { res(JSON.parse(N('fs_tar_extract', String(src), String(dst), !!opts.gzip))); } catch (e) { rej(e); } }),
  lock: (p, opts = {}) => new Promise((res, rej) => {
    try {
      const id = N('fs_lock', String(p), opts.exclusive !== false);
      res({ id, unlock: () => Promise.resolve(N('fs_unlock', id)) });
    } catch (e) { rej(e); }
  }),
  openMmap: p => new Promise((res, rej) => {
    try {
      const meta = JSON.parse(N('fs_mmap_open', String(p)));
      res({
        size: meta.size,
        read: (offset = 0, len = 65536) => b64ToBytes(N('fs_mmap_read', meta.id, Number(offset), Number(len))),
        close: () => N('fs_mmap_close', meta.id),
      });
    } catch (e) { rej(e); }
  }),
  openStream: (p, mode = 'r') => new Promise((res, rej) => {
    try {
      const id = N('fs_open', String(p), String(mode));
      res({
        id,
        read: (len = 65536, offset) => {
          const r = JSON.parse(offset === undefined ? N('fs_read_chunk', id, Number(len)) : N('fs_read_chunk', id, Number(len), Number(offset)));
          return { bytesRead: r.bytesRead, eof: r.eof, data: b64ToBytes(r.data) };
        },
        write: data => N('fs_write_chunk', id, bytesToB64(bodyToBytes(data) || new Uint8Array(0))),
        close: () => N('fs_close_handle', id),
      });
    } catch (e) { rej(e); }
  }),
  watch: (p, opts, cb) => {
    if (typeof opts === 'function') { cb = opts; opts = {}; }
    opts = opts || {};
    const id = N('fs_watch', String(p), !!opts.recursive, opts.intervalMs ?? 200);
    const timer = setInterval(() => {
      const evs = JSON.parse(N('fs_poll_events'));
      for (const ev of evs) if (ev.id === id && typeof cb === 'function') cb(ev);
    }, opts.intervalMs ?? 200);
    return { id, close() { clearInterval(timer); return N('fs_unwatch', id); } };
  },
  cancel: opId => N('fs_cancel', Number(opId)),
});

// ----- System APIs ----------------------------------------------------------------------------
const sysApi = Object.freeze({
  info: () => JSON.parse(N('sys_info')),
  cpu: () => JSON.parse(N('sys_cpu')),
  memory: () => JSON.parse(N('sys_memory')),
  battery: () => JSON.parse(N('sys_battery')),
  network: () => JSON.parse(N('sys_network')),
  uptime: () => N('sys_uptime'),
  theme: () => N('sys_theme'),
  monitors: () => JSON.parse(N('sys_monitors')),
  idleTimeMs: () => N('sys_idle_ms'),
  setKeepAwake: on => N('sys_keep_awake', !!on),
  disk: p => JSON.parse(N('sys_disk', String(p))),
});

const envApi = Object.freeze({
  get: k => N('sys_env_get', String(k)),
  set: (k, v) => N('sys_env_set', String(k), String(v)),
  delete: k => N('sys_env_delete', String(k)),
  list: () => JSON.parse(N('sys_env_list')),
});

const processApi = Object.freeze({
  spawn(program, args = [], opts = {}) {
    const info = JSON.parse(N('sys_process_spawn', String(program), JSON.stringify(args), String(opts.cwd || ''), opts.env ? JSON.stringify(opts.env) : ''));
    const target = new EventTarget();
    const timer = setInterval(() => {
      const evs = JSON.parse(N('sys_process_poll'));
      for (const ev of evs) {
        if (ev.id !== info.id) continue;
        if (ev.event === 'exit') { clearInterval(timer); target.dispatchEvent(new CustomEvent('exit', { detail: { code: ev.code } })); }
        else target.dispatchEvent(new CustomEvent(ev.event, { detail: ev.data }));
      }
    }, 25);
    return Object.assign(target, {
      id: info.id,
      pid: info.pid,
      writeStdin: data => N('sys_process_stdin', info.id, String(data)),
      kill: () => { clearInterval(timer); return N('sys_process_kill', info.id); },
    });
  },
  list: () => JSON.parse(N('sys_process_list')),
});

const ipcApi = Object.freeze({
  listen(name, onMessage) {
    const info = JSON.parse(N('sys_ipc_listen', String(name)));
    const timer = setInterval(() => {
      const evs = JSON.parse(N('sys_ipc_poll'));
      for (const ev of evs) if (ev.id === info.id && typeof onMessage === 'function') onMessage(ev.data);
    }, 25);
    return { ...info, close() { clearInterval(timer); return N('sys_ipc_close', info.id); } };
  },
  connect(name, onMessage) {
    const id = N('sys_ipc_connect', String(name));
    const timer = onMessage ? setInterval(() => {
      const evs = JSON.parse(N('sys_ipc_poll'));
      for (const ev of evs) if (ev.id === id) onMessage(ev.data);
    }, 25) : null;
    return { id, send: msg => N('sys_ipc_send', id, String(msg)), close() { if (timer) clearInterval(timer); return N('sys_ipc_close', id); } };
  },
});

const __beforeQuitListeners = [];
const appApi = Object.freeze({
  requestSingleInstanceLock: id => N('sys_single_instance_lock', String(id || '')),
  getStartupEnabled: () => N('sys_startup_status'),
  setStartupEnabled: on => N('sys_startup_set', !!on),
  pollDeepLinks: () => JSON.parse(N('sys_deep_link_poll')),
  registerProtocol: scheme => N('sys_register_protocol', String(scheme)),
  registerFileAssociation: mime => N('sys_register_file_assoc', String(mime)),
  relaunch: () => N('window_relaunch'),
  onBeforeQuit(cb) { if (typeof cb === 'function') __beforeQuitListeners.push(cb); },
});

// ----- SQLite Database, KV, Preferences, Credentials, IndexedDB -------------------------------
function __wrapDbConn(meta) {
  const id = meta.id;
  const conn = {
    id,
    path: meta.path,
    run: (sql, params = []) => __asyncCall(rid => N('db_query', id, rid, String(sql), JSON.stringify(params), 'run')),
    get: (sql, params = []) => __asyncCall(rid => N('db_query', id, rid, String(sql), JSON.stringify(params), 'get')),
    all: (sql, params = []) => __asyncCall(rid => N('db_query', id, rid, String(sql), JSON.stringify(params), 'all')),
    exec: sql => __asyncCall(rid => N('db_query', id, rid, String(sql), '', 'batch')),
    async prepare(sql) {
      let stmtId;
      await __asyncCall(rid => { stmtId = N('db_prepare', id, rid, String(sql)); });
      return {
        id: stmtId,
        run: (params = []) => __asyncCall(rid => N('db_stmt_exec', id, rid, stmtId, JSON.stringify(params), 'run')),
        get: (params = []) => __asyncCall(rid => N('db_stmt_exec', id, rid, stmtId, JSON.stringify(params), 'get')),
        all: (params = []) => __asyncCall(rid => N('db_stmt_exec', id, rid, stmtId, JSON.stringify(params), 'all')),
        finalize: () => N('db_stmt_finalize', id, stmtId),
      };
    },
    async transaction(fn) {
      await conn.exec('BEGIN IMMEDIATE');
      try {
        const res = await fn(conn);
        await conn.exec('COMMIT');
        return res;
      } catch (e) {
        try { await conn.exec('ROLLBACK'); } catch (_) {}
        throw e;
      }
    },
    migrate: migrations => __asyncCall(rid => N('db_migrate', id, rid, JSON.stringify(migrations))),
    backup: dest => __asyncCall(rid => N('db_backup', id, rid, String(dest))),
    cancel: () => N('db_cancel', id),
    close: () => N('db_close', id),
  };
  return conn;
}

const dbApi = Object.freeze({
  open: (path = ':memory:') => Promise.resolve().then(() => __wrapDbConn(JSON.parse(N('db_open', String(path))))),
  list: () => JSON.parse(N('db_list')),
  stats: () => JSON.parse(N('db_stats')),
});

const kvApi = Object.freeze({
  get: k => { const v = N('kv_get', String(k)); return v === null ? null : v; },
  set: (k, v) => N('kv_set', String(k), String(v)),
  delete: k => N('kv_delete', String(k)),
  keys: (prefix = '') => N('kv_keys', String(prefix)),
  getJSON: k => { const v = N('kv_get', String(k)); return v === null ? null : JSON.parse(v); },
  setJSON: (k, v) => N('kv_set', String(k), JSON.stringify(v)),
  encrypt: (passphrase, text) => N('kv_encrypt', String(passphrase), String(text)),
  decrypt: (passphrase, sealed) => N('kv_decrypt', String(passphrase), String(sealed)),
});

const preferencesApi = Object.freeze({
  get: (k, fallback = null) => { const v = N('kv_get', 'pref:' + k); return v === null ? fallback : JSON.parse(v); },
  set: (k, v) => N('kv_set', 'pref:' + k, JSON.stringify(v)),
  delete: k => N('kv_delete', 'pref:' + k),
  all: () => {
    const out = {};
    for (const k of N('kv_keys', 'pref:')) out[k.slice(5)] = JSON.parse(N('kv_get', k));
    return out;
  },
});

const credentialsApi = Object.freeze({
  set: (service, account, secret) => new Promise((res, rej) => { try { N('keychain_set', String(service), String(account), String(secret)); res(); } catch (e) { rej(e); } }),
  get: (service, account) => new Promise((res, rej) => { try { res(N('keychain_get', String(service), String(account))); } catch (e) { rej(e); } }),
  delete: (service, account) => new Promise((res, rej) => { try { res(N('keychain_delete', String(service), String(account))); } catch (e) { rej(e); } }),
});

// Lightweight SQLite-backed IndexedDB subset.
function __makeIdbRequest() {
  return { result: undefined, error: null, readyState: 'pending', onsuccess: null, onerror: null };
}
function __finishIdbReq(req, value, err) {
  queueMicrotask(() => {
    req.readyState = 'done';
    if (err) { req.error = err; if (typeof req.onerror === 'function') req.onerror({ target: req }); }
    else { req.result = value; if (typeof req.onsuccess === 'function') req.onsuccess({ target: req }); }
  });
}
const indexedDBImpl = Object.freeze({
  open(name, version = 1) {
    const req = __makeIdbRequest();
    req.onupgradeneeded = null;
    queueMicrotask(() => {
      const metaKey = `__idb_meta__:${name}`;
      const meta = JSON.parse(N('kv_get', metaKey) || '{"version":0,"stores":[]}');
      const stores = new Set(meta.stores);
      const db = {
        name,
        version: Math.max(meta.version, version),
        get objectStoreNames() { return [...stores]; },
        createObjectStore(storeName) {
          stores.add(storeName);
          N('kv_set', metaKey, JSON.stringify({ version: db.version, stores: [...stores] }));
          return {};
        },
        deleteObjectStore(storeName) {
          stores.delete(storeName);
          N('idb_clear', name, storeName);
          N('kv_set', metaKey, JSON.stringify({ version: db.version, stores: [...stores] }));
        },
        transaction(storeNames) {
          const tx = {
            oncomplete: null, onerror: null,
            objectStore(sn) {
              return {
                put(value, key) {
                  const r = __makeIdbRequest();
                  const k = String(key !== undefined ? key : (value && value.id !== undefined ? value.id : Math.random()));
                  N('idb_put', name, sn, k, JSON.stringify(value));
                  __finishIdbReq(r, k);
                  return r;
                },
                get(key) {
                  const r = __makeIdbRequest();
                  const raw = N('idb_get', name, sn, String(key));
                  __finishIdbReq(r, raw === null ? undefined : JSON.parse(raw));
                  return r;
                },
                delete(key) {
                  const r = __makeIdbRequest();
                  N('idb_delete', name, sn, String(key));
                  __finishIdbReq(r, undefined);
                  return r;
                },
                clear() {
                  const r = __makeIdbRequest();
                  N('idb_clear', name, sn);
                  __finishIdbReq(r, undefined);
                  return r;
                },
                getAll() {
                  const r = __makeIdbRequest();
                  const rows = JSON.parse(N('idb_all', name, sn));
                  __finishIdbReq(r, rows.map(row => JSON.parse(row.value)));
                  return r;
                },
                getAllKeys() {
                  const r = __makeIdbRequest();
                  const rows = JSON.parse(N('idb_all', name, sn));
                  __finishIdbReq(r, rows.map(row => row.key));
                  return r;
                },
                count() {
                  const r = __makeIdbRequest();
                  const rows = JSON.parse(N('idb_all', name, sn));
                  __finishIdbReq(r, rows.length);
                  return r;
                },
              };
            },
          };
          queueMicrotask(() => { if (typeof tx.oncomplete === 'function') tx.oncomplete({ target: tx }); });
          return tx;
        },
        close() {},
      };
      if (meta.version < version && typeof req.onupgradeneeded === 'function') {
        req.result = db;
        req.onupgradeneeded({ target: req, oldVersion: meta.version, newVersion: version });
        N('kv_set', metaKey, JSON.stringify({ version, stores: [...stores] }));
      }
      __finishIdbReq(req, db);
    });
    return req;
  },
});

// ----- Native Networking ----------------------------------------------------------------------
const __netInterceptors = [];
const netApi = Object.freeze({
  lookup: (host, port = 80) => __asyncCall(rid => N('net_lookup', String(host), Number(port), rid)),
  connect(opts) {
    const info = JSON.parse(N('net_tcp_connect', String(opts.host), Number(opts.port), opts.timeoutMs ?? 30000));
    const target = new EventTarget();
    const timer = setInterval(() => {
      const evs = JSON.parse(N('net_poll_events'));
      for (const ev of evs) {
        if (ev.id !== info.id) continue;
        if (ev.event === 'data') target.dispatchEvent(new CustomEvent('data', { detail: b64ToBytes(ev.data) }));
        else if (ev.event === 'close') { clearInterval(timer); target.dispatchEvent(new Event('close')); }
        else if (ev.event === 'error') { clearInterval(timer); target.dispatchEvent(new CustomEvent('error', { detail: ev.error })); }
      }
    }, 15);
    return Object.assign(target, {
      id: info.id,
      remoteAddress: info.remoteAddress,
      write: data => N('net_tcp_send', info.id, bytesToB64(bodyToBytes(data) || new Uint8Array(0))),
      close() { clearInterval(timer); return N('net_tcp_close', info.id); },
    });
  },
  createServer(opts = {}, onConn) {
    if (typeof opts === 'function') { onConn = opts; opts = {}; }
    const info = JSON.parse(N('net_tcp_listen', String(opts.host || '127.0.0.1'), Number(opts.port || 0)));
    const timer = setInterval(() => {
      const evs = JSON.parse(N('net_poll_events'));
      for (const ev of evs) if (ev.id === info.id && typeof onConn === 'function') onConn(ev);
    }, 15);
    return { ...info, close() { clearInterval(timer); return N('net_server_close', info.id); } };
  },
  createUdpSocket(opts = {}) {
    const info = JSON.parse(N('net_udp_bind', String(opts.host || '127.0.0.1'), Number(opts.port || 0)));
    const target = new EventTarget();
    const timer = setInterval(() => {
      const evs = JSON.parse(N('net_poll_events'));
      for (const ev of evs) {
        if (ev.id === info.id && ev.event === 'udp_message') {
          target.dispatchEvent(new CustomEvent('message', { detail: { from: ev.from, data: b64ToBytes(ev.data) } }));
        }
      }
    }, 15);
    return Object.assign(target, {
      ...info,
      send: (data, host, port) => N('net_udp_send', info.id, String(host), Number(port), bytesToB64(bodyToBytes(data) || new Uint8Array(0))),
      close() { clearInterval(timer); return N('net_udp_close', info.id); },
    });
  },
  download(url, dest, opts = {}) {
    let rid;
    let progTimer;
    const promise = __asyncCall(id => {
      rid = id;
      if (opts.signal) opts.signal.addEventListener('abort', () => N('net_download_cancel', rid), { once: true });
      if (typeof opts.onProgress === 'function') {
        progTimer = setInterval(() => {
          const evs = JSON.parse(N('net_poll_events'));
          for (const ev of evs) if (ev.id === rid && ev.event === 'download_progress') opts.onProgress(ev);
        }, 50);
      }
      N('net_download', id, String(url), String(dest));
    }).finally(() => { if (progTimer) clearInterval(progTimer); });
    return Object.assign(promise, { cancel: () => N('net_download_cancel', rid) });
  },
  setCache: (enabled, maxEntries = 64) => N('net_set_cache', !!enabled, Number(maxEntries)),
  clearCache: () => N('net_cache_clear'),
  setProxy: url => N('net_set_proxy', String(url || '')),
  setTimeout: ms => N('net_set_timeout', Number(ms)),
  intercept: fn => { if (typeof fn === 'function') __netInterceptors.push(fn); return () => { const i = __netInterceptors.indexOf(fn); if (i >= 0) __netInterceptors.splice(i, 1); }; },
  stats: () => JSON.parse(N('net_stats')),
});

const httpServerApi = Object.freeze({
  createServer(handler, opts = {}) {
    const info = JSON.parse(N('net_http_listen', String(opts.host || '127.0.0.1'), Number(opts.port || 0)));
    const timer = setInterval(async () => {
      const evs = JSON.parse(N('net_poll_events'));
      for (const ev of evs) {
        if (ev.id !== info.id || ev.event !== 'request') continue;
        const req = { method: ev.method, path: ev.path, peer: ev.peer, headers: ev.headers, body: b64ToBytes(ev.body) };
        try {
          const res = await handler(req);
          const status = res && res.status || 200;
          const statusText = res && res.statusText || 'OK';
          const headers = res && res.headers ? Object.entries(res.headers) : [['content-type', 'text/plain; charset=utf-8']];
          const body = bodyToBytes(res && res.body !== undefined ? res.body : '') || new Uint8Array(0);
          N('net_http_respond', ev.reqId, status, statusText, JSON.stringify(headers), bytesToB64(body));
        } catch (e) {
          N('net_http_respond', ev.reqId, 500, 'Internal Server Error', JSON.stringify([['content-type', 'text/plain']]), bytesToB64(new TextEncoder().encode(String(e))));
        }
      }
    }, 15);
    return { ...info, close() { clearInterval(timer); return N('net_server_close', info.id); } };
  },
});

const wsServerApi = Object.freeze({
  createServer(opts = {}, onEvent) {
    if (typeof opts === 'function') { onEvent = opts; opts = {}; }
    const info = JSON.parse(N('net_ws_listen', String(opts.host || '127.0.0.1'), Number(opts.port || 0)));
    const timer = setInterval(() => {
      const evs = JSON.parse(N('net_poll_events'));
      for (const ev of evs) if (ev.id === info.id && typeof onEvent === 'function') onEvent(ev);
    }, 15);
    return { ...info, close() { clearInterval(timer); return N('net_server_close', info.id); } };
  },
});

// ----- Mobile, Security, Permissions, Runtime, Features ---------------------------------------
const mobileApi = Object.freeze({
  capabilities: () => JSON.parse(N('mobile_capabilities')),
  safeArea: () => JSON.parse(N('mobile_safe_area')),
  keyboardHeight: () => N('mobile_keyboard_height'),
  orientation: () => N('mobile_orientation'),
  lockOrientation: mode => N('mobile_lock_orientation', String(mode)),
  haptic: (style = 'medium') => N('mobile_haptic', String(style)),
  share: (opts = {}) => N('mobile_share', String(opts.title || ''), String(opts.text || ''), String(opts.url || '')),
  requestPermission: p => N('mobile_request_permission', String(p)),
  authenticateBiometric: (reason = '') => N('mobile_biometric', String(reason)),
  accelerometer: () => JSON.parse(N('mobile_accelerometer')),
  gyroscope: () => JSON.parse(N('mobile_gyroscope')),
  lifecycle: () => N('mobile_lifecycle'),
});

const securityApi = Object.freeze({
  verifyEd25519: (publicKey, message, signature) => !!N('crypto_verify_ed25519', bytesToB64(__bufBytes(publicKey, 'publicKey')), bytesToB64(__bufBytes(message, 'message')), bytesToB64(__bufBytes(signature, 'signature'))),
  crc32: data => N('compress_crc32', bytesToB64(__bufBytes(data, 'data'))),
});

const permissionsApi = Object.freeze({
  manifest: () => JSON.parse(N('runtime_permissions')),
  revoke: name => N('runtime_revoke_permission', String(name)),
});

const runtimeApi = Object.freeze({
  memoryStats: () => JSON.parse(N('runtime_memory_stats')),
  resourceStats: () => JSON.parse(N('runtime_resource_stats')),
  gc: () => N('runtime_gc'),
  setMemoryLimit: bytes => N('runtime_set_memory_limit', Number(bytes)),
});

const featuresApi = Object.freeze({
  has: name => {
    const map = {
      subtleCrypto: true,
      streams: true,
      compressionStreams: true,
      broadcastChannel: true,
      messageChannel: true,
      urlPattern: true,
      performanceObserver: true,
      sqlite: true,
      indexedDB: true,
      fsWatch: true,
      mmap: true,
      archives: true,
      tcp: true,
      udp: true,
      httpServer: true,
      wsServer: true,
      eventSource: true,
      process: true,
      ipc: true,
      wasm: false,
      sharedArrayBuffer: false,
      http2: false,
      http3: false,
    };
    return !!map[name];
  },
  list: () => ['subtleCrypto', 'streams', 'compressionStreams', 'broadcastChannel', 'messageChannel', 'urlPattern', 'performanceObserver', 'sqlite', 'indexedDB', 'fsWatch', 'mmap', 'archives', 'tcp', 'udp', 'httpServer', 'wsServer', 'eventSource', 'process', 'ipc'],
});

// ----- Expanded window controls ---------------------------------------------------------------
const windowExt = Object.freeze({
  ...rendrixPublic.window,
  setMinSize: (w, h) => N('window_set_min_size', +w, +h),
  setMaxSize: (w, h) => N('window_set_max_size', +w, +h),
  setPosition: (x, y) => N('window_set_position', +x, +y),
  setAlwaysOnTop: on => N('window_set_always_on_top', !!on),
  setDecorations: on => N('window_set_decorations', !!on),
  setResizable: on => N('window_set_resizable', !!on),
  setClickThrough: on => N('window_set_click_through', !!on),
  setTransparent: on => N('window_set_transparent', !!on),
  setFullscreen: on => N('window_set_fullscreen', !!on),
  minimize: () => N('window_minimize'),
  maximize: () => N('window_maximize'),
  unmaximize: () => N('window_unmaximize'),
  focus: () => N('window_focus'),
  center: () => N('window_center'),
  setTaskbarProgress: (state, value = 0) => N('window_set_taskbar_progress', String(state), +value),
  setBadge: text => N('window_set_badge', String(text || '')),
  saveState: () => { const s = JSON.parse(N('window_get_state')); N('kv_set', '__window_state__', JSON.stringify(s)); return s; },
  restoreState: () => { const raw = N('kv_get', '__window_state__'); if (!raw) return null; const s = JSON.parse(raw); if (s.width && s.height) N('window_resize', s.width, s.height); if (s.x !== undefined && s.y !== undefined) N('window_set_position', s.x, s.y); return s; },
});

const rendrixExpanded = Object.freeze({
  ...rendrixPublic,
  window: windowExt,
  fs: fsExt,
  sys: sysApi,
  env: envApi,
  process: processApi,
  ipc: ipcApi,
  app: appApi,
  db: dbApi,
  kv: kvApi,
  preferences: preferencesApi,
  credentials: credentialsApi,
  net: netApi,
  http: httpServerApi,
  ws: wsServerApi,
  mobile: mobileApi,
  security: securityApi,
  permissions: permissionsApi,
  runtime: runtimeApi,
  features: featuresApi,
});

// Replace `rendrix` global & export helper hook for DB/Net async completions.
Object.defineProperty(global, 'rendrix', { value: rendrixExpanded, writable: false, configurable: true, enumerable: true });
Object.defineProperty(global, 'indexedDB', { value: indexedDBImpl, writable: true, configurable: true, enumerable: false });
Object.defineProperty(global, '__rendrix_asyncResolve', { value: __asyncResolve, writable: false, configurable: true, enumerable: false });
Object.defineProperty(global, '__rendrix_beforeQuit', {
  value: () => {
    let prevented = false;
    const ev = { preventDefault() { prevented = true; } };
    for (const cb of __beforeQuitListeners) {
      try { if (cb(ev) === false) prevented = true; } catch (e) { reportError(e); }
    }
    return !prevented;
  },
  writable: false,
  configurable: true,
  enumerable: false,
});
