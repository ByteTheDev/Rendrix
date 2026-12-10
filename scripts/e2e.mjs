#!/usr/bin/env node
// End-to-end check of an example app: compile it, run it in the real runtime on the GPU (headless
// offscreen target), replay the example's `e2e.json` through the same input path the window driver
// uses, and require every expectation to hold. Screenshots land in `.rendrix-shots/`.
//
//   node scripts/e2e.mjs                 # examples/app-counter
//   node scripts/e2e.mjs app-3d          # any examples/<name> that has an e2e.json
//   node scripts/e2e.mjs --all           # every example with an e2e.json, in name order
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, findRuntime } from '../packages/cli/src/app/commands.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const examples = path.join(root, 'examples');
const argv = process.argv.slice(2);
// `E2E_SKIP=app-3d,other` drops examples a machine cannot run: the 3D walkthrough probes pixels a
// software adapter (Microsoft Basic Render Driver on a CI runner) does not draw.
const skip = new Set((process.env.E2E_SKIP || '').split(',').map((s) => s.trim()).filter(Boolean));
const names = argv.includes('--all')
  ? readdirSync(examples).filter((n) => existsSync(path.join(examples, n, 'e2e.json')) && !skip.has(n)).sort()
  : [argv.find((a) => !a.startsWith('--')) || 'app-counter'];
for (const name of skip) if (existsSync(path.join(examples, name, 'e2e.json'))) console.log(`[e2e] ${name}: skipped (E2E_SKIP)`);

const runtime = findRuntime();
if (!runtime) { console.error('runtime not built: npm run runtime'); process.exit(2); }

let failed = 0;
for (const name of names) {
  const dir = path.join(examples, name);
  const script = path.join(dir, 'e2e.json');
  if (!existsSync(script)) { console.error(`${name}: no e2e.json`); failed = 1; continue; }
  const shots = path.join(root, '.rendrix-shots', name);
  mkdirSync(shots, { recursive: true });
  console.log(`\n[e2e] ${name}`);
  const { out } = await build(dir, { typecheck: true });
  const r = spawnSync(runtime, ['run', out, '--headless', '--script', script, '--screenshot', path.join(shots, 'e2e-final.png'), '--size', '560x520'], { stdio: 'inherit' });
  if (r.status !== 0) { console.error(`[e2e] ${name} failed (${r.status ?? 'signal'})`); failed = 1; }
}
process.exit(failed);
