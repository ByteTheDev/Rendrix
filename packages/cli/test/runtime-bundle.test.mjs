// The CLI ships desktop runtimes inside the npm package (runtime/<target key>/). These tests pin
// the lookup order and the packaging wiring without needing a real runtime binary.

import test from 'node:test';
import assert from 'node:assert/strict';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { currentTarget, resolveTarget, isCrossTarget } from '../src/app/target.mjs';
import { findRuntime } from '../src/app/commands.mjs';

const cliRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ENV_KEYS = ['RENDRIX_RUNTIME', 'RENDRIX_HOME'];

async function withEnv(overrides, fn) {
  const saved = Object.fromEntries(ENV_KEYS.map(k => [k, process.env[k]]));
  for (const k of ENV_KEYS) delete process.env[k];
  Object.assign(process.env, overrides);
  try { return await fn(); } finally {
    for (const k of ENV_KEYS) {
      if (saved[k] === undefined) delete process.env[k];
      else process.env[k] = saved[k];
    }
  }
}

// A file standing in for a runtime; findRuntime only checks that it exists.
async function fakeBundle(dir, target) {
  const file = path.join(dir, target.key, 'rendrix-runtime' + target.exe);
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, 'stand-in');
  return file;
}

// A desktop target that is not the host, so the test exercises the cross-target path.
function otherDesktopTarget() {
  const host = currentTarget();
  const key = host.platform === 'win32' ? 'linux-x64' : 'win32-x64';
  return resolveTarget(key);
}

test('a runtime shipped in the package is found for the host', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-bundle-'));
  try {
    const host = currentTarget();
    const file = await fakeBundle(dir, host);
    await withEnv({}, () => assert.equal(findRuntime(host, { bundleDir: dir }), file));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('a shipped runtime is used for cross-packaging too, because it is keyed by target', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-bundle-'));
  try {
    const target = otherDesktopTarget();
    assert.equal(isCrossTarget(target), true);
    const file = await fakeBundle(dir, target);
    await withEnv({}, () => assert.equal(findRuntime(target, { bundleDir: dir }), file));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('RENDRIX_RUNTIME overrides the shipped runtime', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-bundle-'));
  try {
    const host = currentTarget();
    await fakeBundle(dir, host);
    const override = path.join(dir, 'custom-runtime' + host.exe);
    await writeFile(override, 'stand-in');
    await withEnv({ RENDRIX_RUNTIME: override }, () => assert.equal(findRuntime(host, { bundleDir: dir }), override));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('no runtime is reported for a target the package does not ship', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-bundle-'));
  try {
    const target = otherDesktopTarget();
    // Nothing in the empty bundle and no RENDRIX_HOME: a cross target has no other source.
    await withEnv({}, () => assert.equal(findRuntime(target, { bundleDir: dir }), null));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the package manifest includes the runtime directory and stages it on prepack', async () => {
  const manifest = JSON.parse(await readFile(path.join(cliRoot, 'package.json'), 'utf8'));
  assert.ok(manifest.files.includes('runtime'), 'files must include runtime');
  assert.match(manifest.scripts.prepack, /stage-cli-runtime\.mjs --prepack/);
  assert.match(manifest.scripts.postpack, /stage-cli-runtime\.mjs --clean/);
});
