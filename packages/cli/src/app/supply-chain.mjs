// Supply-chain utilities (Phase 13): CycloneDX SBOM generation, dependency license report,
// and packaged executable integrity verification.

import crypto from 'node:crypto';
import path from 'node:path';
import { readFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { MAGIC } from './packaging.mjs';

/** Parse Rust `Cargo.lock` packages (`name`, `version`, `source`, `checksum`). */
export function parseCargoLock(text) {
  const packages = [];
  let cur = null;
  for (const raw of String(text).split(/\r?\n/)) {
    const line = raw.trim();
    if (line === '[[package]]') {
      if (cur && cur.name) packages.push(cur);
      cur = {};
      continue;
    }
    if (!cur) continue;
    const m = /^([a-z_]+)\s*=\s*"([^"]*)"/.exec(line);
    if (m) cur[m[1]] = m[2];
  }
  if (cur && cur.name) packages.push(cur);
  return packages;
}

/** Generate a CycloneDX 1.5 JSON SBOM covering JS dependencies and optionally Cargo.lock. */
export async function generateSbom(projectDir, opts = {}) {
  projectDir = path.resolve(projectDir);
  const components = [];
  const pkgPath = path.join(projectDir, 'package.json');
  let appName = path.basename(projectDir);
  let appVersion = '0.0.0';
  if (existsSync(pkgPath)) {
    const pkg = JSON.parse(await readFile(pkgPath, 'utf8'));
    appName = pkg.name || appName;
    appVersion = pkg.version || appVersion;
    const deps = { ...(pkg.dependencies || {}), ...(pkg.devDependencies || {}) };
    for (const [name, version] of Object.entries(deps).sort(([a], [b]) => a.localeCompare(b))) {
      components.push({
        type: 'library',
        name,
        version: String(version),
        purl: `pkg:npm/${encodeURIComponent(name)}@${encodeURIComponent(String(version).replace(/^[\^~]/, ''))}`,
        scope: pkg.dependencies && name in pkg.dependencies ? 'required' : 'optional',
      });
    }
  }
  const cargoLock = opts.cargoLock || (existsSync(path.join(projectDir, 'engine', 'Cargo.lock')) ? path.join(projectDir, 'engine', 'Cargo.lock') : null);
  if (cargoLock && existsSync(cargoLock)) {
    const lockText = await readFile(cargoLock, 'utf8');
    for (const p of parseCargoLock(lockText)) {
      const comp = {
        type: 'library',
        name: p.name,
        version: p.version || '0.0.0',
        purl: `pkg:cargo/${encodeURIComponent(p.name)}@${encodeURIComponent(p.version || '0.0.0')}`,
      };
      if (p.checksum) comp.hashes = [{ alg: 'SHA-256', content: p.checksum }];
      components.push(comp);
    }
  }
  return {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    serialNumber: `urn:uuid:${crypto.randomUUID()}`,
    version: 1,
    metadata: {
      timestamp: new Date().toISOString(),
      tools: [{ vendor: 'Rendrix', name: 'rendrix-cli', version: opts.cliVersion || '0.6.6' }],
      component: { type: 'application', name: appName, version: appVersion },
    },
    components,
  };
}

/** Collect declared licenses for npm dependencies in `projectDir/node_modules` and workspace root. */
export async function generateLicenseReport(projectDir) {
  projectDir = path.resolve(projectDir);
  const pkgPath = path.join(projectDir, 'package.json');
  const results = [];
  if (!existsSync(pkgPath)) return { dir: projectDir, packages: results };
  const pkg = JSON.parse(await readFile(pkgPath, 'utf8'));
  const names = Object.keys({ ...(pkg.dependencies || {}), ...(pkg.devDependencies || {}) }).sort();
  for (const name of names) {
    let license = 'UNKNOWN';
    const candidate = path.join(projectDir, 'node_modules', name, 'package.json');
    if (existsSync(candidate)) {
      try {
        const depPkg = JSON.parse(await readFile(candidate, 'utf8'));
        license = typeof depPkg.license === 'string' ? depPkg.license : (depPkg.license?.type || 'UNKNOWN');
      } catch { /* ignore */ }
    }
    results.push({ name, license });
  }
  return { dir: projectDir, packages: results };
}

/** Verify a packaged executable trailer and compute its SHA-256 digest. */
export async function verifyPackage(filePath) {
  const bytes = await readFile(filePath);
  const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
  const hasTrailer = bytes.length >= 16 && bytes.subarray(bytes.length - 8).equals(MAGIC);
  if (!hasTrailer) {
    return { path: filePath, bytes: bytes.length, sha256, packaged: false, valid: true };
  }
  const end = bytes.length - 16;
  const len = Number(bytes.readBigUInt64LE(end));
  if (!Number.isFinite(len) || len <= 0 || len >= end) {
    return { path: filePath, bytes: bytes.length, sha256, packaged: true, valid: false, error: 'invalid bundle trailer length' };
  }
  try {
    const bundleJson = JSON.parse(bytes.subarray(end - len, end).toString('utf8'));
    return {
      path: filePath,
      bytes: bytes.length,
      sha256,
      packaged: true,
      valid: bundleJson.format === 'rendrix-app/1',
      format: bundleJson.format,
      name: bundleJson.name,
      bundleBytes: len,
      runtimeBytes: end - len,
      modules: Object.keys(bundleJson.modules || {}).length,
      assets: Object.keys(bundleJson.assets || {}).length,
    };
  } catch (e) {
    return { path: filePath, bytes: bytes.length, sha256, packaged: true, valid: false, error: e.message };
  }
}
