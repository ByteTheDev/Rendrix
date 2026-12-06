#!/usr/bin/env node
// Stage the desktop runtimes that ship inside the npm package @renasine-studios/rendrix.
//
//   packages/cli/runtime/<target key>/rendrix-runtime[.exe]
//
// The CLI looks there before any developer build, so `npm i -g @renasine-studios/rendrix` works
// without a Rust toolchain. The directory is git-ignored and filled only for a publish:
//
//   node scripts/stage-cli-runtime.mjs                       host build (engine/target/release)
//   node scripts/stage-cli-runtime.mjs win32-x64=path/to/rendrix-runtime.exe linux-x64=path/...
//   node scripts/stage-cli-runtime.mjs --check               report what is staged (exit 1 if none)
//   node scripts/stage-cli-runtime.mjs --prepack             host build if nothing is staged, then check
//                                                            (run by npm before `npm pack` / `npm publish`)
//   node scripts/stage-cli-runtime.mjs --clean               remove packages/cli/runtime (run after publish)
//
// A release should stage every desktop key from its own build machines before publishing; a
// partial set is reported, never hidden. Mobile runtimes are not bundled: they are packaged into
// apps by `rendrix package --target android-* | ios-*`.

import { chmod, copyFile, mkdir, rm, stat } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { currentTarget, resolveTarget, supportedTargets } from '../packages/cli/src/app/target.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const stagedDir = path.join(root, 'packages', 'cli', 'runtime');
const fail = message => { console.error(`error: ${message}`); process.exit(1); };

const desktopKeys = supportedTargets().filter(key => {
  const { platform } = resolveTarget(key);
  return platform !== 'android' && platform !== 'ios';
});

const binaryName = key => 'rendrix-runtime' + resolveTarget(key).exe;

async function stage(key, source) {
  let target;
  try { target = resolveTarget(key); } catch (error) { fail(error.message); }
  if (!desktopKeys.includes(target.key)) fail(`${key} is not a desktop target; only ${desktopKeys.join(', ')} are bundled`);
  const info = await stat(source).catch(() => null);
  if (!info?.isFile()) fail(`${source} is not a file`);
  const dir = path.join(stagedDir, target.key);
  await mkdir(dir, { recursive: true });
  const dest = path.join(dir, binaryName(target.key));
  await copyFile(source, dest);
  await chmod(dest, 0o755);
  console.log(`staged ${target.key}: ${path.relative(root, source)} → ${path.relative(root, dest)}`);
}

function staged() {
  if (!existsSync(stagedDir)) return [];
  return desktopKeys.filter(key => existsSync(path.join(stagedDir, key, binaryName(key))));
}

function report() {
  const have = staged();
  if (!have.length) {
    console.error(`error: no desktop runtime is staged in ${path.relative(root, stagedDir)}/; the published CLI would not be able to run apps`);
    process.exit(1);
  }
  const missing = desktopKeys.filter(key => !have.includes(key));
  console.log(`bundled runtimes: ${have.join(', ')}`);
  if (missing.length) console.warn(`warning: not bundled (CLI on these platforms needs RENDRIX_HOME or a local build): ${missing.join(', ')}`);
}

const args = process.argv.slice(2);

if (args.includes('--clean')) {
  await rm(stagedDir, { recursive: true, force: true });
  console.log(`removed ${path.relative(root, stagedDir)}/`);
  process.exit(0);
}

const explicit = args.filter(arg => !arg.startsWith('--'));
const checkOnly = args.includes('--check');
const prepack = args.includes('--prepack');

async function stageHost() {
  const host = currentTarget();
  const source = path.join(root, 'engine', 'target', 'release', binaryName(host.key));
  if (!existsSync(source)) {
    fail(`no host build at ${path.relative(root, source)}; run \`npm run runtime\` first, or pass <target key>=<path> pairs`);
  }
  await stage(host.key, source);
}

if (explicit.length) {
  for (const pair of explicit) {
    const eq = pair.indexOf('=');
    if (eq < 1) fail(`expected <target key>=<path>, got '${pair}'`);
    await stage(pair.slice(0, eq), path.resolve(pair.slice(eq + 1)));
  }
} else if (prepack) {
  if (staged().length === 0) await stageHost();
} else if (!checkOnly) {
  await stageHost();
}

report();
