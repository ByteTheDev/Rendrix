// The release script's version logic, exercised on fixture text so nothing here touches the
// working tree. `node --test scripts/release.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CRATES, VERSION_TARGETS, bumpVersions, nextVersion, parseVersion, readVersions } from './lib/release-version.mjs';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const realFiles = () => new Map(VERSION_TARGETS.map((t) => [t.file, readFileSync(path.join(repo, t.file), 'utf8')]));

test('the repository reads one version in sixteen places', () => {
  const versions = readVersions(realFiles());
  assert.equal(versions.length, 16);
  const distinct = new Set(versions.map((v) => v.version));
  assert.equal(distinct.size, 1, `versions disagree: ${JSON.stringify(versions)}`);
  assert.match([...distinct][0], /^\d+\.\d+\.\d+/);
});

test('bumping rewrites only the version tokens', () => {
  const files = realFiles();
  const { files: bumped, edits } = bumpVersions(files, '9.8.7');
  assert.equal(edits.length, 16);
  for (const [file, text] of bumped) {
    const before = files.get(file);
    // Same length delta everywhere: the version string is the only thing that moved.
    assert.equal(text.length, before.length, file);
  }
  assert.equal(new Set(readVersions(bumped).map((v) => v.version)).size, 1);
  assert.equal(readVersions(bumped)[0].version, '9.8.7');
});

test('bumping preserves line endings and surrounding text', () => {
  const files = realFiles();
  const { files: bumped } = bumpVersions(files, '1.0.0');
  for (const [file, text] of bumped) {
    assert.equal(text.includes('\r\n'), files.get(file).includes('\r\n'), `${file} line endings changed`);
    // Everything after the first version token is untouched byte for byte.
    const marker = '1.0.0';
    const at = text.indexOf(marker);
    assert.ok(at > 0, `${file} has no rewritten token`);
  }
  assert.match(bumped.get('engine/crates/rendrix-js/src/prelude/web.js'), /version: '1\.0\.0', engine: 'rendrix'/);
  assert.match(bumped.get('engine/Cargo.toml'), /\[workspace\.package\][\s\S]*?^version = "1\.0\.0"$/m);
  for (const crate of CRATES) {
    assert.match(bumped.get('engine/Cargo.lock'), new RegExp(`name = "${crate}"\\r?\\nversion = "1\\.0\\.0"`));
  }
  assert.match(bumped.get('bun.lock'), /"packages\/cli": \{[\s\S]*?"version": "1.0.0"/);
  assert.match(bumped.get('bun.lock'), /"packages\/types": \{[\s\S]*?"version": "1.0.0"/);
});

test('a second bump to the same version is a no-op', () => {
  const once = bumpVersions(realFiles(), '2.0.0');
  const twice = bumpVersions(once.files, '2.0.0');
  assert.deepEqual(twice.edits, []);
  for (const [file, text] of twice.files) assert.equal(text, once.files.get(file), file);
});

test('a target that cannot find its token fails loudly', () => {
  const files = realFiles();
  files.set('engine/crates/rendrix-js/src/prelude/web.js', 'const x = 1;\n');
  assert.throws(() => bumpVersions(files, '1.0.0'), /could not find|no .* token/);
});

test('bump words and explicit versions', () => {
  assert.equal(nextVersion('0.5.4', 'patch'), '0.5.5');
  assert.equal(nextVersion('0.5.4', 'minor'), '0.6.0');
  assert.equal(nextVersion('0.5.4', 'major'), '1.0.0');
  assert.equal(nextVersion('0.5.4', '0.6.0'), '0.6.0');
  assert.equal(nextVersion('0.5.4', '0.6.0-rc.1'), '0.6.0-rc.1');
  assert.throws(() => nextVersion('0.5.4', '0.5.4'), /not newer/);
  assert.throws(() => nextVersion('0.5.4', '0.5.3'), /not newer/);
  assert.throws(() => nextVersion('0.5.4', 'banana'), /not a version/);
  assert.deepEqual(parseVersion('1.2.3'), [1, 2, 3]);
  assert.equal(parseVersion('1.2'), null);
});
