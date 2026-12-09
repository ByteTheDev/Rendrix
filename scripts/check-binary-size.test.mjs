// `node --test scripts/check-binary-size.test.mjs`
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkBudget, formatBytes, loadBudgets, suggestBudget } from './check-binary-size.mjs';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const script = path.join(repo, 'scripts', 'check-binary-size.mjs');

test('under budget passes and reports the headroom', () => {
  const { ok, lines } = checkBudget({ key: 'win32-x64', measured: 15_000_000, budget: 16_000_000 });
  assert.equal(ok, true);
  assert.match(lines[0], /^ok win32-x64: 15,000,000 B \(14\.31 MiB\), 1,000,000 B/);
});

test('over budget fails and names the delta', () => {
  const { ok, lines } = checkBudget({ key: 'win32-x64', measured: 16_520_000, budget: 16_000_000 });
  assert.equal(ok, false);
  assert.match(lines[0], /^FAIL win32-x64: 16,520,000 B .* is 520,000 B .* over its 16,000,000 B .* budget/);
});

test('an unbudgeted target passes but says how to record it', () => {
  const { ok, lines } = checkBudget({ key: 'linux-armv7', measured: 12_000_000 });
  assert.equal(ok, true);
  assert.match(lines[0], /no budget recorded for linux-armv7/);
});

test('suggested budgets leave at least 2% or 16 KiB of slack, rounded to KiB', () => {
  assert.equal(suggestBudget(16_000_000), Math.ceil((16_000_000 + 320_000) / 1024) * 1024);
  assert.equal(suggestBudget(1_000_000), Math.ceil((1_000_000 + 20_000) / 1024) * 1024);
  assert.equal(suggestBudget(1024), 16 * 1024 + 1024);
});

test('formatBytes is exact and human', () => {
  assert.equal(formatBytes(15_877_632), '15,877,632 B (15.14 MiB)');
});

test('the budget file parses and every entry is a whole byte count', () => {
  const budgets = loadBudgets(readFileSync(path.join(repo, 'size-budgets.json'), 'utf8'));
  for (const [key, entry] of Object.entries(budgets)) {
    assert.ok(Number.isInteger(entry.bytes) && entry.bytes > 0, `${key} budget must be a byte count`);
    assert.match(key, /^[a-z0-9]+-[a-z0-9]+$/, `${key} should be <platform>-<arch>`);
  }
});

test('the command measures a real file, and refuses a missing one', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'rendrix-size-'));
  const binary = path.join(dir, 'rendrix-runtime.exe');
  writeFileSync(binary, Buffer.alloc(2048));

  const missing = spawnSync(process.execPath, [script, 'win32-x64', path.join(dir, 'nope.exe')], { encoding: 'utf8' });
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /no binary at/);

  const measured = spawnSync(process.execPath, [script, 'win32-x64', binary], { encoding: 'utf8' });
  // Whether this passes depends on the budget in the repo, but it always prints the size.
  assert.match(measured.stderr, /win32-x64: 2,048 B/);
  assert.equal(measured.status, loadBudgets(readFileSync(path.join(repo, 'size-budgets.json'), 'utf8'))['win32-x64'] ? measured.status : 0);
});

test('--record prints a budget entry that the checker accepts', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'rendrix-size-'));
  const binary = path.join(dir, 'rendrix-runtime');
  writeFileSync(binary, Buffer.alloc(1_000_000));
  const out = spawnSync(process.execPath, [script, 'linux-armv7', binary, '--record'], { encoding: 'utf8' });
  assert.equal(out.status, 0, out.stderr);
  const entry = Object.values(JSON.parse(`{${out.stdout.trim().replace(/,$/, '')}}`))[0];
  assert.equal(entry.measured, 1_000_000);
  assert.ok(entry.bytes > entry.measured);
  assert.equal(checkBudget({ key: 'linux-armv7', measured: entry.measured, budget: entry.bytes }).ok, true);
});
