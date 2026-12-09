// The places a Rendrix version lives, and the pure text transforms that move it.
//
// Every transform rewrites only the version token in place, so comments, ordering and the
// file's own line endings survive untouched. `scripts/release.mjs` applies these to the
// working tree; `scripts/release.test.mjs` runs them over fixture text.

export const CRATES = [
  'rendrix-core',
  'rendrix-css',
  'rendrix-dom',
  'rendrix-gfx',
  'rendrix-js',
  'rendrix-layout',
  'rendrix-media',
  'rendrix-runtime',
  'rendrix-web',
];

/**
 * A version target finds one or more tokens in a file.
 * `find(text)` returns `{ label, version, start, end }` spans covering exactly the token
 * characters, so the rewrite is a splice and nothing else in the file moves.
 * @typedef {{ file: string, label: string, find: (text: string) => { label: string, version: string, start: number, end: number }[] }} VersionTarget
 */

/** One token found by `firstMatch`, quoted with `quote`. */
function token(re, quote = '"') {
  return (text) => {
    const m = re.exec(text);
    if (!m) return [];
    const start = m.index + m[1].length + quote.length;
    return [{ version: m[2], start, end: start + m[2].length }];
  };
}

/** @param {string} file @param {string} label @param {VersionTarget['find']} find @returns {VersionTarget} */
const target = (file, label, find) => ({ file, label, find: (text) => find(text).map((t) => ({ ...t, label: t.label ?? label })) });

const manifestVersion = (file, label) =>
  // The first top-level "version" in the manifest: workspace members under packages/ keep
  // their own, and they are separate targets.
  target(file, label, token(/^(\s*"version":\s*)"([^"]+)"/m));

const cargoWorkspaceVersion = target(
  'engine/Cargo.toml',
  '[workspace.package] version (inherited by all nine crates)',
  token(/(\[workspace\.package\][^[]*?^version = )"([^"]+)"/m),
);

const cargoLockVersions = target('engine/Cargo.lock', 'Cargo.lock rendrix-* package versions', (text) => {
  const found = [];
  for (const crate of CRATES) {
    const m = new RegExp(`(name = "${crate}"\\r?\\nversion = )"([^"]+)"`).exec(text);
    if (!m) throw new Error(`${crate} has no package entry in engine/Cargo.lock`);
    const start = m.index + m[1].length + 1;
    found.push({ label: `${crate} in engine/Cargo.lock`, version: m[2], start, end: start + m[2].length });
  }
  return found;
});

const preludeVersion = target(
  'engine/crates/rendrix-js/src/prelude/web.js',
  '`rendrix.version` in the JS prelude',
  token(/(version: )'([^']+)'( *, *engine: 'rendrix')/, "'"),
);

const bunLockVersions = target('bun.lock', 'bun.lock workspace package versions', (text) => {
  const found = [];
  for (const workspace of ['packages/cli', 'packages/types']) {
    const m = new RegExp(`("${workspace.replace('/', '\\/')}": \\{[\\s\\S]*?"version": )"([^"]+)"`).exec(text);
    if (!m) throw new Error(`${workspace} has no workspace entry in bun.lock`);
    const start = m.index + m[1].length + 1;
    found.push({ label: `${workspace} in bun.lock`, version: m[2], start, end: start + m[2].length });
  }
  return found;
});

/** @type {VersionTarget[]} */
export const VERSION_TARGETS = [
  manifestVersion('package.json', 'root package.json version'),
  manifestVersion('packages/cli/package.json', 'packages/cli package.json version'),
  manifestVersion('packages/types/package.json', 'packages/types package.json version'),
  cargoWorkspaceVersion,
  cargoLockVersions,
  preludeVersion,
  bunLockVersions,
];

/** @param {Map<string, string>} files path → text @returns {{ file: string, label: string, version: string }[]} */
export function readVersions(files) {
  const out = [];
  for (const { file, label, find } of VERSION_TARGETS) {
    const text = files.get(file);
    if (text === undefined) throw new Error(`missing file ${file}`);
    const found = find(text);
    if (!found.length) throw new Error(`${file}: could not find ${label}`);
    for (const token of found) out.push({ file, label: token.label, version: token.version });
  }
  return out;
}

/**
 * Rewrite every version target to `version`.
 * @param {Map<string, string>} files path → text
 * @param {string} version
 * @returns {{ files: Map<string, string>, edits: { file: string, label: string, from: string, to: string }[] }}
 */
export function bumpVersions(files, version) {
  const out = new Map(files);
  const edits = [];
  for (const { file, label, find } of VERSION_TARGETS) {
    const text = out.get(file);
    if (text === undefined) throw new Error(`missing file ${file}`);
    const found = find(text);
    // A target that finds nothing is a broken release, not a no-op: the token moved or the
    // file was restructured, and shipping would leave that place stale.
    if (!found.length) throw new Error(`${file}: could not find ${label} to bump`);
    let next = text;
    // Splice from the end so earlier spans keep their offsets.
    for (const token of found.sort((a, b) => b.start - a.start)) {
      if (token.version === version) continue;
      next = next.slice(0, token.start) + version + next.slice(token.end);
      edits.push({ file, label: token.label, from: token.version, to: version });
    }
    out.set(file, next);
  }
  return { files: out, edits };
}

/** Semantic versions as three integers, or null. Accepts `1.2.3` and `1.2.3-rc.1`. */
export function parseVersion(v) {
  const m = /^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$/.exec(v);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

/**
 * Resolve the next version from an explicit semver or one of the bump words.
 * @param {string} current
 * @param {string} request
 */
export function nextVersion(current, request) {
  const cur = parseVersion(current);
  if (!cur) throw new Error(`current version '${current}' is not semver`);
  if (request === 'major') return `${cur[0] + 1}.0.0`;
  if (request === 'minor') return `${cur[0]}.${cur[1] + 1}.0`;
  if (request === 'patch') return `${cur[0]}.${cur[1]}.${cur[2] + 1}`;
  const next = parseVersion(request);
  if (!next) throw new Error(`'${request}' is not a version or one of major|minor|patch`);
  const cmp = next[0] - cur[0] || next[1] - cur[1] || next[2] - cur[2];
  if (cmp <= 0) throw new Error(`${request} is not newer than ${current}`);
  return request;
}
