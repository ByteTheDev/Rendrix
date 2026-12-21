// Extended Developer Experience CLI commands (Phase 8):
// info, inspect, benchmark, profile, test, upgrade.

import os from 'node:os';
import path from 'node:path';
import { readFile, stat } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { findRuntime } from './commands.mjs';
import { loadProject, bundleStats } from './build.mjs';
import { verifyPackage } from './supply-chain.mjs';
import { auditProject, checkElectronMigration, validateConfig } from './audit.mjs';

export async function infoCmd(dir, opts = {}, cliVersion = '0.6.6') {
  const rt = findRuntime();
  let project = null;
  let configValidation = null;
  const manifest = path.join(dir, 'rendrix.json');
  if (existsSync(manifest)) {
    const raw = JSON.parse(await readFile(manifest, 'utf8'));
    configValidation = validateConfig(raw);
    project = { name: raw.name, entry: raw.entry || 'index.html', permissions: raw.permissions || {} };
  }
  const rtBytes = rt ? (await stat(rt)).size : null;
  const payload = {
    cliVersion,
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    cpus: os.cpus().length,
    totalMemoryBytes: os.totalmem(),
    runtimePath: rt,
    runtimeBytes: rtBytes,
    project,
    configValidation,
  };
  if (opts.json) {
    console.log(JSON.stringify(payload, null, 2));
  } else {
    console.log(`Rendrix CLI: ${cliVersion}`);
    console.log(`Host: ${payload.platform}/${payload.arch} (${payload.cpus} CPUs, ${(payload.totalMemoryBytes / 1024 ** 3).toFixed(1)} GiB RAM)`);
    console.log(`Node: ${payload.node}`);
    console.log(`Runtime: ${rt ? `${rt} (${(rtBytes / 1024 ** 2).toFixed(2)} MiB)` : 'not built'}`);
    if (project) {
      console.log(`Project: ${project.name} (entry: ${project.entry})`);
      console.log(`Config valid: ${configValidation.valid}`);
    }
  }
  return 0;
}

export async function inspectCmd(target, opts = {}) {
  const full = path.resolve(target);
  if (!existsSync(full)) throw new Error(`inspect: '${target}' does not exist`);
  const st = await stat(full);
  let result;
  if (st.isDirectory()) {
    const project = await loadProject(full);
    result = {
      kind: 'project',
      name: project.name,
      title: project.title,
      entry: project.entry,
      window: { width: project.width, height: project.height },
      permissions: project.permissions,
    };
  } else if (full.endsWith('.rdxapp')) {
    const bundle = JSON.parse(await readFile(full, 'utf8'));
    result = {
      kind: 'bundle',
      format: bundle.format,
      name: bundle.name,
      stats: bundleStats(bundle),
      permissions: bundle.permissions || {},
      modules: Object.keys(bundle.modules || {}).sort(),
      assets: Object.keys(bundle.assets || {}).sort(),
    };
  } else {
    result = { kind: 'package', ...(await verifyPackage(full)) };
  }
  console.log(opts.json ? JSON.stringify(result, null, 2) : JSON.stringify(result, null, 2));
  return 0;
}

export async function benchmarkCmd(dir, opts = {}) {
  const rt = findRuntime();
  if (!rt) throw new Error('benchmark requires a built rendrix-runtime binary');
  const items = Number(opts._?.[0]) || 1000;
  const r = spawnSync(rt, ['bench', String(items)], { encoding: 'utf8' });
  if (opts.json) {
    console.log(JSON.stringify({ exitCode: r.status, items, stdout: r.stdout, stderr: r.stderr }, null, 2));
  } else {
    process.stdout.write(r.stdout || '');
    process.stderr.write(r.stderr || '');
  }
  return r.status ?? 1;
}

export async function profileCmd(target, opts = {}) {
  const rt = findRuntime();
  if (!rt) throw new Error('profile requires a built rendrix-runtime binary');
  const tmpOut = path.join(os.tmpdir(), `rendrix-profile-${Date.now()}.json`);
  const t0 = Date.now();
  const r = spawnSync(rt, ['run', path.resolve(target), '--headless', '--inspect', tmpOut], { encoding: 'utf8' });
  const elapsedMs = Date.now() - t0;
  let snap = null;
  if (existsSync(tmpOut)) {
    snap = JSON.parse(await readFile(tmpOut, 'utf8'));
  }
  const out = { exitCode: r.status, wallClockMs: elapsedMs, snapshot: snap };
  console.log(JSON.stringify(out, null, 2));
  return r.status ?? 1;
}

export async function testCmd(dir, opts = {}) {
  const r = spawnSync(process.execPath, ['--test'], { cwd: path.resolve(dir), stdio: opts.json ? 'pipe' : 'inherit', encoding: 'utf8' });
  if (opts.json) {
    console.log(JSON.stringify({ exitCode: r.status, stdout: r.stdout, stderr: r.stderr }, null, 2));
  }
  return r.status ?? 1;
}

export async function auditCmd(dir, opts = {}) {
  const res = await auditProject(dir);
  if (opts.json) {
    console.log(JSON.stringify(res, null, 2));
  } else {
    console.log(`Audit: ${res.summary.total} finding(s) (${res.summary.high} high, ${res.summary.medium} medium, ${res.summary.low} low)`);
    for (const f of res.findings) {
      console.log(`  [${f.severity.toUpperCase()}] ${f.file}: ${f.message} (${f.rule})`);
    }
  }
  return res.ok ? 0 : 1;
}

export async function migrateCmd(dir, opts = {}) {
  const res = await checkElectronMigration(dir);
  if (opts.json) {
    console.log(JSON.stringify(res, null, 2));
  } else if (res.ready) {
    console.log('No Electron or Node.js compatibility blockers detected.');
  } else {
    console.log(`Migration findings (${res.findings.length}):`);
    for (const f of res.findings) {
      console.log(`  ${f.file} [${f.api}]: ${f.suggestion}`);
    }
  }
  return res.ready ? 0 : 1;
}

export function upgradeCmd(opts = {}, cliVersion = '0.6.6') {
  const msg = {
    currentVersion: cliVersion,
    note: 'Rendrix does not auto-overwrite global installs. Update via git pull + npm run runtime, or download a verified release.',
  };
  console.log(opts.json ? JSON.stringify(msg, null, 2) : `Rendrix ${cliVersion}\n${msg.note}`);
  return 0;
}
