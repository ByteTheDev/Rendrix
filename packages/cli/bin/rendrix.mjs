#!/usr/bin/env node
// The `rendrix` command line. Applications are TypeScript/TSX projects that run on Rendrix's own
// runtime (DOM + CSS + layout + GPU renderer). See `rendrix help`.

import path from 'node:path';
import { createRequire } from 'node:module';
import { BuildError } from '../src/app/build.mjs';
import { index as docsIndex, readDoc, search } from '../src/docs.mjs';
import { serve } from '../src/mcp.mjs';
import { setup } from '../src/setup.mjs';
import { build, check, clean, dev, doctor, init, pack, render, run, templateNames, themeNames, ui } from '../src/app/commands.mjs';
import { infoCmd, inspectCmd, benchmarkCmd, profileCmd, testCmd, auditCmd, migrateCmd, upgradeCmd } from '../src/app/dx.mjs';
import { generateSbom, generateLicenseReport, verifyPackage } from '../src/app/supply-chain.mjs';

const require = createRequire(import.meta.url);
const VERSION = require('../package.json').version;

const HELP = `rendrix ${VERSION}: build native apps with TypeScript, DOM and CSS (no Chromium, Electron or WebView)

Usage:
  rendrix init <dir> [--name N] [--template T] [--theme X]  create a new project (templates: ${templateNames().join(', ')})
  rendrix ui themes | ui add [dir] --theme X        add the rendrix/ui design kit (themes: ${themeNames().join(', ')})
  rendrix dev [dir] [--devtools] [--devtools-port P]  build, run with the overlay/protocol devtools, and rebuild on change
  rendrix native init|build|check|test|types|inspect|package [dir] [rust|c|cpp] [--release]
  rendrix build [dir] [--out file] [--no-typecheck] [--check-js] compile to a .rdxapp bundle
  rendrix run [dir] [--devtools] [--devtools-port P]  build and run once
  rendrix check [dir] [--check-js] [--strict]       type-check, and flag CSS the engine ignores
  rendrix package [dir] [--out file] [--runtime P] [--target TRIPLE] [--icon FILE] [--installer none|nsis|zip|tarball] [--sign] [--manifest file] [--manifest-key key.pem] [--publish-url url] [--app-version x.y.z]
  build a standalone executable, .app bundle (macOS) or tarball (Linux)
  rendrix render <page.html|dir> -o out.png|out.pdf|frames/ [--size WxH] [--scale S] [--frames N] [--frame-ms MS] [--script steps.json]
  render a page headlessly (PNG, PDF, or a PNG frame sequence for the /video pipeline)
  rendrix clean [dir]                               delete the project's dist/ and .rendrix/ folders
  rendrix info [dir] [--json]                       show runtime, host, project and config status
  rendrix inspect <dir|app.rdxapp|exe> [--json]     inspect project, bundle or packaged executable
  rendrix benchmark [items] [--json]                run the runtime pipeline benchmark
  rendrix profile <dir|app.rdxapp> [--json]         profile headless startup and snapshot metrics
  rendrix test [dir] [--json]                       run project tests with node --test
  rendrix audit [dir] [--json]                      audit permissions and source code security
  rendrix migrate [dir] [--json]                    check Electron / Node.js migration readiness
  rendrix sbom [dir] [--json]                       emit a CycloneDX 1.5 SBOM (npm + Cargo.lock)
  rendrix licenses [dir] [--json]                   report dependency licenses
  rendrix verify <exe> [--json]                     verify packaged executable trailer and SHA-256
  rendrix upgrade [--json]                          show upgrade guidance and version status
  rendrix doctor [dir] [--json]                     verify the toolchain, GPU, runtime and project
  rendrix docs [page] [--search words] [--json]     read the documentation
  rendrix mcp                                       serve the documentation to agents (MCP over stdio)
  rendrix setup | mcp install [--client claude|cursor] [--yes]  add the MCP server to an AI client
  rendrix help | version                            (also --help, -h, --version)

Permissions (rendrix.json "permissions"): network, network_allowlist, network_server, fs_read,
  fs_write, notifications, shortcuts, tray, env_read, env_write, process, process_allowlist,
  keychain, screen_capture, media_capture, background_service, db, max_execution_ms, max_memory_mb.
  Everything is denied unless listed; shortcuts and tray are desktop only.

Options (any command that takes [dir] defaults to the current directory):
  --target TRIPLE                                    package for another OS/arch (e.g. aarch64-apple-darwin,
                                                     x86_64-unknown-linux-gnu, i686-pc-windows-msvc / win32-x86,
                                                     i686-unknown-linux-gnu / linux-x86,
                                                     armv7-unknown-linux-gnueabihf / linux-armv7,
                                                     riscv64gc-unknown-linux-gnu / linux-riscv64);
                                                     needs --runtime or RENDRIX_HOME
                                                     Mobile: android-arm64, android-x64, android-armv7 (.apk),
                                                     ios-arm64 (.app/.ipa), ios-sim-arm64, ios-sim-x64
  --icon FILE                                        square .png or .icns used for the macOS/Linux app icon
  --headless / --screenshot <png> / --script <json>   passed through to the runtime by \`run\`
  --inspect <json> / --devtools-port <port>           JSON snapshot / attachable CDP-subset WebSocket server (127.0.0.1)
`;

function parse(argv) {
  const opts = { _: [], runtimeArgs: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--no-typecheck') opts.typecheck = false;
    else if (a === '--check-js') opts.checkJs = true;
    else if (a === '--strict') opts.strict = true;
    else if (a === '--no-hot') opts.hot = false;
    else if (a === '--hot') opts.hot = true;
    else if (a === '--out' || a === '-o') opts.out = argv[++i];
    else if (a === '--frames') opts.frames = argv[++i];
    else if (a === '--frame-ms') opts.frameMs = argv[++i];
    else if (a === '--name') opts.name = argv[++i];
    else if (a === '--template') opts.template = argv[++i];
    else if (a === '--theme') opts.theme = argv[++i];
    else if (a === '--runtime') opts.runtime = argv[++i];
    else if (a === '--target') opts.target = argv[++i];
    else if (a === '--icon') opts.icon = argv[++i];
    else if (a === '--installer') opts.installer = argv[++i];
    else if (a === '--sign') opts.sign = true;
    else if (a === '--json') opts.json = true;
    else if (a === '--yes') opts.yes = true;
    else if (a === '--client') opts.client = argv[++i] ?? '';
    else if (a === '--search') opts.search = argv[++i] ?? '';
    else if (a === '--manifest') opts.manifest = argv[++i];
    else if (a === '--manifest-key') opts.manifestKey = argv[++i];
    else if (a === '--publish-url') opts.publishUrl = argv[++i];
    else if (a === '--app-version') opts.appVersion = argv[++i];
    else if (a === '--headless') opts.runtimeArgs.push(a);
    else if (a === '--devtools') opts.runtimeArgs.push(a);
    else if (a === '--devtools-port') opts.runtimeArgs.push(a, argv[++i]);
    else if (a.startsWith('--devtools-port=')) opts.runtimeArgs.push(a);
    else if (a === '--inspect') opts.runtimeArgs.push(a, argv[++i]);
    else if (['--screenshot', '--script', '--size', '--scale'].includes(a)) {
      const v = argv[++i];
      opts.runtimeArgs.push(a, v);
      if (a === '--size') opts.size = v;
      else if (a === '--scale') opts.scale = v;
      else if (a === '--script') opts.script = v;
    }
    else if (a.startsWith('--')) throw new BuildError(`unknown option ${a}. Try \`rendrix help\`.`);
    else opts._.push(a);
  }
  return opts;
}

function docs(opts) {
  const page = opts._[0];
  if (opts.search !== undefined) {
    const hits = search(opts.search);
    console.log(opts.json ? JSON.stringify(hits, null, 2) : hits.map(h => `[${h.page}]\n${h.text}`).join('\n\n') || 'No matches.');
  } else if (page) {
    let markdown;
    try { markdown = readDoc(page); } catch (e) { throw new BuildError(e.message); }
    console.log(opts.json ? JSON.stringify({ id: page, markdown }) : markdown);
  } else {
    const pages = docsIndex();
    console.log(opts.json ? JSON.stringify(pages, null, 2) : pages.map(p => `${p.id.padEnd(14)} ${p.summary}`).join('\n'));
  }
  return 0;
}

async function main() {
  const argv = process.argv.slice(2);
  if (argv[0] === 'native') return (await import('../src/app/native.mjs')).nativeCommand(argv.slice(1));
  if (argv.includes('--help') || argv.includes('-h')) { console.log(HELP); return 0; }
  if (argv[0] === '--version') { console.log(VERSION); return 0; }
  const cmd = argv[0] && !argv[0].startsWith('-') ? argv.shift() : 'help';
  const opts = parse(argv);
  const dir = path.resolve(opts._[0] || '.');
  switch (cmd) {
    case 'init': if (!opts._[0]) throw new BuildError('usage: rendrix init <dir>'); return init(opts._[0], opts);
    case 'ui': return ui(opts._[0], opts._.slice(1), opts);
    case 'build': await build(dir, opts); return 0;
    case 'check': await check(dir, opts); return 0;
    case 'run': return run(dir, opts);
    case 'dev': await dev(dir, opts); return 0;
    case 'package': await pack(dir, opts); return 0;
    case 'render': if (!opts._[0]) throw new BuildError('usage: rendrix render <page.html|dir> -o out.png|out.pdf|frames/'); await render(opts._[0], opts); return 0;
    case 'clean': await clean(dir); return 0;
    case 'info': return infoCmd(dir, opts, VERSION);
    case 'inspect': if (!opts._[0]) throw new BuildError('usage: rendrix inspect <dir|app.rdxapp|exe>'); return inspectCmd(opts._[0], opts);
    case 'benchmark': return benchmarkCmd(dir, opts);
    case 'profile': if (!opts._[0]) throw new BuildError('usage: rendrix profile <dir|app.rdxapp>'); return profileCmd(opts._[0], opts);
    case 'test': return testCmd(dir, opts);
    case 'audit': return auditCmd(dir, opts);
    case 'migrate': return migrateCmd(dir, opts);
    case 'sbom': console.log(JSON.stringify(await generateSbom(dir, { cliVersion: VERSION }), null, 2)); return 0;
    case 'licenses': console.log(JSON.stringify(await generateLicenseReport(dir), null, 2)); return 0;
    case 'verify': if (!opts._[0]) throw new BuildError('usage: rendrix verify <file>'); { const r = await verifyPackage(path.resolve(opts._[0])); console.log(JSON.stringify(r, null, 2)); return r.valid ? 0 : 1; }
    case 'upgrade': return upgradeCmd(opts, VERSION);
    case 'doctor': return doctor(dir, opts);
    case 'docs': return docs(opts);
    case 'setup': return setup(opts);
    case 'mcp':
      if (opts._[0] === 'install') return setup(opts);
      if (opts._[0]) throw new BuildError('usage: rendrix mcp [install]');
      await serve(VERSION); return 0;
    case 'version': console.log(VERSION); return 0;
    case 'help': default: console.log(HELP); return cmd === 'help' ? 0 : 2;
  }
}

main().then(code => {
  // `docs` and `mcp` write to pipes that may still be draining, so let Node exit by itself.
  if (['docs', 'mcp'].includes(process.argv[2])) process.exitCode = code || 0;
  else process.exit(code || 0);
}, e => {
  console.error(e instanceof BuildError ? `error: ${e.message}` : e.stack || String(e));
  process.exit(1);
});
