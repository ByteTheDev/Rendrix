import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { spawnSync } from 'node:child_process';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import {
  collectDoctorReport,
  compareVersions,
  detectPlatformCapabilities,
  inspectProjectConfig,
  parseRuntimeDoctor,
} from '../src/app/commands.mjs';

const CLI_BIN = path.resolve(import.meta.dirname, '..', 'bin', 'rendrix.mjs');
const cleanup = dir => rm(dir, { recursive: true, force: true });

async function makeTempDir(files = {}) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-doctor-test-'));
  for (const [name, content] of Object.entries(files)) {
    await writeFile(path.join(dir, name), content);
  }
  return dir;
}

const okProbe = (overrides = {}) => ({
  platform: 'linux',
  arch: 'x64',
  env: { DISPLAY: ':0' },
  nodeVersion: 'v22.0.0',
  cliVersion: '0.6.6',
  typescriptVersion: '5.9.3',
  runtime: '/fake/rendrix-runtime',
  androidSdk: null,
  runRuntimeDoctor: () => ({
    status: 0,
    stderr: '',
    stdout: [
      'Runtime: rendrix-runtime 0.6.6',
      'Platform: linux-x86_64',
      'JavaScript engine: QuickJS (ES modules, async/await, promises)',
      'Enabled backends: Backends(VULKAN | GL)',
      'Native WebGPU API: unavailable (canvas.getContext(\'webgpu\') returns null; native rendering uses wgpu)',
      'GPU adapter: Test GPU (Vulkan)',
      'Graphics backend: Vulkan',
      'GPU device type: DiscreteGpu',
      'GPU driver: radv (Mesa 24.0)',
    ].join('\n'),
  }),
  probeCommand: cmd => ({ ok: true, status: 0, output: `${cmd} 1.0.0` }),
  ...overrides,
});

test('compareVersions handles match, patch, minor/major mismatch, and unknown', () => {
  assert.equal(compareVersions('0.6.6', '0.6.6').status, 'ok');
  assert.equal(compareVersions('0.6.6', '0.6.6').compatible, true);

  const patch = compareVersions('0.6.6', '0.6.5');
  assert.equal(patch.status, 'warn');
  assert.equal(patch.compatible, true);
  assert.ok(patch.remediation);

  const minor = compareVersions('0.7.0', '0.6.6');
  assert.equal(minor.status, 'fail');
  assert.equal(minor.compatible, false);
  assert.ok(minor.remediation);

  const major = compareVersions('1.0.0', '0.6.6');
  assert.equal(major.status, 'fail');
  assert.equal(major.compatible, false);

  const unknown = compareVersions('0.6.6', null);
  assert.equal(unknown.status, 'info');
  assert.equal(unknown.compatible, null);
});

test('parseRuntimeDoctor parses both enriched and legacy output', () => {
  const enriched = parseRuntimeDoctor([
    'Runtime: rendrix-runtime 0.6.6',
    'Platform: win32-x86_64',
    'JavaScript engine: QuickJS (ES modules, async/await, promises)',
    'Enabled backends: Backends(VULKAN | DX12)',
    'Native WebGPU API: unavailable',
    'GPU adapter: RTX 3060 (Dx12)',
    'Graphics backend: Dx12',
    'GPU device type: DiscreteGpu',
    'GPU driver: NVIDIA (560.0)',
  ].join('\n'));
  assert.equal(enriched.version, '0.6.6');
  assert.equal(enriched.backend, 'Dx12');
  assert.equal(enriched.deviceType, 'DiscreteGpu');
  assert.equal(enriched.driver, 'NVIDIA (560.0)');
  assert.equal(enriched.enabledBackends, 'Backends(VULKAN | DX12)');
  assert.equal(enriched.nativeWebGpu, 'unavailable');

  const legacy = parseRuntimeDoctor([
    'Runtime: rendrix-runtime 0.6.5',
    'JavaScript engine: QuickJS',
    'GPU adapter: Apple M2 (Metal)',
  ].join('\n'));
  assert.equal(legacy.version, '0.6.5');
  assert.equal(legacy.adapter, 'Apple M2 (Metal)');
  assert.equal(legacy.backend, 'Metal');
  assert.equal(legacy.deviceType, null);
});

test('detectPlatformCapabilities reports display session and OS capabilities', () => {
  const headless = detectPlatformCapabilities('linux', 'x64', {});
  assert.match(headless.display, /headless/);
  assert.equal(headless.capabilities.shortcuts, true);

  const wayland = detectPlatformCapabilities('linux', 'x64', { WAYLAND_DISPLAY: 'wayland-0' });
  assert.equal(wayland.display, 'wayland (wayland-0)');

  const win = detectPlatformCapabilities('win32', 'x64', {});
  assert.equal(win.capabilities.notifications, 'Windows toasts');
  assert.equal(win.capabilities.h264Video, true);
});

test('inspectProjectConfig catches missing, valid, and malformed project configs', async () => {
  const emptyDir = await makeTempDir();
  try {
    const res = await inspectProjectConfig(emptyDir);
    assert.equal(res.present, false);
    assert.equal(res.checks[0].status, 'info');
  } finally { await cleanup(emptyDir); }

  const validDir = await makeTempDir({
    'rendrix.json': JSON.stringify({ name: 'demo', window: { width: 800, height: 600 }, permissions: { network: true } }),
    'index.html': '<html><body></body></html>',
    'tsconfig.json': JSON.stringify({ compilerOptions: { strict: true } }),
  });
  try {
    const res = await inspectProjectConfig(validDir);
    assert.equal(res.present, true);
    assert.ok(res.checks.every(c => c.status === 'ok'), JSON.stringify(res.checks));
  } finally { await cleanup(validDir); }

  const badJsonDir = await makeTempDir({ 'rendrix.json': '{ not json' });
  try {
    const res = await inspectProjectConfig(badJsonDir);
    assert.equal(res.present, true);
    assert.equal(res.checks[0].status, 'fail');
    assert.match(res.checks[0].detail, /invalid JSON/i);
    assert.ok(res.checks[0].remediation);
  } finally { await cleanup(badJsonDir); }

  const badFieldsDir = await makeTempDir({
    'rendrix.json': JSON.stringify({
      name: '123-bad',
      window: { width: 50, height: 99999 },
      permissions: { network: 'yes', bogus_perm: true },
    }),
    'tsconfig.json': '{ broken',
  });
  try {
    const res = await inspectProjectConfig(badFieldsDir);
    const byId = new Map(res.checks.map(c => [c.id, c]));
    assert.equal(byId.get('project-config').status, 'fail');
    assert.match(byId.get('project-config').detail, /name/);
    assert.match(byId.get('project-config').detail, /window\.width/);
    assert.match(byId.get('project-config').detail, /window\.height/);
    assert.match(byId.get('project-config').detail, /permissions\.network/);
    assert.match(byId.get('project-config').detail, /entry file/);
    assert.equal(byId.get('project-permissions').status, 'warn');
    assert.match(byId.get('project-permissions').detail, /bogus_perm/);
    assert.equal(byId.get('project-tsconfig').status, 'fail');
  } finally { await cleanup(badFieldsDir); }
});

test('collectDoctorReport succeeds with healthy probe and surfaces all diagnostic sections', async () => {
  const dir = await makeTempDir({
    'rendrix.json': JSON.stringify({ name: 'healthy' }),
    'index.html': '<html></html>',
  });
  try {
    const report = await collectDoctorReport(dir, { probe: okProbe() });
    assert.equal(report.ok, true);
    assert.equal(report.summary.failed, 0);
    assert.equal(report.cli.version, '0.6.6');
    assert.equal(report.runtime.version, '0.6.6');
    assert.equal(report.runtime.compatible, true);
    assert.equal(report.gpu.backend, 'Vulkan');
    assert.equal(report.gpu.deviceType, 'DiscreteGpu');
    assert.equal(report.gpu.nativeWebGpu, false);

    const ids = new Set(report.checks.map(c => c.id));
    for (const expected of ['node', 'typescript', 'runtime', 'version-compat', 'gpu-adapter', 'gpu-backend', 'native-webgpu', 'platform', 'display', 'platform-capabilities', 'rust', 'project-config']) {
      assert.ok(ids.has(expected), `missing check '${expected}'`);
    }
  } finally { await cleanup(dir); }
});

test('collectDoctorReport reports failures with actionable remediation', async () => {
  const dir = await makeTempDir();
  try {
    const report = await collectDoctorReport(dir, {
      probe: okProbe({
        nodeVersion: 'v16.0.0',
        typescriptVersion: '',
        runtime: '/fake/rendrix-runtime',
        runRuntimeDoctor: () => ({ status: 1, stdout: '', stderr: 'rendrix-runtime: no GPU adapter' }),
        probeCommand: () => ({ ok: false, status: 1, output: '' }),
        env: {},
      }),
    });
    assert.equal(report.ok, false);
    assert.ok(report.summary.failed >= 3);
    for (const c of report.checks) {
      if (c.status === 'fail') {
        assert.ok(c.remediation, `failing check '${c.id}' must include remediation`);
      }
    }
    const byId = new Map(report.checks.map(c => [c.id, c]));
    assert.equal(byId.get('display').status, 'warn');
    assert.equal(byId.get('rust').status, 'info');
    assert.equal(byId.get('runtime-self-check').status, 'fail');
    assert.match(byId.get('runtime-self-check').remediation, /Vulkan|Mesa|EGL/i);
  } finally { await cleanup(dir); }
});

test('collectDoctorReport flags incompatible runtime version and software GPU', async () => {
  const dir = await makeTempDir();
  try {
    const report = await collectDoctorReport(dir, {
      probe: okProbe({
        cliVersion: '0.7.0',
        runRuntimeDoctor: () => ({
          status: 0,
          stderr: '',
          stdout: [
            'Runtime: rendrix-runtime 0.6.6',
            'GPU adapter: llvmpipe (Vulkan)',
            'Graphics backend: Vulkan',
            'GPU device type: Cpu',
          ].join('\n'),
        }),
      }),
    });
    assert.equal(report.ok, false);
    const byId = new Map(report.checks.map(c => [c.id, c]));
    assert.equal(byId.get('version-compat').status, 'fail');
    assert.ok(byId.get('version-compat').remediation);
    assert.equal(byId.get('gpu-adapter').status, 'warn');
    assert.match(byId.get('gpu-adapter').remediation, /software|virtual/i);
  } finally { await cleanup(dir); }
});

test('rendrix doctor --json emits valid JSON with no ANSI codes', async () => {
  const dir = await makeTempDir({ 'rendrix.json': '{ bad json' });
  try {
    const res = spawnSync(process.execPath, [CLI_BIN, 'doctor', dir, '--json'], { encoding: 'utf8' });
    assert.ok(res.status === 0 || res.status === 1);
    assert.doesNotMatch(res.stdout, /\x1b\[/, 'JSON output must not contain ANSI escape codes');
    const report = JSON.parse(res.stdout);
    assert.equal(typeof report.ok, 'boolean');
    assert.equal(typeof report.summary.failed, 'number');
    assert.ok(Array.isArray(report.checks));
    const proj = report.checks.find(c => c.id === 'project-config');
    assert.equal(proj.status, 'fail');
    assert.equal(res.status, 1);
  } finally { await cleanup(dir); }
});
