// `rendrix setup` / `rendrix mcp install`: offer to add the documentation MCP server to AI clients.
// Nothing is changed without a "yes" at the prompt, `--yes` or `--client`.
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline/promises';
import { fileURLToPath } from 'node:url';
import { BuildError } from './app/build.mjs';

const BIN = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'bin', 'rendrix.mjs');

/** How a client should start the server. A run through `npx` has no lasting install path. */
export function serverEntry(bin = BIN) {
  return /[\\/]_npx[\\/]/.test(bin)
    ? { command: 'npx', args: ['-y', '@renasine-studios/rendrix', 'mcp'] }
    : { command: process.execPath, args: [bin, 'mcp'] };
}

function claude(args) {
  if (process.platform !== 'win32') return spawnSync('claude', args, { encoding: 'utf8' });
  // `claude` may be a .cmd shim, which needs a shell; every argument is quoted.
  return spawnSync(['claude', ...args.map(a => `"${a}"`)].join(' '), { encoding: 'utf8', shell: true });
}

const cursorDir = () => path.join(os.homedir(), '.cursor');

const CLIENTS = {
  claude: {
    label: 'Claude Code',
    detected: () => claude(['--version']).status === 0,
    install() {
      const { command, args } = serverEntry();
      const r = claude(['mcp', 'add', '--scope', 'user', 'rendrix', '--', command, ...args]);
      if (r.status !== 0) throw new BuildError(`claude mcp add failed: ${(r.stderr || r.stdout || 'could not run claude').trim()}`);
      return 'added to Claude Code (user scope)';
    },
  },
  cursor: {
    label: 'Cursor',
    detected: () => existsSync(cursorDir()),
    install() {
      const file = path.join(cursorDir(), 'mcp.json');
      let config = {};
      if (existsSync(file)) {
        try { config = JSON.parse(readFileSync(file, 'utf8')); }
        catch (e) { throw new BuildError(`${file} is not valid JSON, so it was left unchanged: ${e.message}`); }
      }
      config.mcpServers = { ...config.mcpServers, rendrix: serverEntry() };
      mkdirSync(cursorDir(), { recursive: true });
      writeFileSync(file, JSON.stringify(config, null, 2) + '\n');
      return `added to Cursor (${file})`;
    },
  },
};

function manual() {
  return [
    'To add the Rendrix MCP server yourself:',
    '  rendrix mcp install --client claude      (or --client cursor)',
    'Any other MCP client:',
    JSON.stringify({ mcpServers: { rendrix: serverEntry() } }, null, 2),
  ].join('\n');
}

async function confirm(question) {
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  // Ctrl+C or a closed input counts as "no".
  const closed = new Promise(resolve => rl.once('close', () => resolve('n')));
  try { return /^y(es)?$/i.test((await Promise.race([rl.question(`${question} [y/N] `), closed])).trim()); }
  finally { rl.close(); }
}

export async function setup(opts = {}) {
  if (opts.client !== undefined) {
    if (!Object.hasOwn(CLIENTS, opts.client)) throw new BuildError(`unknown client '${opts.client}' (supported: ${Object.keys(CLIENTS).join(', ')})`);
    console.log(CLIENTS[opts.client].install());
    return 0;
  }
  if (!opts.yes) {
    if (!process.stdin.isTTY || !process.stdout.isTTY) {
      console.log(`No terminal to ask in, so nothing was changed.\n\n${manual()}`);
      return 0;
    }
    console.log('The Rendrix MCP server lets your AI assistant list, search and read the Rendrix documentation. It is read-only.');
    if (!await confirm('Do you want to install the MCP server?')) { console.log(`Skipped.\n\n${manual()}`); return 0; }
  }
  const found = Object.values(CLIENTS).filter(c => c.detected());
  if (!found.length) { console.log(`No supported client was found.\n\n${manual()}`); return 0; }
  let failed = 0;
  for (const client of found) {
    if (!opts.yes && !await confirm(`Add it to ${client.label}?`)) continue;
    try { console.log(client.install()); }
    catch (e) { failed++; console.error(`error: ${e.message}`); }
  }
  return failed ? 1 : 0;
}
