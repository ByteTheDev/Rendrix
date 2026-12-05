// Generates the documentation page's data from packages/cli/docs:
//   website/reference/<page>.md, website/reference/index.json, website/llms.txt, and every page
//   embedded as Markdown in website/documentation.html, so `curl` gets the whole documentation.
// The compatibility, safety and mobile pages are first mirrored from the repository's docs/.
//
// Usage: node website/build-docs.mjs          write
//        node website/build-docs.mjs --check  fail if anything is out of date
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { DOCS_DIR, MIRRORED, PAGES, index, readPage } from '../packages/cli/src/docs.mjs';

const website = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(website, '..');
const check = process.argv.includes('--check');
const stale = [];
const lf = s => s.replace(/\r\n/g, '\n');

async function emit(file, text) {
  const current = await readFile(file, 'utf8').then(lf, () => null);
  if (current === text) return;
  if (check) { stale.push(path.relative(repo, file)); return; }
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, text);
}

// Links between repository docs become page links where there is a page, GitHub links otherwise.
for (const [id, name] of Object.entries(MIRRORED)) {
  const source = lf(await readFile(path.join(repo, 'docs', name), 'utf8'));
  const text = source.replace(/\]\((?!https?:|#)([^)\s]+)\)/g, (_all, link) => {
    const [file, hash] = link.split('#');
    const page = Object.keys(MIRRORED).find(k => MIRRORED[k] === file);
    if (page) return `](${page}.md${hash ? '#' + hash : ''})`;
    return `](https://github.com/ByteTheDev/Rendrix/blob/main/${path.posix.join('docs', link)})`;
  });
  await emit(path.join(DOCS_DIR, `${id}.md`), text);
}

const pages = PAGES.map(p => readPage(p.id));
for (const p of pages) await emit(path.join(website, 'reference', `${p.id}.md`), p.markdown);

const toc = index();
await emit(path.join(website, 'reference', 'index.json'),
  JSON.stringify({ name: 'Rendrix documentation', pages: toc.map(p => ({ ...p, file: `${p.id}.md` })) }, null, 2) + '\n');
const groups = [...new Set(toc.map(p => p.group))].map(g =>
  `\n## ${g}\n\n` + toc.filter(p => p.group === g).map(p => `- [${p.title}](reference/${p.id}.md): ${p.summary}`).join('\n') + '\n');
await emit(path.join(website, 'llms.txt'),
  '# Rendrix\n\n> A rendering engine and application runtime: TypeScript, DOM and CSS drawn natively on the GPU, without a browser engine. Status: early.\n\n' +
  'Everything in one response: [documentation.html](documentation.html). Machine-readable index: [reference/index.json](reference/index.json). Install and MCP server: [reference/install.md](reference/install.md).\n' +
  groups.join(''));
// Markdown stays unescaped inside the script elements; only a closing script tag has to be broken up.
const embedded = pages.map(p =>
  `<script type="text/markdown" data-id="${p.id}" data-title="${p.title}" data-group="${p.group}">\n${p.markdown.replace(/<\/(script)/gi, '<\\/$1').trim()}\n</script>\n`).join('');
const htmlFile = path.join(website, 'documentation.html');
const html = lf(await readFile(htmlFile, 'utf8'));
const block = /(<!-- docs:start -->\n)[\s\S]*?(<!-- docs:end -->)/;
if (!block.test(html)) throw new Error('documentation.html has no docs:start / docs:end markers');
await emit(htmlFile, html.replace(block, (_all, start, end) => start + embedded + end));

if (stale.length) { console.error(`Out of date (run node website/build-docs.mjs):\n  ${stale.join('\n  ')}`); process.exit(1); }
console.log(check ? 'Docs are up to date.' : `Built ${pages.length} documentation pages.`);
