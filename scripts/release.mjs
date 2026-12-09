// Cut a Rendrix release in the working tree.
//
//   npm run release -- 0.6.0              bump, regenerate docs, commit `chore(release): 0.6.0`
//   npm run release -- minor --dry-run    print every edit and change nothing
//   npm run release -- --check            verify every version token agrees (CI and the tag job)
//
// Bumping rewrites: root package.json, packages/cli and packages/types package.json,
// [workspace.package] in engine/Cargo.toml, the nine rendrix-* entries in engine/Cargo.lock,
// `rendrix.version` in the JS prelude and the two workspace entries in bun.lock. It then
// regenerates the website docs and commits. It never tags, pushes or publishes: the tag is
// what starts .github/workflows/release.yml, and that is a human decision.
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { VERSION_TARGETS, bumpVersions, nextVersion, readVersions } from './lib/release-version.mjs';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const argv = process.argv.slice(2);
const flags = new Set(argv.filter((a) => a.startsWith('--')));
const positional = argv.filter((a) => !a.startsWith('--'));
const dryRun = flags.has('--dry-run');
const check = flags.has('--check');
const noCommit = flags.has('--no-commit') || dryRun;
const skipDocs = flags.has('--skip-docs');

const files = new Map(VERSION_TARGETS.map((t) => [t.file, readFileSync(path.join(repo, t.file), 'utf8')]));
const current = readVersions(files).find((v) => v.file === 'packages/cli/package.json').version;

if (check) {
  const versions = readVersions(files);
  const differs = versions.filter((v) => v.version !== current);
  if (differs.length) {
    console.error(`version ${current} (packages/cli) disagrees with:`);
    for (const d of differs) console.error(`  ${d.file}: ${d.version}  (${d.label})`);
    process.exit(1);
  }
  console.log(`${versions.length} version tokens all read ${current}`);
  process.exit(0);
}

function usage(message) {
  if (message) console.error(`${message}\n`);
  console.error(
    'usage: npm run release -- <version|major|minor|patch> [--dry-run] [--no-commit] [--skip-docs]\n' +
      '       npm run release -- --check',
  );
  process.exit(2);
}

if (positional.length !== 1) usage('expected exactly one version argument');
const request = positional[0];
let version;
try {
  version = nextVersion(current, request);
} catch (e) {
  usage(e.message);
}

const { files: bumped, edits } = bumpVersions(files, version);

if (!edits.length) {
  console.log(`already at ${version}: nothing to bump`);
  process.exit(0);
}

console.log(`${dryRun ? 'would bump' : 'bumping'} ${current} → ${version} (${edits.length} tokens)`);
for (const edit of edits) console.log(`  ${edit.file}: ${edit.from} → ${edit.to}  (${edit.label})`);

// Anything still mentioning the old version is worth a human look: a stale "0.5.4 or newer"
// note, a pinned example, or a doc line. Report it rather than rewriting prose.
// A dependency that happens to sit at the same version is not a stale Rendrix token.
const isDependencyPin = (file, line) => file === 'engine/Cargo.lock' && /^version = "[^"]+"$/.test(line.trim());
const residual = [];
for (const [file, text] of bumped) {
  text.split(/\r?\n/).forEach((line, i) => {
    if (line.includes(current) && !isDependencyPin(file, line)) residual.push(`${file}:${i + 1}: ${line.trim()}`);
  });
}
if (residual.length) {
  console.log(`\nstill mentions ${current} (review by hand):`);
  for (const line of residual) console.log(`  ${line}`);
}

if (dryRun) {
  console.log(`\ndry run: ${edits.length + 1} files would change, docs would be regenerated, then:`);
  console.log(`  git commit -m "chore(release): ${version}"`);
  process.exit(0);
}

for (const [file, text] of bumped) writeFileSync(path.join(repo, file), text);

if (!skipDocs) {
  const docs = spawnSync(process.execPath, ['website/build-docs.mjs'], { cwd: repo, stdio: 'inherit' });
  if (docs.status !== 0) {
    console.error('doc generation failed; fix it and re-run (the version bump is already written)');
    process.exit(docs.status ?? 1);
  }
  const verify = spawnSync(process.execPath, ['website/build-docs.mjs', '--check'], { cwd: repo, stdio: 'inherit' });
  if (verify.status !== 0) {
    console.error('generated docs still differ after regeneration');
    process.exit(verify.status ?? 1);
  }
}

if (noCommit) {
  console.log('\nwrote the version bump; no commit (--no-commit)');
  process.exit(0);
}

if (!existsSync(path.join(repo, '.git')) && !existsSync(path.join(repo, '..', '.git'))) usage('not a git checkout');

const tracked = ['CHANGELOG.md', ...VERSION_TARGETS.map((t) => t.file)];
const git = (...args) => {
  const r = spawnSync('git', args, { cwd: repo, encoding: 'utf8' });
  if (r.status !== 0) {
    console.error(`git ${args.join(' ')} failed: ${(r.stderr || '').trim()}`);
    process.exit(r.status ?? 1);
  }
  return r.stdout.trim();
};

// Not trimmed: porcelain pads the two status characters with a leading space that is part of
// the offset, and trimming it would eat the first letter of the first path.
const changed = spawnSync('git', ['status', '--porcelain'], { cwd: repo, encoding: 'utf8' })
  .stdout.split('\n')
  .map((line) => line.slice(3).replace(/\r$/, '').replace(/^"|"$/g, ''))
  .filter(Boolean);
const untracked = changed.filter((f) => !tracked.includes(f) && !f.startsWith('website/'));
if (untracked.length) {
  console.log(`\nwarning: unrelated changes are present and will NOT be committed:\n  ${untracked.join('\n  ')}`);
}

// Stage the version files plus whatever doc generation rewrote, and nothing else.
const stage = [...new Set([...tracked.filter((f) => changed.includes(f)), ...changed.filter((f) => f.startsWith('website/'))])];
git('add', '--', ...stage);
git('commit', '-m', `chore(release): ${version}`);
console.log(`\ncommitted chore(release): ${version}\nnext: git tag -a v${version} -m v${version} && git push origin main --follow-tags`);
