// Security audit (`rendrix audit`), config validation, and Electron migration checker (`rendrix migrate`).

import path from 'node:path';
import { readFile, readdir, stat } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { renderingErrors } from './rendering.mjs';

const SKIP_DIRS = new Set(['node_modules', 'dist', '.git', '.rendrix', 'target']);

const KNOWN_PERMISSIONS = new Set([
  'network', 'network_allowlist', 'network_server',
  'fs_read', 'fs_write',
  'notifications', 'shortcuts', 'tray',
  'env_read', 'env_write',
  'process', 'process_allowlist',
  'keychain', 'screen_capture', 'media_capture', 'background_service', 'db',
  'max_execution_ms', 'max_memory_mb', 'csp',
]);

/** Validate `rendrix.json` fields and return `{ valid, errors, warnings }`. */
export function validateConfig(raw) {
  const errors = [];
  const warnings = [];
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    return { valid: false, errors: ['rendrix.json must be a JSON object'], warnings };
  }
  if (typeof raw.name !== 'string' || !/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(raw.name)) {
    errors.push('"name" must be 1-64 letters, digits, "-" or "_", starting with a letter');
  }
  if (raw.window !== undefined) {
    if (typeof raw.window !== 'object' || raw.window === null) {
      errors.push('"window" must be an object');
    } else {
      for (const dim of ['width', 'height']) {
        if (raw.window[dim] !== undefined && (!Number.isInteger(raw.window[dim]) || raw.window[dim] < 100 || raw.window[dim] > 8192)) {
          errors.push(`"window.${dim}" must be an integer between 100 and 8192`);
        }
      }
    }
  }
  if (raw.permissions !== undefined) {
    if (typeof raw.permissions !== 'object' || raw.permissions === null || Array.isArray(raw.permissions)) {
      errors.push('"permissions" must be an object');
    } else {
      for (const k of Object.keys(raw.permissions)) {
        if (!KNOWN_PERMISSIONS.has(k)) warnings.push(`unknown permission key "permissions.${k}"`);
      }
      if (raw.permissions.max_execution_ms !== undefined && !(raw.permissions.max_execution_ms > 0)) {
        errors.push('"permissions.max_execution_ms" must be a positive number');
      }
      if (raw.permissions.max_memory_mb !== undefined && !(raw.permissions.max_memory_mb > 0)) {
        errors.push('"permissions.max_memory_mb" must be a positive number');
      }
    }
  }
  errors.push(...renderingErrors(raw.rendering));
  return { valid: errors.length === 0, errors, warnings };
}

async function walkSourceFiles(root) {
  const out = [];
  async function walk(dir) {
    let entries;
    try { entries = await readdir(dir, { withFileTypes: true }); } catch { return; }
    for (const e of entries) {
      if (e.name.startsWith('.') || SKIP_DIRS.has(e.name)) continue;
      const full = path.join(dir, e.name);
      if (e.isDirectory()) { await walk(full); continue; }
      if (/\.(m?[jt]sx?|json|html?|css)$/i.test(e.name)) out.push(full);
    }
  }
  await walk(root);
  return out;
}

/** Run static security audit on a Rendrix project directory. */
export async function auditProject(dir) {
  dir = path.resolve(dir);
  const findings = [];
  const add = (severity, rule, file, message) => findings.push({ severity, rule, file, message });

  const manifestPath = path.join(dir, 'rendrix.json');
  if (existsSync(manifestPath)) {
    try {
      const raw = JSON.parse(await readFile(manifestPath, 'utf8'));
      const cfg = validateConfig(raw);
      for (const e of cfg.errors) add('high', 'config-invalid', 'rendrix.json', e);
      for (const w of cfg.warnings) add('low', 'config-unknown-key', 'rendrix.json', w);
      const p = raw.permissions || {};
      if (p.network === true && (!Array.isArray(p.network_allowlist) || p.network_allowlist.length === 0)) {
        add('medium', 'broad-network', 'rendrix.json', 'permissions.network is true without a permissions.network_allowlist');
      }
      for (const kind of ['fs_read', 'fs_write']) {
        for (const entry of Array.isArray(p[kind]) ? p[kind] : []) {
          if (entry === '/' || entry === 'C:\\' || entry === 'C:/' || entry === '~') {
            add('high', 'overbroad-fs', 'rendrix.json', `permissions.${kind} grants root/home access ('${entry}')`);
          }
        }
      }
      if (p.process === true && (!Array.isArray(p.process_allowlist) || p.process_allowlist.length === 0)) {
        add('high', 'unrestricted-process', 'rendrix.json', 'permissions.process is true without permissions.process_allowlist');
      }
      if (Array.isArray(p.env_read) && p.env_read.includes('*')) {
        add('medium', 'wildcard-env', 'rendrix.json', 'permissions.env_read includes "*" (exposes all environment secrets)');
      }
      if (p.network_server === true) {
        add('low', 'network-server', 'rendrix.json', 'permissions.network_server is enabled; verify servers bind 127.0.0.1 unless external access is required');
      }
      if (p.keychain === true) {
        add('low', 'keychain-access', 'rendrix.json', 'permissions.keychain is enabled');
      }
    } catch (e) {
      add('high', 'config-parse', 'rendrix.json', e.message);
    }
  } else {
    add('medium', 'missing-manifest', 'rendrix.json', 'No rendrix.json found in project directory');
  }

  const files = await walkSourceFiles(dir);
  for (const file of files) {
    const rel = path.relative(dir, file).split(path.sep).join('/');
    if (!/\.(m?[jt]sx?|html?)$/i.test(file)) continue;
    const text = await readFile(file, 'utf8');
    if (/\beval\s*\(/.test(text)) add('high', 'dynamic-eval', rel, 'Avoid eval(); it hinders static auditing and enlarges injection risk');
    if (/\bnew\s+Function\s*\(/.test(text)) add('medium', 'dynamic-function', rel, 'Avoid new Function(); prefer static functions');
    if (/\.innerHTML\s*=/.test(text)) add('medium', 'inner-html', rel, 'Direct innerHTML assignment found; ensure untrusted data is escaped');
    if (/http:\/\/(?!127\.0\.0\.1|localhost|\[::1\])/i.test(text)) add('medium', 'insecure-http', rel, 'Plaintext http:// URL found; prefer https://');
    if (/(?:api[_-]?key|secret|token|password)\s*[:=]\s*['"][A-Za-z0-9_+/=-]{20,}['"]/i.test(text)) {
      add('high', 'possible-secret', rel, 'Possible hardcoded secret or token literal found');
    }
  }

  const summary = { high: 0, medium: 0, low: 0, total: findings.length };
  for (const f of findings) summary[f.severity]++;
  return { dir, findings, summary, ok: summary.high === 0 };
}

const ELECTRON_MAP = [
  [/\belectron\b/, 'electron', 'Replace Electron imports with `rendrix` (`window`, `dialog`, `tray`, `globalShortcut`, `clipboard`, `shell`, `update`).'],
  [/\bipcRenderer\b|\bipcMain\b/, 'electron-ipc', 'Replace Electron IPC with `rendrix.ipc` or `BroadcastChannel`/`MessageChannel` (or dedicated Workers).'],
  [/\bBrowserWindow\b/, 'electron-window', 'Replace `BrowserWindow` with `rendrix.window` / `window.open()`.'],
  [/\bchild_process\b/, 'node-child-process', 'Replace `child_process` with permission-gated `rendrix.process.spawn()` (`permissions.process`).'],
  [/\bfrom\s+['"](?:node:)?fs(?:\/promises)?['"]|\brequire\(['"](?:node:)?fs/, 'node-fs', 'Replace Node `fs` with permission-gated `rendrix.fs`.'],
  [/\bfrom\s+['"](?:node:)?crypto['"]|\brequire\(['"](?:node:)?crypto/, 'node-crypto', 'Replace Node `crypto` with WebCrypto (`crypto.subtle` / `crypto.getRandomValues`) or `rendrix.security`.'],
  [/\bfrom\s+['"](?:node:)?net['"]|\bfrom\s+['"](?:node:)?dgram['"]/, 'node-net', 'Replace Node `net`/`dgram` with permission-gated `rendrix.net`.'],
  [/\bfrom\s+['"](?:node:)?http['"]|\bfrom\s+['"](?:node:)?https['"]/, 'node-http', 'Replace Node `http`/`https` with `fetch`, `EventSource`, or `rendrix.http.createServer`.'],
  [/\brequire\s*\(/, 'commonjs', 'Rendrix uses ES modules only; rewrite `require()` calls to static `import` statements.'],
];

/** Scan a project for Electron / Node.js APIs and emit a migration report. */
export async function checkElectronMigration(dir) {
  dir = path.resolve(dir);
  const items = [];
  const pkgPath = path.join(dir, 'package.json');
  if (existsSync(pkgPath)) {
    const pkg = JSON.parse(await readFile(pkgPath, 'utf8'));
    const allDeps = { ...(pkg.dependencies || {}), ...(pkg.devDependencies || {}) };
    if ('electron' in allDeps) {
      items.push({ file: 'package.json', api: 'electron-dep', suggestion: 'Remove `electron` dependency; Rendrix ships its own native runtime without Chromium.' });
    }
    if ('better-sqlite3' in allDeps || 'sqlite3' in allDeps) {
      items.push({ file: 'package.json', api: 'sqlite-dep', suggestion: 'Replace native Node SQLite addon with built-in async `rendrix.db.open()`.' });
    }
    if ('electron-store' in allDeps) {
      items.push({ file: 'package.json', api: 'electron-store', suggestion: 'Replace `electron-store` with `rendrix.preferences` or `rendrix.kv`.' });
    }
  }
  const files = await walkSourceFiles(dir);
  for (const file of files) {
    if (!/\.(m?[jt]sx?)$/i.test(file)) continue;
    const rel = path.relative(dir, file).split(path.sep).join('/');
    const text = await readFile(file, 'utf8');
    for (const [re, api, suggestion] of ELECTRON_MAP) {
      if (re.test(text)) items.push({ file: rel, api, suggestion });
    }
  }
  return { dir, ready: items.length === 0, findings: items };
}

export async function fileExists(p) {
  try { return (await stat(p)).isFile(); } catch { return false; }
}
