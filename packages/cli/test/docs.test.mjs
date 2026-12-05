import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { PAGES, index, readDoc, readPage, search, sections } from '../src/docs.mjs';
import { handle } from '../src/mcp.mjs';
import os from 'node:os';
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from 'node:fs';

const here = path.dirname(fileURLToPath(import.meta.url));
const bin = path.resolve(here, '..', 'bin', 'rendrix.mjs');
const cli = (args, input) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', input });

test('every page exists and its page links resolve', () => {
  for (const { id } of PAGES) {
    for (const m of readPage(id).markdown.matchAll(/\]\(([a-z-]+)\.md(?:#[^)]*)?\)/g)) {
      assert.ok(PAGES.some(p => p.id === m[1]), `${id} links to missing page ${m[1]}`);
    }
  }
  assert.equal(index().length, PAGES.length);
});

test('sections ignore headings inside code fences', () => {
  assert.deepEqual(sections('# T\n```sh\n## no\n```\n## yes\nx').map(s => s.heading), ['', 'yes']);
});

test('search and read find content', () => {
  assert.equal(search('inspector snapshot', 3)[0].page, 'headless');
  assert.match(readDoc('pipeline', 'hot reload'), /hot-update\.json/);
  assert.throws(() => readDoc('../package'), /unknown page/);
});

test('rendrix docs prints JSON and whole pages', () => {
  assert.equal(JSON.parse(cli(['docs', '--json']).stdout).length, PAGES.length);
  assert.equal(cli(['docs', 'compatibility']).stdout, readDoc('compatibility') + '\n');
  assert.ok(JSON.parse(cli(['docs', '--search', 'permissions', '--json']).stdout).length);
  assert.equal(cli(['docs', 'nope']).status, 1);
});

test('rendrix mcp speaks JSON-RPC over stdio', () => {
  const requests = [
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05' } },
    { jsonrpc: '2.0', method: 'notifications/initialized' },
    { jsonrpc: '2.0', id: 2, method: 'tools/list' },
    { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'read_doc', arguments: { page: 'agents' } } },
  ];
  const r = cli(['mcp'], requests.map(q => JSON.stringify(q)).join('\n') + '\nnot json\n');
  assert.equal(r.status, 0, r.stderr);
  const out = r.stdout.trim().split('\n').map(l => JSON.parse(l));
  assert.deepEqual(out.map(o => o.id), [1, 2, 3, null]);
  assert.equal(out[0].result.protocolVersion, '2024-11-05');
  assert.equal(out[1].result.tools.length, 3);
  assert.match(out[2].result.content[0].text, /Working with agents/);
  assert.equal(out[3].error.code, -32700);
  assert.equal(handle({ id: 4, method: 'tools/call', params: { name: 'read_doc', arguments: { page: 'x' } } }).result.isError, true);
});

test('setup changes nothing without a terminal; --client cursor merges its config', () => {
  const home = mkdtempSync(path.join(os.tmpdir(), 'rendrix-home-'));
  const file = path.join(home, '.cursor', 'mcp.json');
  const run = args => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', input: 'y\n', env: { ...process.env, HOME: home, USERPROFILE: home } });
  try {
    mkdirSync(path.dirname(file));
    assert.match(run(['setup']).stdout, /nothing was changed/);
    assert.equal(existsSync(file), false);
    writeFileSync(file, '{"mcpServers":{"other":{"command":"x"}}}');
    assert.equal(run(['mcp', 'install', '--client', 'cursor']).status, 0);
    const { mcpServers } = JSON.parse(readFileSync(file, 'utf8'));
    assert.deepEqual(Object.keys(mcpServers), ['other', 'rendrix']);
    assert.equal(mcpServers.rendrix.args.at(-1), 'mcp');
    writeFileSync(file, 'broken');
    assert.equal(run(['mcp', 'install', '--client', 'cursor']).status, 1);
    assert.equal(readFileSync(file, 'utf8'), 'broken');
    assert.equal(run(['mcp', 'install', '--client', 'nope']).status, 1);
  } finally { rmSync(home, { recursive: true, force: true }); }
});

const generator = path.resolve(here, '..', '..', '..', 'website', 'build-docs.mjs');
test('generated documentation is up to date', { skip: !existsSync(generator) }, () => {
  const r = spawnSync(process.execPath, [generator, '--check'], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
});
