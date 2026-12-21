import { readFileSync } from 'node:fs';
const template = readFileSync(new URL('./native-bridge.js', import.meta.url), 'utf8');
const ident = value => {
  if (typeof value !== 'string' || !/^[a-zA-Z_]\w*$/.test(value)) throw Error('Invalid native identifier ' + value);
  return value;
};
export function bindings(name, schema) {
  if (schema.abi !== 1 || !Array.isArray(schema.exports)) throw Error('Expected native ABI 1');
  const js = [`const bridge = globalThis[${JSON.stringify('__rdx:' + name)}];
if (!bridge) throw Error('Native module unavailable: ${name}');
`, template];
  const ts = [`export interface NativeError extends Error { code: string }
export interface NativeTask<T> extends Promise<T> {
  cancel(): void;
  onProgress(fn: (value: unknown) => void): () => void;
}`];
  const { constants = {}, enums = {}, classes = {} } = schema.metadata ?? {};
  const hidden = new Set();
  const args = list => list.map(([n,t],i) => {
    const optional = list.slice(i).every(([,t]) => t.endsWith(' | undefined'));
    return ident(n) + (optional ? '?' : '') + ': ' + (t === 'Uint8Array' ? 'ArrayBuffer | ArrayBufferView' : t);
  }).join(', ');
  const result = f => f.async ? 'NativeTask<' + f.result + '>' : f.result;
  const lookup = n => {
    hidden.add(ident(n));
    const f = schema.exports.find(f => f.name === n);
    if (!f) throw Error('Missing class export ' + n);
    return f;
  };
  for (const [key,c] of Object.entries(classes)) {
    const ctor = lookup(c.constructor), dispose = lookup(c.dispose);
    if (ctor.async || dispose.async || ctor.result !== 'number') throw Error('Invalid resource lifecycle');
    const registry = 'finalize' + ident(key);
    js.push(`const ${registry} = new FinalizationRegistry(id => ${c.dispose}(id));
export class ${key} {
  #id;
  constructor(...args) { this.#id = ${c.constructor}(...args); ${registry}.register(this, this.#id, this); }
  dispose() {
    if (this.#id !== undefined) { ${c.dispose}(this.#id); ${registry}.unregister(this); this.#id = undefined; }
  }`);
    ts.push(`export class ${key} { constructor(${args(ctor.args)}); dispose(): void;`);
    for (const method of c.methods) {
      const f = lookup(method);
      js.push(`${method}(...args) { return ${method}(this.#id, ...args); }`);
      ts.push(`${method}(${args(f.args.slice(1))}): ${result(f)};`);
    }
    for (const prop of c.properties) {
      const f = lookup(prop);
      js.push(`get ${prop}() { return ${prop}(this.#id); }`);
      ts.push(`readonly ${prop}: ${result(f)};`);
    }
    js.push('}'); ts.push('}');
  }
  for (const [key,v] of Object.entries(constants)) {
    js.push(`export const ${ident(key)} = ${JSON.stringify(v)};`);
    ts.push(`export const ${key}: ${JSON.stringify(v)};`);
  }
  for (const [key,v] of Object.entries(enums)) {
    js.push(`export const ${ident(key)} = Object.freeze(${JSON.stringify(v)});`);
    ts.push(`export enum ${key} { ${Object.entries(v).map(([n,x]) => ident(n) + ' = ' + JSON.stringify(x)).join(', ')} }`);
  }
  const seen = new Set();
  schema.exports.forEach((f,i) => {
    const n = ident(f.name);
    if (seen.has(n) || typeof f.async !== 'boolean' || typeof f.result !== 'string') throw Error('Invalid export ' + n);
    seen.add(n);
    const buffers = f.args.map(([,t],i) => t === 'Uint8Array' ? i : -1).filter(i => i >= 0);
    if (buffers.length > 1) throw Error('ABI 1 accepts one binary argument');
    js.push(`${hidden.has(n) ? '' : 'export '}function ${n}(...args) { return call(${i}, args, ${buffers[0] ?? -1}, ${f.async}); }`);
    if (!hidden.has(n)) ts.push(`export function ${n}(${args(f.args)}): ${result(f)};`);
  });
  return { js: js.join('\n') + '\n', ts: ts.join('\n') + '\n' };
}
