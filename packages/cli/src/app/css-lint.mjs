// CSS support lint for `rendrix check`: flags CSS that the Rendrix engine ignores, so a design
// never fails silently (an unsupported declaration is simply dropped at runtime, exactly like an
// invalid one in a browser). The property list is generated from the engine's own parser by
// scripts/gen-css-support.mjs; everything else here is a small, explicit list of known gaps with
// the replacement to use instead.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const SUPPORTED = new Set(JSON.parse(readFileSync(path.join(here, 'css-support.json'), 'utf8')).properties);

/** Advice for unsupported properties people (and agents) reach for most. */
const PROPERTY_HINTS = {
  'shape-outside': 'floats wrap as rectangles; not available.',
  'initial-letter': 'not available; wrap the first letter in a span with a larger font-size and float: left.',
  perspective: '3D transforms are flattened; use rendrix-scene for real 3D.',
  'backface-visibility': '3D transforms are flattened; use rendrix-scene for real 3D.',
  'transform-style': '3D transforms are flattened; use rendrix-scene for real 3D.',
  'anchor-name': 'anchor positioning is not available; position the popover from script (getBoundingClientRect).',
  'position-anchor': 'anchor positioning is not available; position the popover from script (getBoundingClientRect).',
  'position-area': 'anchor positioning is not available; position the popover from script (getBoundingClientRect).',
  'view-transition-name': 'view transitions are not available; animate with transitions or @keyframes.',
  'scroll-snap-type': 'scroll snapping is not available.',
  'scroll-snap-align': 'scroll snapping is not available.',
  'animation-timeline': 'scroll-driven animations are not available; drive them from a scroll listener.',
  'scroll-timeline': 'scroll-driven animations are not available; drive them from a scroll listener.',
  'view-timeline': 'scroll-driven animations are not available; drive them from a scroll listener.',
  zoom: 'use transform: scale() or change font-size.',
  'field-sizing': 'not available; size the control with width/height.',
  'interpolate-size': 'not available; transition max-height or grid-template-rows (0fr → 1fr) instead.',
  'font-variation-settings': 'variable-font axes are not applied; use font-weight / font-stretch.',
  'box-decoration-break': 'not available.',
  'offset-path': 'motion paths are not available; animate transform instead.',
  'text-box-trim': 'not available; tune line-height and padding.',
  'text-box': 'not available; tune line-height and padding.',
  'mask-size': 'mask-image covers the box; set its size inside the gradient instead.',
  'mask-position': 'mask-image covers the box; set its position inside the gradient instead.',
  'mask-repeat': 'mask-image covers the box once.',
};

const FONT_FACE_DESCRIPTORS = new Set(['font-family', 'src', 'font-weight', 'font-style', 'font-display', 'unicode-range', 'font-stretch', 'ascent-override', 'descent-override', 'line-gap-override', 'size-adjust']);
// Properties that change nothing a person could see in a Rendrix window (rendering hints,
// browser chrome, print). Ignored silently so the lint only flags declarations that matter.
const NO_VISIBLE_EFFECT = new Set([
  'speak', 'image-rendering', 'font-optical-sizing', 'font-synthesis', 'font-size-adjust', 'unicode-bidi',
  'widows', 'orphans', 'math-style', 'caret-shape', 'margin-trim', 'text-justify', 'line-break', 'print-color-adjust', '-webkit-print-color-adjust',
  '-webkit-text-size-adjust',
  'text-size-adjust', 'forced-color-adjust', 'page-break-inside', 'break-inside',
]);
const SUPPORTED_AT_RULES = new Set(['media', 'supports', 'layer', 'container', 'keyframes', '-webkit-keyframes', 'font-face', 'import', 'charset', 'property']);
const SUPPORTED_PSEUDO_ELEMENTS = new Set(['before', 'after', 'placeholder', 'selection']);

/** Value-level gaps: a regex over the declaration value, with the advice. */
const VALUE_CHECKS = [
  { re: /\b(anchor|anchor-size)\(/, msg: 'anchor positioning is not available; position it from script.' },
];

/** Blank out comments but keep newlines, so offsets still map to lines. */
function stripComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, c => c.replace(/[^\n]/g, ' '));
}

function lineOf(text, index) {
  let n = 1;
  for (let i = 0; i < index && i < text.length; i++) if (text.charCodeAt(i) === 10) n++;
  return n;
}

/**
 * Lint one stylesheet. Returns `{ line, message }` findings (1-based lines). `lineOffset` shifts
 * lines for CSS embedded in an HTML <style> element.
 */
export function lintCss(source, lineOffset = 0) {
  const css = stripComments(source);
  const out = [];
  const seen = new Set();
  const report = (index, message) => {
    const line = lineOf(css, index) + lineOffset;
    const key = `${line}:${message}`;
    if (!seen.has(key)) { seen.add(key); out.push({ line, message }); }
  };
  // A stack of open blocks: 'style' (declarations), 'font-face', 'keyframes', 'group' (rules).
  const stack = [];
  let buf = '', bufStart = 0, inString = null;
  const top = () => stack[stack.length - 1] || 'group';

  const declaration = (text, at) => {
    const colon = text.indexOf(':');
    if (colon < 0) return;
    const name = text.slice(0, colon).trim().toLowerCase();
    let value = text.slice(colon + 1).trim().replace(/\s*!important\s*$/i, '');
    if (!name || name.startsWith('--')) return;
    const where = at + text.indexOf(name);
    if (top() === 'font-face') {
      if (!FONT_FACE_DESCRIPTORS.has(name)) report(where, `@font-face does not take "${name}"`);
      return;
    }
    if (!SUPPORTED.has(name) && !NO_VISIBLE_EFFECT.has(name)) {
      const hint = PROPERTY_HINTS[name];
      report(where, `"${name}" is not supported by the Rendrix engine and is ignored${hint ? ': ' + hint : '.'}`);
      return;
    }
    for (const c of VALUE_CHECKS) {
      if (c.prop && !c.prop.test(name)) continue;
      if (c.re.test(value)) report(where, `${name}: ${c.msg}`);
    }
  };

  const prelude = (text, at) => {
    const t = text.trim();
    if (t.startsWith('@')) {
      const name = /^@([\w-]+)/.exec(t)?.[1]?.toLowerCase() || '';
      if (!SUPPORTED_AT_RULES.has(name)) report(at + text.indexOf('@'), `@${name} is not supported; its rules are ignored.`);
      if (name === 'font-face') return 'font-face';
      if (name === 'keyframes' || name === '-webkit-keyframes') return 'keyframes';
      return 'group';
    }
    if (top() === 'keyframes') return 'style';
    for (const m of t.matchAll(/::?([a-z-]+)/gi)) {
      const isElement = m[0].startsWith('::') || /^(before|after|first-line|first-letter)$/i.test(m[1]);
      if (isElement && !SUPPORTED_PSEUDO_ELEMENTS.has(m[1].toLowerCase())) {
        report(at + text.indexOf(m[0]), `the ::${m[1]} pseudo-element is not supported; this rule never matches.`);
      }
    }
    if (top() === 'style') report(at, 'nested style rules are not supported; write the full selector at the top level.');
    return 'style';
  };

  for (let i = 0; i < css.length; i++) {
    const c = css[i];
    if (inString) {
      if (c === '\\') { buf += c + (css[i + 1] || ''); i++; continue; }
      if (c === inString) inString = null;
      buf += c;
      continue;
    }
    if (c === '"' || c === "'") { inString = c; buf += c; continue; }
    if (c === '{') {
      stack.push(prelude(buf, bufStart));
      buf = ''; bufStart = i + 1;
    } else if (c === '}') {
      if (top() === 'style' || top() === 'font-face') declaration(buf, bufStart);
      stack.pop();
      buf = ''; bufStart = i + 1;
    } else if (c === ';') {
      if (top() === 'style' || top() === 'font-face') declaration(buf, bufStart);
      else if (buf.trim().startsWith('@')) prelude(buf, bufStart); // @import / @charset / @layer a, b;
      buf = ''; bufStart = i + 1;
    } else {
      if (!buf.trim()) bufStart = i;
      buf += c;
    }
  }
  return out;
}

/** Lint the <style> blocks and inline style="" attributes of an HTML document. */
export function lintHtml(html) {
  const out = [];
  for (const m of html.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/gi)) {
    const offset = lineOf(html, m.index + m[0].indexOf('>') + 1) - 1;
    out.push(...lintCss(m[1], offset));
  }
  for (const m of html.matchAll(/\sstyle\s*=\s*("([^"]*)"|'([^']*)')/gi)) {
    const body = m[2] ?? m[3] ?? '';
    const line = lineOf(html, m.index);
    for (const f of lintCss(`x{${body}}`)) out.push({ line, message: f.message });
  }
  return out;
}

export { SUPPORTED as supportedProperties };
