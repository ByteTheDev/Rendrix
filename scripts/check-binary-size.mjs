// Keep the shipped runtime from growing silently.
//
//   node scripts/check-binary-size.mjs <target-key> <path/to/rendrix-runtime[.exe]>
//
// Compares the binary against its budget in size-budgets.json and fails with the delta when it is
// over. A target with no recorded budget is reported and passes, so a new packaging target shows
// up in the log (with the number to paste in) instead of failing a release nobody can fix.
//
//   --record   print the budget entries for the binaries passed, measured + FRACTION slack
//   --summary  also append a line to $GITHUB_STEP_SUMMARY for the job page
import { readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const BUDGET_FILE = 'size-budgets.json';
/** Headroom added by --record: 2% of the measured size, at least 16 KiB. */
export const SLACK = 0.02;

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export function loadBudgets(text) {
  const parsed = JSON.parse(text);
  if (!parsed || typeof parsed.budgets !== 'object') throw new Error(`${BUDGET_FILE}: missing a "budgets" object`);
  return parsed.budgets;
}

export function formatBytes(n) {
  const mib = n / (1024 * 1024);
  return `${n.toLocaleString('en-US')} B (${mib.toFixed(2)} MiB)`;
}

/**
 * @param {{ key: string, measured: number, budget?: number }} input
 * @returns {{ ok: boolean, lines: string[] }}
 */
export function checkBudget({ key, measured, budget }) {
  const lines = [];
  if (!budget) {
    lines.push(`no budget recorded for ${key}: ${formatBytes(measured)} — add it to ${BUDGET_FILE}`);
    return { ok: true, lines };
  }
  const delta = measured - budget;
  if (delta > 0) {
    lines.push(`FAIL ${key}: ${formatBytes(measured)} is ${formatBytes(delta)} over its ${formatBytes(budget)} budget`);
    lines.push('  Either shrink the binary or raise the budget in size-budgets.json in a PR that says why.');
    return { ok: false, lines };
  }
  lines.push(`ok ${key}: ${formatBytes(measured)}, ${formatBytes(-delta)} under its ${formatBytes(budget)} budget`);
  return { ok: true, lines };
}

export function suggestBudget(measured) {
  const slack = Math.max(16 * 1024, Math.round(measured * SLACK));
  return Math.ceil((measured + slack) / 1024) * 1024;
}

const argv = process.argv.slice(2);
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const record = argv.includes('--record');
  const summary = argv.includes('--summary');
  const args = argv.filter((a) => !a.startsWith('--'));
  if (args.length !== 2 || args.length % 2 !== 0) {
    console.error(`usage: node scripts/check-binary-size.mjs <target-key> <binary> [--record] [--summary]`);
    process.exit(2);
  }
  const [key, file] = args;
  let measured;
  try {
    measured = statSync(path.resolve(file)).size;
  } catch {
    console.error(`no binary at ${file}`);
    process.exit(2);
  }
  if (record) {
    console.log(`"${key}": { "bytes": ${suggestBudget(measured)}, "measured": ${measured}, "date": "${new Date().toISOString().slice(0, 10)}" },`);
    process.exit(0);
  }
  const budgets = loadBudgets(readFileSync(path.join(repo, BUDGET_FILE), 'utf8'));
  const result = checkBudget({ key, measured, budget: budgets[key]?.bytes });
  for (const line of result.lines) console.error(line);
  if (summary && process.env.GITHUB_STEP_SUMMARY) {
    const { appendFileSync } = await import('node:fs');
    const status = result.ok ? '✅' : '❌';
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `| ${status} \`${key}\` | ${formatBytes(measured)} | ${budgets[key]?.bytes ? formatBytes(budgets[key].bytes) : 'unbudgeted'} |\n`);
  }
  process.exit(result.ok ? 0 : 1);
}
