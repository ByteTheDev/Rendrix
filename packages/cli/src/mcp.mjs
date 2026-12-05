// `rendrix mcp`: a read-only Model Context Protocol server over stdio (newline-delimited JSON-RPC 2.0).
import { createInterface } from 'node:readline';
import { index, readDoc, search } from './docs.mjs';

const PROTOCOLS = ['2025-06-18', '2025-03-26', '2024-11-05'];

export const TOOLS = [
  { name: 'list_docs', description: 'List the Rendrix documentation pages with summaries and section names. Start here.', inputSchema: { type: 'object', properties: {} } },
  { name: 'search_docs', description: 'Search the Rendrix documentation and return the best matching sections.', inputSchema: { type: 'object', properties: { query: { type: 'string' }, limit: { type: 'integer', minimum: 1, maximum: 20 } }, required: ['query'] } },
  { name: 'read_doc', description: 'Read one Rendrix documentation page, or a single section of it, as Markdown.', inputSchema: { type: 'object', properties: { page: { type: 'string', description: 'Page id from list_docs' }, section: { type: 'string' } }, required: ['page'] } },
];

function callTool(name, args = {}) {
  if (name === 'list_docs') return JSON.stringify(index(), null, 2);
  if (name === 'search_docs') {
    if (typeof args.query !== 'string' || !args.query.trim()) throw new Error('search_docs needs a non-empty "query"');
    const hits = search(args.query, args.limit);
    if (!hits.length) return 'No matches. Use list_docs to see the pages.';
    return hits.map(h => `<!-- page: ${h.page}${h.section ? `, section: ${h.section}` : ''} -->\n${h.text}`).join('\n\n---\n\n');
  }
  return readDoc(args.page, args.section);
}

/** Answer one JSON-RPC message; returns null for notifications. */
export function handle(message, version = '0.0.0') {
  const { id, method, params = {} } = message ?? {};
  if (id === undefined || id === null) return null;
  const reply = result => ({ jsonrpc: '2.0', id, result });
  const error = (code, text) => ({ jsonrpc: '2.0', id, error: { code, message: text } });
  if (method === 'initialize') {
    return reply({
      protocolVersion: PROTOCOLS.includes(params.protocolVersion) ? params.protocolVersion : PROTOCOLS[0],
      capabilities: { tools: {} },
      serverInfo: { name: 'rendrix-docs', version },
      instructions: 'Documentation for Rendrix, a native TypeScript/CSS rendering engine. It is not a browser: read the "agents" and "compatibility" pages before writing app code.',
    });
  }
  if (method === 'ping') return reply({});
  if (method === 'tools/list') return reply({ tools: TOOLS });
  if (method === 'tools/call') {
    if (!TOOLS.some(t => t.name === params.name)) return error(-32602, `unknown tool '${params.name}'`);
    try { return reply({ content: [{ type: 'text', text: callTool(params.name, params.arguments) }] }); }
    catch (e) { return reply({ content: [{ type: 'text', text: e.message }], isError: true }); }
  }
  return error(-32601, `method not found: ${method}`);
}

export function serve(version, input = process.stdin, output = process.stdout) {
  const lines = createInterface({ input, crlfDelay: Infinity });
  lines.on('line', line => {
    if (!line.trim()) return;
    let response;
    try { response = handle(JSON.parse(line), version); }
    catch { response = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'parse error' } }; }
    if (response) output.write(JSON.stringify(response) + '\n');
  });
  return new Promise(resolve => lines.on('close', resolve));
}
