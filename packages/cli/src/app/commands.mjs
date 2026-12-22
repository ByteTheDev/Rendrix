// `rendrix` commands for application projects: init, ui, check, build, run, dev, package, clean, doctor, render.

import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, watch, statSync } from 'node:fs';
import { readFile, writeFile, mkdir, mkdtemp, readdir, copyFile, rm, stat } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { buildApp, writeBundle, bundleStats, typeCheck, loadProject, BuildError, BUNDLE_FORMAT } from './build.mjs';
import { resolveTarget, currentTarget, isCrossTarget, supportedTargets } from './target.mjs';
import { packExecutable, MAGIC, writeMacApp, zipDirectory, writeLinuxRoot, tarDirectory } from './packaging.mjs';
import { resolveIcon, icnsFromIcon, pngFromIcon } from './icon.mjs';
import { writeManifest, resolveSignCommand, signArtifact, notarizeArtifact, findSigntool, findCodesign } from '../signing.mjs';
import { buildNsis } from '../installer/nsis.mjs';
import { mobileConfig, writeApk, writeIosApp, signIosApp, writeIpa, androidSdkRoot } from './mobile.mjs';
import { renderingErrors } from './rendering.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const cliRoot = path.resolve(here, '..', '..');
const repoRoot = path.resolve(cliRoot, '..', '..');

// Keep the original public imports working for consumers of this module.
export { MAGIC, packExecutable };

const color = (c, s) => (process.stdout.isTTY ? `\x1b[${c}m${s}\x1b[0m` : s);
const ok = s => console.log(color(32, '✓'), s);
const info = s => console.log(color(36, '›'), s);
const warn = s => console.warn(color(33, '!'), s);
const fail = s => console.error(color(31, '✗'), s);

/**
 * Locate a prebuilt runtime for `target`. Local `engine/target` builds are host-only: when
 * cross-packaging we must not silently embed a binary for the wrong OS/architecture, so only
 * an explicit RENDRIX_RUNTIME / --runtime path or a RENDRIX_HOME distribution is considered.
 */
export function findRuntime(target = currentTarget()) {
  if (target.platform === 'android' || target.platform === 'ios') return findMobileRuntime(target);
  const binary = 'rendrix-runtime' + target.exe;
  const cross = isCrossTarget(target);
  const candidates = [
    process.env.RENDRIX_RUNTIME,
    !cross && path.join(repoRoot, 'engine', 'target', 'release', binary),
    !cross && path.join(repoRoot, 'engine', 'target', 'debug', binary),
    process.env.RENDRIX_HOME && path.join(process.env.RENDRIX_HOME, 'runtime', target.key, binary),
  ].filter(Boolean);
  return candidates.find(p => existsSync(p)) || null;
}

/**
 * Mobile runtimes are never the host's, so RENDRIX_RUNTIME (the desktop override) is ignored;
 * a local `engine/target/<triple>/release` build is unambiguous and may be used.
 */
function findMobileRuntime(target) {
  const binary = target.platform === 'android' ? 'librendrix_runtime.so' : 'rendrix-runtime';
  const candidates = [
    process.env.RENDRIX_HOME && path.join(process.env.RENDRIX_HOME, 'runtime', target.key, binary),
    path.join(repoRoot, 'engine', 'target', target.triple, 'release', binary),
  ].filter(Boolean);
  return candidates.find(p => existsSync(p)) || null;
}

function needRuntime(target) {
  const rt = findRuntime(target);
  if (!rt) {
    if (target.platform === 'android' || target.platform === 'ios') {
      throw new BuildError(`No runtime for ${target.key} was found. Build it with \`node scripts/build-mobile-runtime.mjs ${target.key}\` (in the Rendrix repository), set RENDRIX_HOME, or pass --runtime.`);
    }
    const hint = target && isCrossTarget(target)
      ? `No runtime for ${target.key} was found. Set RENDRIX_HOME to a distribution containing runtime/${target.key}/, or pass --runtime /path/to/rendrix-runtime${target.exe}. Local engine/target builds are host-only.`
      : 'The Rendrix runtime is not built. Run `cargo build --release -p rendrix-runtime --manifest-path engine/Cargo.toml`, or set RENDRIX_RUNTIME to a rendrix-runtime executable. `rendrix doctor` shows what was searched.';
    throw new BuildError(hint);
  }
  return rt;
}

export async function build(dir, opts = {}) {
  const t0 = Date.now();
  const { bundle, project, warnings, sources } = await buildApp(dir, { typecheck: opts.typecheck !== false, checkJs: opts.checkJs === true, nativeRelease: opts.nativeRelease });
  for (const w of warnings) warn(w);
  const out = path.resolve(opts.out || path.join(project.dir, 'dist', `${project.name}.rdxapp`));
  await writeBundle(bundle, out);
  if (project.plugins?.length) {
    if (opts.runtime || isCrossTarget(resolveTarget(opts.target))) throw new BuildError('Native apps require a host-target source runtime');
    project.runtime = (await import('./native.mjs')).linkApp(project,bundle,opts.nativeRelease);
  }
  const s = bundleStats(bundle);
  ok(`built ${project.name}: ${s.modules} module${s.modules === 1 ? '' : 's'} (${(s.moduleBytes / 1024).toFixed(1)} KB JS), ${s.assets} asset${s.assets === 1 ? '' : 's'} in ${Date.now() - t0} ms → ${path.relative(process.cwd(), out)}`);
  return { out, bundle, project, sources };
}

export async function check(dir, opts = {}) {
  const project = await loadProject(dir);
  const errors = await typeCheck(project, { checkJs: opts.checkJs === true });
  if (errors.length) throw new BuildError(`${errors.length} type error${errors.length === 1 ? '' : 's'}:\n${errors.join('\n')}`, errors);
  ok(`${project.name}: no type errors`);
  const findings = await lintProjectCss(project.dir);
  if (findings.length) {
    for (const f of findings) warn(`${f.file}:${f.line}  ${f.message}`);
    const msg = `${findings.length} CSS declaration${findings.length === 1 ? '' : 's'} the engine will ignore`;
    if (opts.strict) throw new BuildError(msg);
    warn(msg + ' (rendrix check --strict fails on these)');
  } else {
    ok(`${project.name}: all CSS is supported by the engine`);
  }
  return findings;
}

/** Lint every .css file and every HTML page's <style>/style="" in a project (dist/ and dot-dirs skipped). */
export async function lintProjectCss(root) {
  const { lintCss, lintHtml } = await import('./css-lint.mjs');
  const out = [];
  const walk = async d => {
    for (const e of await readdir(d, { withFileTypes: true })) {
      if (e.name.startsWith('.') || e.name === 'node_modules' || e.name === 'dist') continue;
      const p = path.join(d, e.name);
      if (e.isDirectory()) { await walk(p); continue; }
      const rel = path.relative(root, p).split(path.sep).join('/');
      if (e.name.endsWith('.css')) for (const f of lintCss(await readFile(p, 'utf8'))) out.push({ file: rel, ...f });
      else if (/\.html?$/.test(e.name)) for (const f of lintHtml(await readFile(p, 'utf8'))) out.push({ file: rel, ...f });
    }
  };
  await walk(root);
  return out;
}

export async function run(dir, opts = {}) {
  const { out, project } = await build(dir, opts);
  const rt = project.runtime || needRuntime();
  const args = ['run', out, ...(opts.runtimeArgs || [])];
  const child = spawnSync(rt, args, { stdio: 'inherit' });
  return child.status ?? 1;
}

export async function pack(dir, opts = {}) {
  const target = resolveTarget(opts.target);
  const version = await appVersion(path.resolve(dir), opts);
  // Linux packaging recursively clears a staging directory named with this version.
  if (/[\\/]/.test(version)) throw new BuildError('Invalid app version: path separators are not allowed');
  const { bundle, project } = await build(dir, { ...opts, nativeRelease: true, out: opts.bundleOut });
  const rt = project.runtime || opts.runtime || needRuntime(target);
  const stage = project.runtime ? (await import('./native.mjs')).stage : () => [];
  if (project.runtime && opts.installer === 'nsis') throw new BuildError('Native apps do not yet support NSIS');
  const icon = await resolveIcon(project.dir, opts.icon);
  const dist = path.join(project.dir, 'dist');

  if (target.platform === 'android' || target.platform === 'ios') {
    return packMobile({ target, project, bundle, runtime: rt, version, icon, dist }, opts);
  }

  if (target.platform === 'darwin') {
    // A complete .app bundle with Resources, icon and metadata, zipped for distribution and
    // notarization. The binary is signed inside the bundle before the archive is created.
    const appDir = path.resolve(opts.out || path.join(dist, `${project.name}.app`));
    if (!appDir.endsWith('.app')) throw new BuildError(`--out for macOS must name a .app bundle (got '${appDir}')`);
    if (opts.installer && !['none', 'zip'].includes(opts.installer)) {
      throw new BuildError(`installer '${opts.installer}' is not supported on macOS; the .app is zipped automatically`);
    }
    const { executable } = await writeMacApp({
      appDir, project, version, runtime: rt, bundle, target, icon,
      icns: icnsFromIcon(icon, warn),
    });
    stage(project, executable);
    const zipPath = path.join(path.dirname(appDir), `${project.name}-${version}-${target.key}.zip`);
    // --keepParent semantics: notarytool expects the .app folder itself inside the zip.
    await writeFile(zipPath, await zipDirectory(appDir, path.basename(appDir)));
    ok(`packaged ${path.relative(process.cwd(), appDir)} (${(statSync(executable).size / 1048576).toFixed(1)} MB standalone binary, zipped for distribution)`);
    return finishPack({
      project, version, out: appDir, artifacts: [zipPath], signFiles: [appDir],
      notarize: { app: appDir, zip: zipPath },
    }, opts);
  }

  if (target.platform === 'linux') {
    if (opts.installer && !['none', 'tarball'].includes(opts.installer)) {
      throw new BuildError(`installer '${opts.installer}' is not supported on Linux (the tarball is the distributable)`);
    }
    const rootName = `${project.name}-${version}-${target.key}`;
    const root = path.join(dist, rootName);
    await rm(root, { recursive: true, force: true });
    const { executable } = await writeLinuxRoot({
      root, project, version, runtime: rt, bundle, target,
      png: pngFromIcon(icon, warn),
    });
    stage(project, executable);
    const tarPath = path.resolve(opts.out || path.join(dist, `${rootName}.tar.gz`));
    await writeFile(tarPath, await tarDirectory(root));
    ok(`packaged ${path.relative(process.cwd(), tarPath)} (${(statSync(executable).size / 1048576).toFixed(1)} MB standalone binary + desktop entry)`);
    return finishPack({ project, version, out: executable, artifacts: [tarPath], signFiles: [tarPath] }, opts);
  }

  // Windows
  if (opts.installer && !['none', 'nsis'].includes(opts.installer)) {
    throw new BuildError(`unknown installer '${opts.installer}' (supported: none, nsis)`);
  }
  const out = path.resolve(opts.out || path.join(dist, project.name + target.exe));
  await packExecutable(rt, bundle, out, target);
  const artifacts = [out, ...stage(project, out)];
  ok(`packaged ${path.relative(process.cwd(), out)} (${(statSync(out).size / 1048576).toFixed(1)} MB, standalone; needs no Node, Bun or browser)`);
  let installer = null;
  if (opts.installer === 'nsis') {
    if (process.platform !== 'win32') throw new BuildError('building an NSIS installer requires Windows (makensis); cross-packaging the plain executable is supported');
    const scriptPath = path.join(path.dirname(out), `${project.name}.nsi`);
    const setupOut = path.join(path.dirname(out), `${project.name}-setup-${version}.exe`);
    info(`building NSIS installer → ${path.relative(process.cwd(), setupOut)}`);
    await buildNsis({ name: project.name, version, executable: out, output: setupOut, publishUrl: opts.publishUrl || '', certificateSubjectName: process.env.RENDRIX_CERT_SUBJECT || '', arch: target.arch }, scriptPath);
    installer = setupOut;
    artifacts.push(installer);
  }
  return finishPack({ project, version, artifacts, signFiles: [out, installer].filter(Boolean), out, installer }, opts);
}

async function packMobile({ target, project, bundle, runtime, version, icon, dist }, opts) {
  if (opts.installer && opts.installer !== 'none') throw new BuildError(`installer '${opts.installer}' does not apply to ${target.key}`);
  if (opts.sign) throw new BuildError(`--sign does not apply to ${target.key}: set RENDRIX_ANDROID_KEYSTORE (Android) or RENDRIX_IOS_IDENTITY and RENDRIX_IOS_PROFILE (iOS)`);
  const config = await mobileConfig(project);
  const png = pngFromIcon(icon, warn);
  const base = `${project.name}-${version}-${target.key}`;

  if (target.platform === 'android') {
    const out = path.resolve(opts.out || path.join(dist, `${base}.apk`));
    if (!out.endsWith('.apk')) throw new BuildError(`--out for Android must name an .apk (got '${out}')`);
    const { debugSigned } = await writeApk({ out, project, version, runtime, bundle, target, png, config });
    ok(`packaged ${path.relative(process.cwd(), out)} (${(statSync(out).size / 1048576).toFixed(1)} MB, ${target.abi})`);
    if (debugSigned) warn('signed with a debug key: set RENDRIX_ANDROID_KEYSTORE and RENDRIX_ANDROID_KEYSTORE_PASSWORD for releases');
    info(`install with: adb install -r "${out}"`);
    return finishPack({ project, version, out, artifacts: [out], signFiles: [] }, opts);
  }

  const appDir = path.resolve(opts.out || path.join(dist, target.key, `${project.name}.app`));
  if (!appDir.endsWith('.app')) throw new BuildError(`--out for iOS must name a .app bundle (got '${appDir}')`);
  await writeIosApp({ appDir, project, version, runtime, bundle, target, png, config });
  const signed = await signIosApp(appDir, target);
  ok(`packaged ${path.relative(process.cwd(), appDir)} (${target.key}, ${signed === 'adhoc' ? 'ad-hoc signed' : signed === 'identity' ? 'signed' : 'unsigned'})`);
  if (target.simulator) {
    info(`install with: xcrun simctl install booted "${appDir}" && xcrun simctl launch booted ${config.id}`);
    return finishPack({ project, version, out: appDir, artifacts: [], signFiles: [] }, opts);
  }
  const ipa = await writeIpa(appDir, path.join(path.dirname(appDir), `${base}.ipa`));
  if (signed === 'unsigned') warn('unsigned: devices will refuse it until RENDRIX_IOS_IDENTITY and RENDRIX_IOS_PROFILE are set (on macOS)');
  return finishPack({ project, version, out: appDir, artifacts: [ipa], signFiles: [] }, opts);
}

async function appVersion(projectDir, opts) {
  if (opts.appVersion) return String(opts.appVersion);
  if (process.env.RENDRIX_APP_VERSION) return String(process.env.RENDRIX_APP_VERSION);
  try {
    const raw = JSON.parse(await readFile(path.join(projectDir, 'rendrix.json'), 'utf8'));
    if (typeof raw.version === 'string' && raw.version) return raw.version;
  } catch { /* optional */ }
  return '0.0.0';
}

/// Sign artifacts, write the SHA-256 manifest (+ detached `.sig` with `--manifest-key`), and
/// notarize the zipped .app on macOS.
async function finishPack(pack, opts) {
  if (opts.sign) {
    const command = typeof opts.sign === 'string' ? opts.sign : resolveSignCommand();
    if (!command) throw new BuildError('signing requested but no signing command is configured (set RENDRIX_SIGN_COMMAND, or RENDRIX_CERT_FILE on Windows / RENDRIX_CODESIGN_IDENTITY on macOS)');
    for (const file of pack.signFiles || pack.artifacts) {
      info(`signing ${path.basename(file)}`);
      await signArtifact(file, command);
    }
    if (pack.notarize && process.env.APPLE_ID) {
      await notarizeArtifact(pack.notarize.zip, { app: pack.notarize.app, zip: pack.notarize.zip });
    }
  }
  if (opts.manifest) {
    const manifestPath = path.resolve(opts.manifest);
    await writeManifest(pack.artifacts, manifestPath, opts.manifestKey);
    ok(`wrote update manifest ${path.relative(process.cwd(), manifestPath)}${opts.manifestKey ? ' + .sig' : ''}`);
    if (opts.publishUrl) info(`publish ${pack.artifacts.map(f => path.basename(f)).join(', ')} and ${path.basename(manifestPath)} to ${opts.publishUrl}, then point the app at it with rendrix.update.check(feedUrl)`);
  } else if (opts.publishUrl) {
    warn('--publish-url without --manifest only records the URL in the installer script; pass --manifest to emit the file');
  }
  return pack.out;
}

export async function dev(dir, opts = {}) {
  let rt;
  let child = null;
  let building = false, again = false, watched = new Set();
  // D2 incremental path: the last good bundle, diffed against each rebuild so the runtime can
  // hot-swap instead of restarting (see `diffModules`/`writeHotUpdate` below and the D2 report
  // for the `hot_reload::apply_module_update` wiring on the runtime side).
  let lastBundle = null;
  const watchers = [];
  const start = out => {
    if (child) { child.removeAllListeners('exit'); child.kill(); }
    child = spawn(rt, ['run', out, ...(opts.runtimeArgs || [])], { stdio: 'inherit' });
    child.on('exit', code => { if (code !== null) { info(`app exited (${code}); press Ctrl+C to stop watching`); child = null; } });
  };
  // D2 hot path: start the app once with the sidecar path; rebuilds only rewrite the file
  // (the runtime polls its mtime in about_to_wait and calls apply_module_update — no respawn):
  const startHot = (out, sidecar) => {
    if (child) { child.removeAllListeners('exit'); child.kill(); }
    child = spawn(rt, ['run', out, ...(opts.runtimeArgs || [])], { stdio: 'inherit', env: { ...process.env, RENDRIX_HOT_FILE: sidecar } });
    child.on('exit', code => { if (code !== null) { info(`app exited (${code}); press Ctrl+C to stop watching`); child = null; } });
  };
  async function rebuild(first) {
    if (building) { again = true; return; }
    building = true;
    try {
      const { out, sources, bundle, project } = await build(dir, opts);
      rt = project.runtime || needRuntime();
      if (project.runtime) {
        start(out);
      } else if (lastBundle) {
        const { changed, removed } = diffModules(lastBundle.modules, bundle.modules);
        const sidecar = await writeHotUpdate(dir, bundle);
        const names = [...changed.map(k => `~${k}`), ...removed.map(k => `-${k}`)].slice(0, 5).join(' ');
        info(`hot: ${changed.length} changed, ${removed.length} removed${names ? ` (${names})` : ''} → ${path.relative(process.cwd(), sidecar)}`);
        if (opts.hot === false) {
          info('hot: disabled via --no-hot; restarting the app');
          start(out);
        } else if (!child) {
          startHot(out, sidecar);
        } else if (changed.length || removed.length) {
          info('hot: running app picks up the sidecar without a restart');
        } else {
          info('hot: modules identical; app keeps running');
        }
      } else {
        // First build: start with the sidecar so later rebuilds hot-swap without respawn.
        const sidecar = await writeHotUpdate(dir, bundle);
        if (opts.hot === false) start(out); else startHot(out, sidecar);
      }
      lastBundle = project.runtime ? null : bundle;
      for (const plugin of project.plugins || []) watched.add(plugin.dir);
      if (first) attachWatchers();
    } catch (e) {
      fail(e instanceof BuildError ? e.message : e.stack || String(e));
      if (first && !watchers.length) { watched.add(path.resolve(dir)); attachWatchers(); }
      info('waiting for changes… (the last working build keeps running)');
    }
    building = false;
    if (again) { again = false; rebuild(false); }
  }
  let timer;
  function attachWatchers() {
    for (const root of new Set([path.resolve(dir), ...watched])) try {
      watchers.push(watch(root, { recursive: true }, (_ev, file) => {
        if (!file || /(^|[\\/])(node_modules|dist|\.git|\.rendrix|target)([\\/]|$)/.test(file)) return;
        clearTimeout(timer);
        timer = setTimeout(() => { info(`change in ${file}`); rebuild(false); }, 120);
      }));
    } catch (e) { warn(`file watching unavailable: ${e.message}`); }
  }
  await rebuild(true);
  info('watching for changes (Ctrl+C to stop)');
  await new Promise(resolve => { process.on('SIGINT', () => { watchers.forEach(w => w.close()); if (child) child.kill(); resolve(); }); });
}

// ----- hot reload sidecar (D2) ------------------------------------------------------------------
//
// `dev` rebuilds with `buildApp` (the whole project; per-file incremental compile is future
// work) and diffs the emitted `bundle.modules` maps to find what changed. The full post-update
// module set is written to `.rendrix/hot-update.json` (`rendrix-hot/1`), which a hot-swap-aware
// runtime consumes in-process via `hot_reload::apply_module_update` (wiring snippet in the D2
// report) instead of restarting. The `.rendrix` directory is excluded from the watcher above so
// sidecar writes never retrigger a rebuild.

/** Keys whose emitted JS differs between two `bundle.modules` maps, plus removals. */
export function diffModules(oldModules, newModules) {
  const changed = [], removed = [];
  for (const [k, v] of Object.entries(newModules || {})) if ((oldModules || {})[k] !== v) changed.push(k);
  for (const k of Object.keys(oldModules || {})) if (!(k in (newModules || {}))) removed.push(k);
  return { changed, removed };
}

/** Write the full updated module set for the runtime to hot-swap. Returns the sidecar path. */
export async function writeHotUpdate(dir, bundle) {
  const file = path.join(path.resolve(dir), '.rendrix', 'hot-update.json');
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, JSON.stringify({ format: 'rendrix-hot/1', at: Date.now(), modules: bundle.modules }));
  return file;
}

// ----- ui kit ---------------------------------------------------------------------------------

const uiRoot = path.join(cliRoot, 'ui');

/** Theme names shipped with the rendrix/ui kit, each with the one-line pitch from its header. */
export function themeNames() {
  return readdirSync(path.join(uiRoot, 'themes')).filter(f => f.endsWith('.css')).map(f => f.slice(0, -4)).sort();
}

export function themeSummary(name) {
  try {
    const css = readFileSync(path.join(uiRoot, 'themes', name + '.css'), 'utf8');
    const m = /\/\*\s*Theme:\s*[\w-]+\s*[—-]\s*([\s\S]*?)\*\//.exec(css);
    if (!m) return '';
    const text = m[1].replace(/\s*\*\s*/g, ' ').replace(/\s+/g, ' ').trim();
    // The first two sentences, cut at a word near 110 characters.
    const two = (text.match(/[^.]+\.(\s|$)/g) || [text]).slice(0, 2).join('').trim();
    return two.length <= 110 ? two : two.slice(0, two.lastIndexOf(' ', 108)).replace(/[,;:]$/, '') + '…';
  } catch { return ''; }
}

function themeFonts(css) {
  return [...css.matchAll(/url\(\s*["']?\.\.\/fonts\/([^"')]+)["']?\s*\)/g)].map(m => m[1]);
}

/**
 * Copy the kit into `<dir>/ui`: the base sheets, the chosen theme(s) and only the fonts those themes
 * use (plus their licence). Existing kit files are replaced so `ui add` doubles as an upgrade.
 */
export async function installUi(dir, themes) {
  const names = themeNames();
  for (const t of themes) if (!names.includes(t)) throw new BuildError(`unknown theme '${t}' (available: ${names.join(', ')})`);
  const out = path.join(dir, 'ui');
  await mkdir(path.join(out, 'themes'), { recursive: true });
  for (const f of ['rendrix-ui.css', 'tokens.css', 'components.css']) await copyFile(path.join(uiRoot, f), path.join(out, f));
  const fonts = new Set();
  for (const t of themes) {
    const css = await readFile(path.join(uiRoot, 'themes', t + '.css'), 'utf8');
    await writeFile(path.join(out, 'themes', t + '.css'), css);
    for (const f of themeFonts(css)) fonts.add(f);
  }
  if (fonts.size) {
    await mkdir(path.join(out, 'fonts'), { recursive: true });
    for (const f of fonts) await copyFile(path.join(uiRoot, 'fonts', f), path.join(out, 'fonts', f));
    await copyFile(path.join(uiRoot, 'fonts', 'OFL.txt'), path.join(out, 'fonts', 'OFL.txt'));
  }
  return { dir: out, fonts: [...fonts] };
}

/**
 * Point `index.html` at the kit and the theme: adds the two stylesheet links ahead of the page's own
 * styles (so app CSS overrides the kit), or swaps the theme link when one is already there.
 */
export function linkUi(html, theme) {
  const themeHref = `ui/themes/${theme}.css`;
  if (/href=["']ui\/themes\/[\w-]+\.css["']/.test(html)) {
    return html.replace(/href=["']ui\/themes\/[\w-]+\.css["']/, `href="${themeHref}"`);
  }
  const links = `<link rel="stylesheet" href="ui/rendrix-ui.css" />\n    <link rel="stylesheet" href="${themeHref}" />\n    `;
  if (/href=["']ui\/rendrix-ui\.css["']/.test(html)) {
    return html.replace(/(<link[^>]*href=["']ui\/rendrix-ui\.css["'][^>]*>)/, `$1\n    <link rel="stylesheet" href="${themeHref}" />`);
  }
  const firstSheet = /<link[^>]*rel=["']stylesheet["'][^>]*>/i.exec(html);
  if (firstSheet) return html.slice(0, firstSheet.index) + links + html.slice(firstSheet.index);
  return html.replace(/<\/head>/i, `  ${links.trimEnd()}\n  </head>`);
}

/** `rendrix ui themes` / `rendrix ui add [dir] --theme T`. */
export async function ui(sub, args, opts = {}) {
  if (!sub || sub === 'themes' || sub === 'list') {
    const rows = themeNames().map(t => ({ name: t, summary: themeSummary(t) }));
    if (opts.json) console.log(JSON.stringify(rows, null, 2));
    else console.log(rows.map(r => `${r.name.padEnd(10)} ${r.summary}`).join('\n'));
    return 0;
  }
  if (sub === 'add' || sub === 'theme') {
    // `rendrix ui theme <name> [dir]` and `rendrix ui add [dir] --theme <name>` are the same operation.
    let theme = opts.theme, target = args[0];
    if (sub === 'theme') { theme = args[0]; target = args[1]; }
    theme = theme || 'graphite';
    const dir = path.resolve(target || '.');
    if (!existsSync(path.join(dir, 'rendrix.json'))) throw new BuildError(`${dir} has no rendrix.json; run \`rendrix ui add\` inside a Rendrix project`);
    if (!themeNames().includes(theme)) throw new BuildError(`unknown theme '${theme}' (available: ${themeNames().join(', ')})`);
    if (sub === 'theme') {
      // Switching: drop the previous theme(s) and their fonts, keep everything else.
      await rm(path.join(dir, 'ui', 'themes'), { recursive: true, force: true });
      await rm(path.join(dir, 'ui', 'fonts'), { recursive: true, force: true });
    }
    const installed = await installUi(dir, [theme]);
    const index = path.join(dir, 'index.html');
    if (existsSync(index)) {
      const html = await readFile(index, 'utf8');
      const next = linkUi(html, theme);
      if (next !== html) await writeFile(index, next);
    }
    ok(`rendrix/ui with the '${theme}' theme → ${path.relative(process.cwd(), installed.dir) || 'ui'} (${installed.fonts.length} fonts)`);
    console.log(`\n  Components: ${path.relative(process.cwd(), path.join(installed.dir, 'components.css'))}\n  Guide:      rendrix docs design\n`);
    return 0;
  }
  throw new BuildError('usage: rendrix ui themes | rendrix ui add [dir] --theme <name> | rendrix ui theme <name> [dir]');
}

// ----- init -----------------------------------------------------------------------------------

export function templateNames() {
  return readdirSync(path.join(cliRoot, 'templates'), { withFileTypes: true }).filter(e => e.isDirectory()).map(e => e.name).sort();
}

/** A template's `template.json` (description, default theme); not copied into the project. */
export function templateInfo(name) {
  try { return JSON.parse(readFileSync(path.join(cliRoot, 'templates', name, 'template.json'), 'utf8')); } catch { return {}; }
}

export async function init(target, opts = {}) {
  const dir = path.resolve(target);
  const name = (opts.name || path.basename(dir)).replace(/[^A-Za-z0-9_-]/g, '-').replace(/^(?=[^A-Za-z])/, 'app-') || 'app';
  const chosen = opts.template || 'app';
  const available = templateNames();
  if (!available.includes(chosen)) throw new BuildError(`unknown template '${chosen}' (available: ${available.join(', ')})`);
  const template = path.join(cliRoot, 'templates', chosen);
  if (existsSync(dir) && (await readdir(dir)).length) throw new BuildError(`${dir} already exists and is not empty`);
  const typesDir = path.join(repoRoot, 'packages', 'types');
  const typesRel = existsSync(path.join(typesDir, 'index.d.ts')) ? path.relative(dir, typesDir).split(path.sep).join('/') : null;
  async function copyDir(src, dst) {
    await mkdir(dst, { recursive: true });
    for (const e of await readdir(src, { withFileTypes: true })) {
      if (src === template && e.name === 'template.json') continue;
      const s = path.join(src, e.name), d = path.join(dst, e.name.replace(/\.tpl$/, ''));
      if (e.isDirectory()) await copyDir(s, d);
      else if (/\.(json|html|tsx?|css|md|tpl)$/.test(e.name)) {
        let text = await readFile(s, 'utf8');
        text = text.replaceAll('__NAME__', name).replaceAll('__TYPES__', typesRel || 'node_modules/rendrix');
        await writeFile(d, text);
      } else await copyFile(s, d);
    }
  }
  await copyDir(template, dir);
  const theme = opts.theme || templateInfo(chosen).theme;
  if (theme) {
    await installUi(dir, [theme]);
    const index = path.join(dir, 'index.html');
    if (existsSync(index)) await writeFile(index, linkUi(await readFile(index, 'utf8'), theme));
  }
  ok(`created ${path.relative(process.cwd(), dir) || '.'} from the '${chosen}' template${theme ? ` with the '${theme}' theme` : ''}`);
  console.log(`\n  cd ${path.relative(process.cwd(), dir) || '.'}\n  rendrix dev      # build, run and rebuild on change\n  rendrix package  # produce a standalone executable\n`);
}

// ----- clean ----------------------------------------------------------------------------------

/** Remove what `build`, `package` and `dev` generate: `dist/` and `.rendrix/` inside a project. */
export async function clean(dir) {
  dir = path.resolve(dir);
  // Only inside a project, so a mistyped path never deletes somebody else's `dist`.
  if (!existsSync(path.join(dir, 'rendrix.json'))) throw new BuildError(`${dir} has no rendrix.json; \`rendrix clean\` only runs inside a Rendrix project`);
  const removed = [];
  for (const name of ['dist', '.rendrix']) {
    const target = path.join(dir, name);
    if (!existsSync(target)) continue;
    await rm(target, { recursive: true, force: true });
    removed.push(name);
  }
  ok(removed.length ? `removed ${removed.join(', ')}` : 'nothing to clean');
  return removed;
}

// ----- doctor ---------------------------------------------------------------------------------

const KNOWN_BOOL_PERMS = new Set(['network', 'notifications', 'shortcuts', 'tray']);
const KNOWN_LIST_PERMS = new Set(['fs_read', 'fs_write']);
const BUILD_RUNTIME_CMD = 'cargo build --release -p rendrix-runtime --manifest-path engine/Cargo.toml';

function cliPackageVersion() {
  try {
    return JSON.parse(readFileSync(path.join(cliRoot, 'package.json'), 'utf8')).version || '0.0.0';
  } catch {
    return '0.0.0';
  }
}

function parseSemver(v) {
  const m = /^v?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(String(v || '').trim());
  return m ? { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3]), raw: String(v).trim() } : null;
}

export function compareVersions(cliVer, runtimeVer) {
  const c = parseSemver(cliVer);
  const r = parseSemver(runtimeVer);
  if (!c || !r) {
    return {
      compatible: null,
      status: 'info',
      detail: `CLI ${cliVer || 'unknown'}, runtime ${runtimeVer || 'unknown'} (unable to compare versions)`,
    };
  }
  if (c.major === r.major && c.minor === r.minor && c.patch === r.patch) {
    return { compatible: true, status: 'ok', detail: `CLI ${c.raw} matches runtime ${r.raw}` };
  }
  if (c.major === r.major && c.minor === r.minor) {
    return {
      compatible: true,
      status: 'warn',
      detail: `CLI ${c.raw} vs runtime ${r.raw} (patch mismatch)`,
      remediation: `Rebuild the runtime (\`${BUILD_RUNTIME_CMD}\`) or update @renasine-studios/rendrix so versions match.`,
    };
  }
  return {
    compatible: false,
    status: 'fail',
    detail: `CLI ${c.raw} is incompatible with runtime ${r.raw}`,
    remediation: `Rebuild the runtime (\`${BUILD_RUNTIME_CMD}\`) or update @renasine-studios/rendrix to version ${r.raw}.`,
  };
}

export function parseRuntimeDoctor(stdout) {
  const entries = [];
  const map = new Map();
  for (const raw of String(stdout || '').split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const idx = line.indexOf(':');
    if (idx === -1) continue;
    const key = line.slice(0, idx).trim();
    const value = line.slice(idx + 1).trim();
    entries.push({ key, value });
    map.set(key.toLowerCase(), value);
  }
  const runtimeRaw = map.get('runtime') || '';
  const versionMatch = /(\d+\.\d+\.\d+(?:[-+][^\s]+)?)/.exec(runtimeRaw);
  const adapter = map.get('gpu adapter') || null;
  let backend = map.get('graphics backend') || null;
  if (!backend && adapter && !/no suitable|error|failed/i.test(adapter)) {
    const m = /\(([^)]+)\)\s*$/.exec(adapter);
    if (m) backend = m[1];
  }
  return {
    runtimeRaw,
    version: versionMatch ? versionMatch[1] : null,
    platform: map.get('platform') || null,
    jsEngine: map.get('javascript engine') || null,
    enabledBackends: map.get('enabled backends') || null,
    nativeWebGpu: map.get('native webgpu api') || null,
    adapter,
    backend,
    deviceType: map.get('gpu device type') || null,
    driver: map.get('gpu driver') || null,
    entries,
  };
}

function gpuRemediation(platform = process.platform) {
  if (platform === 'win32') return 'Install or update DirectX 12 / Vulkan GPU drivers, or ensure WARP software rendering is available.';
  if (platform === 'darwin') return 'Ensure macOS supports Metal (macOS 10.13+) and GPU passthrough is enabled if running in a VM.';
  return 'Install Vulkan/Mesa or EGL drivers (e.g. `sudo apt-get install mesa-vulkan-drivers libegl1 libgles2`).';
}

function probeCommand(cmd, args = ['--version']) {
  try {
    const r = spawnSync(cmd, args, { encoding: 'utf8', windowsHide: true });
    const out = (r.stdout || r.stderr || '').trim().split(/\r?\n/)[0] || '';
    return { ok: r.status === 0, status: r.status, output: out };
  } catch {
    return { ok: false, status: null, output: '' };
  }
}

export function detectPlatformCapabilities(platform = process.platform, arch = process.arch, env = process.env) {
  const target = currentTarget().key;
  const display = platform === 'linux'
    ? (env.WAYLAND_DISPLAY ? `wayland (${env.WAYLAND_DISPLAY})` : env.DISPLAY ? `x11 (${env.DISPLAY})` : 'headless (no DISPLAY or WAYLAND_DISPLAY)')
    : platform === 'win32' ? 'desktop (Win32)' : platform === 'darwin' ? 'desktop (Cocoa/Metal)' : platform;
  const desktop = platform === 'win32' || platform === 'darwin' || platform === 'linux' || platform === 'freebsd' || platform === 'openbsd' || platform === 'netbsd';
  return {
    target,
    platform,
    arch,
    release: os.release(),
    display,
    capabilities: {
      shortcuts: desktop,
      tray: desktop,
      audio: desktop,
      h264Video: platform === 'win32' || platform === 'darwin' || platform === 'linux',
      notifications: platform === 'win32' ? 'Windows toasts' : platform === 'darwin' ? 'UNUserNotificationCenter' : desktop ? 'org.freedesktop.Notifications (D-Bus)' : 'unavailable',
    },
    targets: supportedTargets(),
  };
}

export async function inspectProjectConfig(dir) {
  dir = path.resolve(dir);
  const configPath = path.join(dir, 'rendrix.json');
  const checks = [];
  if (!existsSync(configPath)) {
    checks.push({
      id: 'project-config',
      category: 'project',
      label: 'project',
      status: 'info',
      detail: 'no rendrix.json here (fine outside a project)',
    });
    return { present: false, checks };
  }

  let raw;
  try {
    raw = JSON.parse(await readFile(configPath, 'utf8'));
  } catch (e) {
    checks.push({
      id: 'project-config',
      category: 'project',
      label: 'project config (rendrix.json)',
      status: 'fail',
      detail: `invalid JSON: ${e.message}`,
      remediation: `Fix the JSON syntax error in ${configPath}.`,
    });
    return { present: true, checks };
  }

  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    checks.push({
      id: 'project-config',
      category: 'project',
      label: 'project config (rendrix.json)',
      status: 'fail',
      detail: 'must be a JSON object',
      remediation: `Replace the top-level value in ${configPath} with a JSON object containing at least "name".`,
    });
    return { present: true, checks };
  }

  const errors = [];
  const warnings = [];
  if (typeof raw.name !== 'string' || !/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(raw.name)) {
    errors.push('"name" must be 1-64 letters, digits, "-" or "_", starting with a letter');
  }
  if (raw.window !== undefined) {
    if (!raw.window || typeof raw.window !== 'object' || Array.isArray(raw.window)) {
      errors.push('"window" must be an object');
    } else {
      for (const dim of ['width', 'height']) {
        const v = raw.window[dim];
        if (v !== undefined && (!Number.isInteger(v) || v < 100 || v > 8192)) {
          errors.push(`"window.${dim}" must be an integer between 100 and 8192 (got ${JSON.stringify(v)})`);
        }
      }
    }
  }
  if (raw.permissions !== undefined) {
    if (!raw.permissions || typeof raw.permissions !== 'object' || Array.isArray(raw.permissions)) {
      errors.push('"permissions" must be an object');
    } else {
      for (const [k, v] of Object.entries(raw.permissions)) {
        if (KNOWN_BOOL_PERMS.has(k)) {
          if (typeof v !== 'boolean') errors.push(`"permissions.${k}" must be a boolean`);
        } else if (KNOWN_LIST_PERMS.has(k)) {
          if (!Array.isArray(v) || v.some(x => typeof x !== 'string')) errors.push(`"permissions.${k}" must be an array of strings`);
        } else {
          warnings.push(`unknown permission "${k}"`);
        }
      }
    }
  }

  errors.push(...renderingErrors(raw.rendering));

  const entry = raw.entry === undefined ? 'index.html' : raw.entry;
  if (typeof entry !== 'string' || !entry.trim()) {
    errors.push('"entry" must be a non-empty file path string');
  } else if (!existsSync(path.join(dir, entry))) {
    errors.push(`entry file "${entry}" does not exist`);
  }

  if (errors.length) {
    checks.push({
      id: 'project-config',
      category: 'project',
      label: 'project config (rendrix.json)',
      status: 'fail',
      detail: errors.join('; '),
      remediation: `Update ${configPath} to fix the invalid fields listed above.`,
    });
  } else {
    const w = raw.window?.width ?? 960;
    const h = raw.window?.height ?? 640;
    const net = raw.permissions?.network === true ? 'allowed' : 'denied';
    checks.push({
      id: 'project-config',
      category: 'project',
      label: `project '${raw.name}'`,
      status: 'ok',
      detail: `${w}x${h}, entry ${entry}, network ${net}`,
    });
  }

  if (warnings.length) {
    checks.push({
      id: 'project-permissions',
      category: 'project',
      label: 'project permissions',
      status: 'warn',
      detail: warnings.join('; '),
      remediation: 'Supported permissions are: network, fs_read, fs_write, notifications, shortcuts, tray.',
    });
  }

  const tsconfigPath = path.join(dir, 'tsconfig.json');
  if (existsSync(tsconfigPath)) {
    let ts = null;
    try { ts = (await import('typescript')).default; } catch { /* reported by typescript check */ }
    if (ts) {
      const res = ts.parseConfigFileTextToJson(tsconfigPath.split(path.sep).join('/'), readFileSync(tsconfigPath, 'utf8'));
      if (res.error) {
        const msg = ts.flattenDiagnosticMessageText(res.error.messageText, ' ');
        checks.push({
          id: 'project-tsconfig',
          category: 'project',
          label: 'tsconfig.json',
          status: 'fail',
          detail: msg,
          remediation: `Fix the syntax or configuration error in ${tsconfigPath}.`,
        });
      } else {
        checks.push({
          id: 'project-tsconfig',
          category: 'project',
          label: 'tsconfig.json',
          status: 'ok',
          detail: 'valid',
        });
      }
    }
  }

  return { present: true, name: raw.name, entry, checks };
}

export async function collectDoctorReport(dir, opts = {}) {
  const probe = opts.probe || {};
  const platform = probe.platform || process.platform;
  const arch = probe.arch || process.arch;
  const env = probe.env || process.env;
  const nodeVersion = probe.nodeVersion || process.version;
  const cliVer = probe.cliVersion || cliPackageVersion();
  const checks = [];
  const add = (id, category, label, status, detail = '', remediation) => {
    const entry = { id, category, label, status, detail };
    if (remediation) entry.remediation = remediation;
    checks.push(entry);
  };

  // Toolchain: Node.js & TypeScript
  const nodeMajor = Number(String(nodeVersion).replace(/^v/, '').split('.')[0]);
  add(
    'node', 'toolchain', 'Node.js',
    nodeMajor >= 18 ? 'ok' : 'fail',
    nodeVersion,
    nodeMajor >= 18 ? undefined : 'Install Node.js 18 or newer from https://nodejs.org/.'
  );

  let tsv = '';
  if (probe.typescriptVersion !== undefined) {
    tsv = probe.typescriptVersion || '';
  } else {
    try { tsv = (await import('typescript')).default.version; } catch { /* reported below */ }
  }
  add(
    'typescript', 'toolchain', 'TypeScript compiler',
    tsv ? 'ok' : 'fail',
    tsv || 'not installed',
    tsv ? undefined : 'Install TypeScript with `npm i -D typescript` (or `npm install` at the repository root).'
  );

  // Runtime & version compatibility
  const rt = probe.runtime !== undefined ? probe.runtime : findRuntime();
  if (env.RENDRIX_RUNTIME && !existsSync(env.RENDRIX_RUNTIME) && probe.runtime === undefined) {
    add(
      'runtime-env', 'runtime', 'RENDRIX_RUNTIME',
      'warn',
      `${env.RENDRIX_RUNTIME} does not exist`,
      'Unset RENDRIX_RUNTIME or point it to an existing rendrix-runtime executable.'
    );
  }
  add(
    'runtime', 'runtime', 'Rendrix runtime',
    rt ? 'ok' : 'fail',
    rt || 'not found',
    rt ? undefined : `Build it with \`${BUILD_RUNTIME_CMD}\`, or set RENDRIX_RUNTIME to a rendrix-runtime executable.`
  );

  let rtInfo = null;
  let versionCompat = null;
  const gpuInfo = {
    adapter: null,
    backend: null,
    deviceType: null,
    driver: null,
    enabledBackends: null,
    nativeWebGpu: false,
  };

  if (rt) {
    const r = probe.runRuntimeDoctor ? probe.runRuntimeDoctor(rt) : spawnSync(rt, ['doctor'], { encoding: 'utf8', windowsHide: true });
    if (r.status === 0) {
      rtInfo = parseRuntimeDoctor(r.stdout);
      add('runtime-self-check', 'runtime', 'runtime self-check', 'ok', rtInfo.runtimeRaw || 'ok');
      if (rtInfo.jsEngine) add('js-engine', 'runtime', 'JavaScript engine', 'ok', rtInfo.jsEngine);

      versionCompat = compareVersions(cliVer, rtInfo.version);
      add('version-compat', 'runtime', 'CLI/runtime compatibility', versionCompat.status, versionCompat.detail, versionCompat.remediation);

      gpuInfo.adapter = rtInfo.adapter;
      gpuInfo.backend = rtInfo.backend;
      gpuInfo.deviceType = rtInfo.deviceType;
      gpuInfo.driver = rtInfo.driver;
      gpuInfo.enabledBackends = rtInfo.enabledBackends;

      const adapterBad = !rtInfo.adapter || /no suitable|error|failed/i.test(rtInfo.adapter);
      const isSoftware = rtInfo.deviceType && /cpu|virtual/i.test(rtInfo.deviceType);
      add(
        'gpu-adapter', 'gpu', 'GPU adapter',
        adapterBad ? 'fail' : isSoftware ? 'warn' : 'ok',
        rtInfo.adapter || 'not reported by runtime',
        adapterBad ? gpuRemediation(platform) : isSoftware ? 'Using a software/virtual adapter; performance may be reduced. Install hardware GPU drivers if available.' : undefined
      );
      if (rtInfo.backend) {
        add('gpu-backend', 'gpu', 'Graphics backend', 'ok', rtInfo.backend);
      }
      if (rtInfo.deviceType) {
        add('gpu-device-type', 'gpu', 'GPU device type', isSoftware ? 'warn' : 'ok', rtInfo.deviceType);
      }
      if (rtInfo.driver) {
        add('gpu-driver', 'gpu', 'GPU driver', 'info', rtInfo.driver);
      }
      if (rtInfo.enabledBackends) {
        add('gpu-enabled-backends', 'gpu', 'Enabled backends', 'info', rtInfo.enabledBackends);
      }
    } else {
      const msg = (r.stderr || r.stdout || 'failed to start').trim();
      rtInfo = parseRuntimeDoctor(r.stdout);
      const noGpu = /no gpu adapter|no suitable adapter/i.test(msg);
      add(
        'runtime-self-check', 'runtime', 'runtime self-check',
        'fail', msg,
        noGpu ? gpuRemediation(platform) : `Verify the runtime executable at ${rt} is valid for ${currentTarget().key}, or rebuild with \`${BUILD_RUNTIME_CMD}\`.`
      );
    }
  } else {
    add(
      'gpu-adapter', 'gpu', 'GPU adapter',
      'info', 'skipped (runtime not built)',
      `Build the runtime with \`${BUILD_RUNTIME_CMD}\` to detect GPU adapters and graphics backends.`
    );
  }

  // Native WebGPU availability (navigator.gpu over wgpu, shipped in 0.6.7+)
  const rtNativeWebGpu = rtInfo?.nativeWebGpu || '';
  const hasNativeWebGpu = /^available\b/i.test(rtNativeWebGpu);
  if (rtInfo) {
    gpuInfo.nativeWebGpu = hasNativeWebGpu;
    if (hasNativeWebGpu) {
      add('native-webgpu', 'gpu', 'Native WebGPU API', 'ok', rtNativeWebGpu);
    } else if (rtNativeWebGpu) {
      add('native-webgpu', 'gpu', 'Native WebGPU API', 'warn', rtNativeWebGpu, gpuRemediation(platform));
    } else {
      add(
        'native-webgpu', 'gpu', 'Native WebGPU API',
        'warn',
        'not reported by runtime (native navigator.gpu requires rendrix-runtime 0.6.7+)',
        `Rebuild the runtime (\`${BUILD_RUNTIME_CMD}\`) to enable native WebGPU diagnostics.`
      );
    }
  } else {
    add(
      'native-webgpu', 'gpu', 'Native WebGPU API',
      'info',
      'skipped (runtime not built)',
      `Build the runtime with \`${BUILD_RUNTIME_CMD}\` to check native WebGPU availability.`
    );
  }

  // Platform capabilities
  const plat = detectPlatformCapabilities(platform, arch, env);
  add('platform', 'platform', 'Platform', 'ok', `${plat.target} (${plat.platform} ${plat.release}, ${plat.arch})`);
  add(
    'display', 'platform', 'Display session',
    platform === 'linux' && plat.display.startsWith('headless') ? 'warn' : 'ok',
    plat.display,
    platform === 'linux' && plat.display.startsWith('headless') ? 'Windowed runs require DISPLAY (X11) or WAYLAND_DISPLAY. Use `--headless` for offscreen rendering.' : undefined
  );
  add(
    'platform-capabilities', 'platform', 'Platform capabilities',
    'info',
    `notifications: ${plat.capabilities.notifications}; shortcuts/tray: ${plat.capabilities.shortcuts ? 'yes' : 'no'}; audio: ${plat.capabilities.audio ? 'yes' : 'no'}; H.264 video: ${plat.capabilities.h264Video ? 'yes' : 'no'}`
  );
  add('release-targets', 'platform', 'Release targets', 'info', `${plat.target} (host); packaging: ${plat.targets.join(', ')}`);

  // System dependencies
  const runProbe = probe.probeCommand || probeCommand;
  const cargo = runProbe('cargo', ['--version']);
  const rustc = runProbe('rustc', ['--version']);
  if (cargo.ok && rustc.ok) {
    add('rust', 'dependencies', 'Rust toolchain', 'ok', `${rustc.output}; ${cargo.output}`);
  } else {
    add(
      'rust', 'dependencies', 'Rust toolchain',
      rt ? 'info' : 'warn',
      'not found (only needed to build the runtime from source)',
      'Install Rust from https://rustup.rs/ to build rendrix-runtime from source.'
    );
  }

  if (platform === 'linux') {
    const pkgConfig = runProbe('pkg-config', ['--version']);
    add(
      'pkg-config', 'dependencies', 'pkg-config',
      pkgConfig.ok ? 'ok' : (rt ? 'info' : 'warn'),
      pkgConfig.ok ? pkgConfig.output : 'not found (needed when building Linux runtime dependencies)',
      pkgConfig.ok ? undefined : 'Install build dependencies: `sudo apt-get install build-essential pkg-config libudev-dev libasound2-dev`.'
    );
  } else if (platform === 'darwin') {
    const xcode = runProbe('xcode-select', ['-p']);
    add(
      'xcode-cli', 'dependencies', 'Xcode Command Line Tools',
      xcode.ok ? 'ok' : (rt ? 'info' : 'warn'),
      xcode.ok ? xcode.output : 'not found (needed when building the runtime on macOS)',
      xcode.ok ? undefined : 'Install with `xcode-select --install`.'
    );
  }

  const sdk = probe.androidSdk !== undefined ? probe.androidSdk : androidSdkRoot();
  add('android-sdk', 'dependencies', 'Android SDK', 'info', sdk || 'not found (only needed for --target android-*)');

  // S1: report the signing/installer toolchain so `package --sign --installer nsis` failures
  // are diagnosed here instead of at release time.
  if (platform === 'win32') {
    const makensis = probe.makensis !== undefined ? { ok: !!probe.makensis } : runProbe('makensis', ['-VERSION']);
    add(
      'nsis', 'dependencies', 'NSIS installer (makensis)',
      makensis.ok ? 'ok' : 'warn',
      makensis.ok ? 'available' : 'not found (only needed for --installer nsis)',
      makensis.ok ? undefined : 'Install NSIS (https://nsis.sourceforge.io/) and add `makensis` to PATH to build Windows installers.'
    );
    const tool = probe.signtool !== undefined ? probe.signtool : findSigntool();
    const hasSign = !!(tool || env.RENDRIX_SIGN_COMMAND);
    add(
      'signing', 'dependencies', 'code signing',
      hasSign ? 'ok' : 'warn',
      tool || env.RENDRIX_SIGN_COMMAND || 'unsigned',
      hasSign ? undefined : 'Set RENDRIX_SIGN_COMMAND or RENDRIX_CERT_FILE (with Windows SDK signtool.exe) to sign releases.'
    );
  } else if (platform === 'darwin') {
    const tool = probe.codesign !== undefined ? probe.codesign : findCodesign();
    const hasSign = !!(tool || env.RENDRIX_SIGN_COMMAND);
    add(
      'signing', 'dependencies', 'code signing',
      hasSign ? 'ok' : 'warn',
      tool ? 'codesign available' : (env.RENDRIX_SIGN_COMMAND || 'unsigned'),
      hasSign ? undefined : 'Set RENDRIX_SIGN_COMMAND or RENDRIX_CODESIGN_IDENTITY to sign releases.'
    );
  } else {
    const hasSign = !!(env.RENDRIX_SIGN_COMMAND || env.RENDRIX_GPG_KEY);
    add(
      'signing', 'dependencies', 'code signing',
      hasSign ? 'ok' : 'info',
      hasSign ? 'configured' : 'unsigned (set RENDRIX_GPG_KEY to sign; Linux ships the raw binary)'
    );
  }

  // Project configuration
  const proj = await inspectProjectConfig(dir);
  for (const c of proj.checks) checks.push(c);

  const passed = checks.filter(c => c.status === 'ok').length;
  const warnings = checks.filter(c => c.status === 'warn').length;
  const failed = checks.filter(c => c.status === 'fail').length;
  return {
    ok: failed === 0,
    summary: { passed, warnings, failed },
    cli: { version: cliVer, nodeVersion },
    runtime: { path: rt || null, version: rtInfo?.version || null, compatible: versionCompat?.compatible ?? null },
    platform: plat,
    gpu: gpuInfo,
    checks,
  };
}

export async function doctor(dir, opts = {}) {
  const report = await collectDoctorReport(dir, opts);
  if (opts.json) {
    console.log(JSON.stringify(report, null, 2));
    return report.ok ? 0 : 1;
  }
  const icon = status => status === 'ok' ? color(32, '✓') : status === 'warn' ? color(33, '!') : status === 'fail' ? color(31, '✗') : color(90, '·');
  for (const c of report.checks) {
    console.log(`${icon(c.status)} ${c.label}${c.detail ? color(90, '  ' + c.detail) : ''}`);
    if (c.remediation && (c.status === 'fail' || c.status === 'warn')) {
      console.log(color(90, `  → ${c.remediation}`));
    }
  }
  const { failed, warnings } = report.summary;
  if (failed) console.log(`\n${failed} problem${failed === 1 ? '' : 's'} found${warnings ? `, ${warnings} warning${warnings === 1 ? '' : 's'}` : ''}.`);
  else if (warnings) console.log(`\nNo fatal problems (${warnings} warning${warnings === 1 ? '' : 's'}).`);
  else console.log('\nEverything looks good.');
  return report.ok ? 0 : 1;
}

// ----- render ---------------------------------------------------------------------------------
//
// `rendrix render page.html -o out.png|out.pdf|frames/` renders a single HTML page (or a
// directory holding one) headlessly: PNG, one-page PDF, or a PNG frame sequence that the
// /video pipeline consumes for mp4. The page is staged into a temp project (only the page
// plus the files it references) and built with typechecking off; the runtime does the
// pixels through the same headless path as `--screenshot`.

/** Classify `-o`: `.png` → screenshot, `.pdf` → PDF, anything else → frame directory. */
export function renderTarget(out) {
  const o = String(out || '');
  if (/\.png$/i.test(o)) return { kind: 'png' };
  if (/\.pdf$/i.test(o)) return { kind: 'pdf' };
  return { kind: 'frames' };
}

function parseRenderSize(size) {
  const m = /^(\d+)x(\d+)$/.exec(String(size || '1280x720'));
  const w = m ? Number(m[1]) : NaN, h = m ? Number(m[2]) : NaN;
  if (!Number.isInteger(w) || !Number.isInteger(h) || w < 100 || h < 100 || w > 8192 || h > 8192) {
    throw new BuildError(`render: --size must be WxH like 1280x720 (got '${size}')`);
  }
  return { w, h };
}

const RENDER_SKIP_DIRS = new Set(['node_modules', 'dist', '.git', '.rendrix', 'target']);
const RENDER_MAX_FILE = 8 * 1024 * 1024;

function isRemote(ref) {
  return /^[a-z][a-z0-9+.-]*:/i.test(ref) || ref.startsWith('data:') || ref.startsWith('#');
}

function cleanRef(ref) {
  return ref.split('#')[0].split('?')[0].trim();
}

/** Relative file references out of an HTML / CSS / JS source (first pass, regex-based). */
function scanRefs(kind, text) {
  const out = new Set();
  const push = r => {
    let c = cleanRef(r);
    if (!c || isRemote(c)) return;
    if (c.startsWith('/')) c = c.replace(/^\/+/, ''); // site-rooted: resolve against the page directory, like buildApp
    if (c) out.add(c);
  };
  if (kind === 'html') {
    for (const m of text.matchAll(/(?:src|href)\s*=\s*"([^"]+)"|(?:src|href)\s*=\s*'([^']+)'/gi)) push(m[1] ?? m[2]);
  } else if (kind === 'css') {
    for (const m of text.matchAll(/url\(\s*"([^"]+)"\s*\)|url\(\s*'([^']+)'\s*\)|url\(\s*([^"'()\s][^()\s]*)\s*\)/gi)) push(m[1] ?? m[2] ?? m[3]);
    // `@import "file.css"` / `@import 'file.css'` (the `url()` form is covered above).
    for (const m of text.matchAll(/@import\s+(?:"([^"]+)"|'([^']+)')/gi)) push(m[1] ?? m[2]);
  } else {
    for (const m of text.matchAll(/(?:import\s+(?:[^'"]*?\s+from\s+)?|export\s+[^'"]*?\s+from\s+|import\()\s*["']([^"']+)["']/g)) push(m[1]);
  }
  return out;
}

/**
 * Stage a single page plus the files it references into `dst`.
 * `srcDir` is the page's directory (references resolve against it and must stay inside it).
 */
async function stagePage(srcDir, entryRel, dst, warnings) {
  const seen = new Set();
  async function stage(rel) {
    const norm = path.normalize(rel);
    if (seen.has(norm)) return;
    seen.add(norm);
    const abs = path.resolve(srcDir, norm);
    const under = path.relative(srcDir, abs);
    if (under.startsWith('..') || path.isAbsolute(under)) { warnings.push(`render: reference '${rel}' escapes the page directory and was skipped`); return; }
    let bytes;
    try {
      const info = await stat(abs);
      if (info.isDirectory()) return;
      if (info.size > RENDER_MAX_FILE) { warnings.push(`render: '${rel}' is larger than 8 MB and was skipped`); return; }
      bytes = await readFile(abs);
    } catch { warnings.push(`render: referenced file '${rel}' was not found and was skipped`); return; }
    await mkdir(path.dirname(path.join(dst, under)), { recursive: true });
    await writeFile(path.join(dst, under), bytes);
    const text = bytes.toString('utf8');
    const kind = /\.css$/i.test(under) ? 'css' : /\.(m?[jt]sx?)$/i.test(under) ? 'js' : null;
    if (kind && !text.includes('\uFFFD')) {
      for (const r of scanRefs(kind, text)) await stage(path.join(path.dirname(under), r).replace(/\\/g, '/'));
    }
  }
  const html = await readFile(path.resolve(srcDir, entryRel), 'utf8');
  for (const r of scanRefs('html', html)) await stage(r);
}

/** Copy a whole page directory minus tool output dirs and oversized files. */
async function stageDir(srcDir, dst, warnings) {
  async function walk(dir) {
    for (const e of await readdir(dir, { withFileTypes: true })) {
      if (e.name.startsWith('.') || RENDER_SKIP_DIRS.has(e.name)) continue;
      const full = path.join(dir, e.name);
      if (e.isDirectory()) { await walk(full); continue; }
      const rel = path.relative(srcDir, full);
      const info = await stat(full);
      if (info.size > RENDER_MAX_FILE) { warnings.push(`render: '${rel}' is larger than 8 MB and was skipped`); continue; }
      await mkdir(path.dirname(path.join(dst, rel)), { recursive: true });
      await copyFile(full, path.join(dst, rel));
    }
  }
  await walk(srcDir);
}

export async function render(input, opts = {}) {
  const { w, h } = parseRenderSize(opts.size);
  const scale = Number(opts.scale ?? 1);
  if (!(scale > 0) || scale > 4) throw new BuildError(`render: --scale must be between 0 and 4 (got '${opts.scale}')`);
  const target = renderTarget(opts.out || 'frames/');
  if (/\.mp4$/i.test(String(opts.out || ''))) {
    throw new BuildError('render: mp4 output belongs to the /video pipeline (`rendrix render` writes PNG, PDF or a PNG frame sequence for it to consume)');
  }
  const src = path.resolve(input);
  const st = existsSync(src) ? statSync(src) : null;
  if (!st) throw new BuildError(`render: '${input}' does not exist`);
  if (st.isFile() && !/\.html?$/i.test(src)) throw new BuildError(`render: '${input}' is not an HTML file (pass a .html page or a directory)`);
  const rt = needRuntime();
  const out = path.resolve(opts.out || 'frames/');
  const frames = Math.max(1, Math.min(3600, Number(opts.frames ?? 60) || 60));
  const frameMs = Math.max(0, Math.min(10_000, Number(opts.frameMs ?? opts.frame_ms ?? 50) || 0));

  const tmp = await mkdtemp(path.join(os.tmpdir(), 'rendrix-render-'));
  try {
    const warnings = [];
    let bundle;
    if (st.isDirectory() && existsSync(path.join(src, 'rendrix.json'))) {
      // Funnel project directories directly through buildApp so node_modules bare specifiers,
      // custom `entry`, and TS/JSX behave identically to `rendrix build`.
      const built = await buildApp(src, { typecheck: false });
      bundle = built.bundle;
      for (const warnText of built.warnings) warn(warnText);
    } else {
      let entry = 'index.html';
      if (st.isDirectory()) {
        await stageDir(src, tmp, warnings);
        if (!existsSync(path.join(tmp, 'index.html'))) {
          const htmls = (await readdir(tmp)).filter(f => /\.html?$/i.test(f)).sort();
          if (!htmls.length) throw new BuildError(`render: no .html file in '${input}'`);
          entry = htmls[0];
        }
      } else {
        if (!/\.html?$/i.test(src)) throw new BuildError(`render: '${input}' is not an HTML file (pass a .html page or a directory)`);
        const dir = path.dirname(src);
        await stagePage(dir, path.basename(src), tmp, warnings);
        await copyFile(src, path.join(tmp, 'index.html'));
      }
      await writeFile(path.join(tmp, 'rendrix.json'), JSON.stringify({ name: 'render', window: { width: w, height: h }, entry }));
      const built = await buildApp(tmp, { typecheck: false });
      bundle = built.bundle;
      for (const warnText of [...warnings, ...built.warnings]) warn(warnText);
    }
    const bundlePath = path.join(tmp, 'page.rdxapp');
    await writeBundle(bundle, bundlePath);
    const args = ['run', bundlePath, '--headless', '--size', `${w}x${h}`, '--scale', String(scale)];
    if (opts.script) args.push('--script', path.resolve(opts.script));
    if (target.kind === 'png') args.push('--screenshot', out);
    else if (target.kind === 'pdf') args.push('--pdf', out);
    else {
      await mkdir(out, { recursive: true });
      args.push('--frame-dir', out, '--frames', String(frames), '--frame-ms', String(frameMs));
    }
    const r = spawnSync(rt, args, { stdio: 'inherit' });
    if (r.status !== 0) throw new BuildError(`render failed (runtime exit ${r.status ?? 'unknown'})`);
    if (target.kind === 'frames') ok(`rendered ${frames} frame${frames === 1 ? '' : 's'} (${w}x${h}@${scale}x) → ${path.relative(process.cwd(), out) || '.'}`);
    else ok(`rendered ${w}x${h}@${scale}x → ${path.relative(process.cwd(), out)}`);
    return { out, kind: target.kind };
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
}

export { BUNDLE_FORMAT };
