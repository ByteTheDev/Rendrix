import test from 'node:test';
import assert from 'node:assert/strict';
import os from 'node:os';
import path from 'node:path';
import { mkdtemp, writeFile, rm, mkdir } from 'node:fs/promises';
import { validateConfig, auditProject, checkElectronMigration } from '../src/app/audit.mjs';
import { generateSbom, generateLicenseReport, parseCargoLock, verifyPackage } from '../src/app/supply-chain.mjs';
import { debianControl, flatpakManifest, appImageFiles } from '../src/app/linux-pkg.mjs';
import { packExecutable } from '../src/app/packaging.mjs';

test('validateConfig accepts valid config and catches invalid fields', () => {
  assert.equal(validateConfig({ name: 'demo', window: { width: 800, height: 600 }, permissions: { network: true, network_allowlist: ['example.com'], max_execution_ms: 5000 } }).valid, true);
  assert.equal(validateConfig({ name: '123bad', window: { width: 50 } }).valid, false);
  const w = validateConfig({ name: 'demo', permissions: { bogus_perm: true } });
  assert.equal(w.valid, true);
  assert.equal(w.warnings.length, 1);
});

test('validateConfig checks the rendering section', () => {
  const errors = rendering => validateConfig({ name: 'demo', rendering }).errors;
  assert.deepEqual(errors({ threading: 'auto', workerThreads: 'auto', frameRate: 'display', powerMode: 'balanced' }), []);
  assert.deepEqual(errors({ threading: 'single', workerThreads: 0, frameRate: 144, powerMode: 'efficiency' }), []);
  assert.equal(errors({ threading: 'many', workerThreads: 17, frameRate: 0, powerMode: 'max', turbo: true }).length, 5);
  assert.equal(errors('fast').length, 1);
});

test('auditProject detects overbroad permissions and risky code patterns', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-audit-'));
  try {
    await mkdir(path.join(dir, 'src'), { recursive: true });
    await writeFile(path.join(dir, 'rendrix.json'), JSON.stringify({
      name: 'risky',
      permissions: { network: true, fs_read: ['/'], process: true },
    }));
    await writeFile(path.join(dir, 'src', 'main.js'), 'const url = "http://insecure.example.com"; eval("1+1");');
    const res = await auditProject(dir);
    assert.equal(res.ok, false);
    assert.ok(res.summary.high >= 3);
    assert.ok(res.findings.some(f => f.rule === 'overbroad-fs'));
    assert.ok(res.findings.some(f => f.rule === 'unrestricted-process'));
    assert.ok(res.findings.some(f => f.rule === 'dynamic-eval'));
    assert.ok(res.findings.some(f => f.rule === 'insecure-http'));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('checkElectronMigration maps Electron and Node APIs to Rendrix equivalents', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-mig-'));
  try {
    await writeFile(path.join(dir, 'package.json'), JSON.stringify({ devDependencies: { electron: '32.0.0' }, dependencies: { 'better-sqlite3': '11.0.0' } }));
    await writeFile(path.join(dir, 'main.js'), 'import { BrowserWindow } from "electron"; import fs from "node:fs";');
    const res = await checkElectronMigration(dir);
    assert.equal(res.ready, false);
    assert.ok(res.findings.some(f => f.api === 'electron-dep'));
    assert.ok(res.findings.some(f => f.api === 'sqlite-dep'));
    assert.ok(res.findings.some(f => f.api === 'electron-window'));
    assert.ok(res.findings.some(f => f.api === 'node-fs'));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('SBOM, license report, and verifyPackage work end to end', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-sbom-'));
  try {
    await writeFile(path.join(dir, 'package.json'), JSON.stringify({ name: 'demo', version: '1.2.3', dependencies: { foo: '1.0.0' } }));
    const lock = '[[package]]\nname = "ring"\nversion = "0.17.14"\nchecksum = "deadbeef"\n';
    assert.equal(parseCargoLock(lock).length, 1);
    const lockPath = path.join(dir, 'Cargo.lock');
    await writeFile(lockPath, lock);
    const sbom = await generateSbom(dir, { cargoLock: lockPath, cliVersion: '0.6.6' });
    assert.equal(sbom.bomFormat, 'CycloneDX');
    assert.equal(sbom.components.length, 2);
    const lic = await generateLicenseReport(dir);
    assert.equal(lic.packages.length, 1);

    const fakeRt = path.join(dir, 'rt');
    const outExe = path.join(dir, 'app');
    await writeFile(fakeRt, Buffer.from('FAKEBINARYDATA'));
    await packExecutable(fakeRt, { format: 'rendrix-app/1', name: 'demo', modules: { 'main.js': '' }, assets: {} }, outExe, { platform: 'linux' });
    const v = await verifyPackage(outExe);
    assert.equal(v.valid, true);
    assert.equal(v.packaged, true);
    assert.equal(v.name, 'demo');
    assert.equal(v.sha256.length, 64);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('Linux deb/flatpak/AppImage generators produce valid metadata', () => {
  const project = { name: 'demo', title: 'Demo App', permissions: { network: true, notifications: true, tray: true } };
  const ctrl = debianControl(project, '0.6.6', 'amd64');
  assert.match(ctrl, /Package: demo/);
  assert.match(ctrl, /Architecture: amd64/);
  const fp = flatpakManifest(project, '0.6.6');
  assert.equal(fp['app-id'], 'dev.rendrix.demo');
  assert.ok(fp['finish-args'].includes('--share=network'));
  assert.ok(fp['finish-args'].includes('--talk-name=org.freedesktop.Notifications'));
  const ai = appImageFiles(project);
  assert.match(ai.appRun, /usr\/bin\/demo/);
  assert.match(ai.desktop, /\[Desktop Entry\]/);
});
