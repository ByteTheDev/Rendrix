// The Rendrix documentation as data: used by `rendrix docs`, `rendrix mcp` and website/build-docs.mjs.
// Pages are the Markdown files in ../docs; the list below sets their order and summaries.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

export const DOCS_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'docs');

export const PAGES = [
  ['overview', 'Start', 'What Rendrix is, the system in one picture, and rules that surprise people.'],
  ['install', 'Start', 'One-command install, the MCP server, and reading everything with curl.'],
  ['quickstart', 'Start', 'Build the runtime, create an app, ship it.'],
  ['project', 'Start', 'Project layout, rendrix.json, tsconfig and assets.'],
  ['design', 'Start', 'Designed templates, the rendrix/ui kit and themes, and checking the result visually.'],
  ['pipeline', 'How it works', 'TypeScript to bundle to executable, and hot reload.'],
  ['frame-loop', 'How it works', 'Input, events, one frame, and runtime limits.'],
  ['engine', 'How it works', 'Crates, DOM, CSS, layout, text and the GPU renderer.'],
  ['graphics', 'How it works', 'GPU ownership, Canvas 2D, layer cache, damage tracking and graphics DevTools.'],
  ['javascript', 'How it works', 'QuickJS, the JSX runtime and which Web APIs exist.'],
  ['native-api', 'Reference', 'The rendrix module: window, files, dialogs, tray, updates, 3D.'],
  ['webgpu', 'Reference', 'navigator.gpu on native targets: what works, what does not, memory and device loss.'],
  ['shaders', 'Reference', 'rendrix.gfx: WGSL effects on elements, and compute shaders.'],
  ['cli', 'Reference', 'Commands, flags, targets, exit codes and environment variables.'],
  ['headless', 'Reference', 'Screenshots, scripted tests and the inspector.'],
  ['compatibility', 'Reference', 'Exactly what is supported, partial and missing.'],
  ['safety', 'Reference', 'Permissions and what is not enforced.'],
  ['mobile', 'Reference', 'Experimental Android and iOS.'],
  ['agents', 'Agents', 'MCP server, CLI and HTTP access for AI agents.'],
].map(([id, group, summary]) => ({ id, group, summary }));

/** Pages copied from the repository's docs/ folder by website/build-docs.mjs. */
export const MIRRORED = { compatibility: 'COMPATIBILITY.md', safety: 'SAFETY.md', mobile: 'MOBILE.md', webgpu: 'WEBGPU.md', shaders: 'SHADERS.md', graphics: 'GRAPHICS.md' };

export function readPage(id) {
  const page = PAGES.find(p => p.id === id);
  if (!page) return null;
  const markdown = readFileSync(path.join(DOCS_DIR, `${id}.md`), 'utf8').replace(/\r\n/g, '\n');
  const title = /^# (.+)$/m.exec(markdown)?.[1] ?? id;
  return { ...page, title, markdown };
}

/** Split a page at its `##` headings, ignoring headings inside code fences. */
export function sections(markdown) {
  const out = [{ heading: '', lines: [] }];
  let fenced = false;
  for (const line of markdown.split('\n')) {
    if (line.startsWith('```')) fenced = !fenced;
    const m = !fenced && /^## (.+)$/.exec(line);
    if (m) out.push({ heading: m[1], lines: [line] });
    else out[out.length - 1].lines.push(line);
  }
  return out.map(s => ({ heading: s.heading, text: s.lines.join('\n').trim() })).filter(s => s.text);
}

const headings = markdown => sections(markdown).map(s => s.heading).filter(Boolean);

export function index() {
  return PAGES.map(p => {
    const page = readPage(p.id);
    return { id: p.id, title: page.title, group: p.group, summary: p.summary, sections: headings(page.markdown) };
  });
}

export function readDoc(id, section) {
  const page = readPage(id);
  if (!page) throw new Error(`unknown page '${id}' (pages: ${PAGES.map(p => p.id).join(', ')})`);
  if (!section) return page.markdown;
  const found = sections(page.markdown).find(s => s.heading.toLowerCase() === String(section).toLowerCase());
  if (!found) throw new Error(`page '${id}' has no section '${section}' (sections: ${headings(page.markdown).join(', ')})`);
  return found.text;
}

/** Rank sections by the query words they contain; page titles and headings weigh more. */
export function search(query, limit = 5) {
  const words = [...new Set(String(query).toLowerCase().match(/[a-z0-9_:.-]*[a-z0-9]/g) ?? [])];
  const hits = [];
  for (const p of PAGES) {
    const page = readPage(p.id);
    for (const s of sections(page.markdown)) {
      const text = s.text.toLowerCase();
      const head = `${page.title} ${s.heading}`.toLowerCase();
      let score = 0;
      for (const w of words) {
        const count = text.split(w).length - 1;
        if (count || head.includes(w)) score += 20 + Math.min(count, 5) + (head.includes(w) ? 8 : 0);
      }
      if (score) hits.push({ page: p.id, section: s.heading, score, text: s.text });
    }
  }
  const max = Number.isInteger(limit) && limit > 0 ? Math.min(limit, 20) : 5;
  return hits.sort((a, b) => b.score - a.score).slice(0, max);
}
