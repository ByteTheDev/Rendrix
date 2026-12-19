// Regenerate src/app/css-support.json from the engine's property parser, so `rendrix check`
// knows exactly which CSS properties the Rendrix engine applies. Run after adding a property:
//   node packages/cli/scripts/gen-css-support.mjs
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const cli = path.resolve(here, '..');
const source = path.resolve(cli, '..', '..', 'engine', 'crates', 'rendrix-css', 'src', 'properties.rs');

export function supportedProperties(rust) {
  const start = rust.indexOf('fn apply_inner(');
  if (start < 0) throw new Error('apply_inner not found in properties.rs');
  // The top-level arms of apply_inner's `match name` (8-space indent): quoted names before `=>`.
  // Deeper arms match values (`solid`, `auto`…), not properties.
  const body = rust.slice(start, rust.indexOf('\nfn ', start + 10));
  const names = new Set();
  for (const line of body.split('\n')) {
    const m = /^ {8}((?:"[a-z-]+"\s*\|\s*)*"[a-z-]+")\s*(?:if [^=]*)?=>/.exec(line);
    if (!m) continue;
    for (const q of m[1].matchAll(/"([a-z-]+)"/g)) names.add(q[1]);
  }
  // Logical margin/padding/inset properties, mapped to physical sides before apply_inner.
  // Logical border properties likewise (logical_border).
  for (const fn of ['pub fn logical_sides(', 'pub fn logical_border(']) {
    const logical = rust.indexOf(fn);
    if (logical < 0) continue;
    const block = rust.slice(logical, rust.indexOf('\n}', logical));
    for (const m of block.matchAll(/^\s*"([a-z-]+)" =>/gm)) names.add(m[1]);
  }
  return [...names].sort();
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const props = supportedProperties(readFileSync(source, 'utf8'));
  const out = path.join(cli, 'src', 'app', 'css-support.json');
  writeFileSync(out, JSON.stringify({ generatedFrom: 'engine/crates/rendrix-css/src/properties.rs', properties: props }, null, 1) + '\n');
  console.log(`${props.length} properties → ${path.relative(process.cwd(), out)}`);
}
