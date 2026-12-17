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
  'text-wrap': 'balance/pretty wrapping is not available; text wraps normally. Shorten the line or set a max-width in ch/px.',
  'text-wrap-style': 'not available; text wraps normally.',
  'font-variant-numeric': 'use a font whose digits are already tabular, e.g. font-family: var(--font-mono).',
  'font-feature-settings': 'OpenType features are not applied; pick a font cut that has the glyphs you want.',
  'font-variant': 'not available.',
  'font-display': 'only meaningful inside @font-face, where it is accepted and ignored.',
  appearance: 'form controls already draw from their own CSS; remove it.',
  '-webkit-appearance': 'form controls already draw from their own CSS; remove it.',
  '-moz-appearance': 'form controls already draw from their own CSS; remove it.',
  'border-collapse': 'tables use separate borders; draw row rules with border-bottom on cells.',
  'border-spacing': 'use padding on cells instead.',
  'outline-style': 'use the outline shorthand: outline: 2px solid <color>.',
  'text-decoration-color': 'underlines use currentColor; wrap the text in a span with that color.',
  'text-decoration-thickness': 'not available.',
  'text-underline-offset': 'not available; draw the line with border-bottom and padding-bottom instead.',
  'accent-color': 'style the control yourself (see .check / .switch in rendrix/ui).',
  'scroll-behavior': 'not available; scrolling is immediate.',
  'mix-blend-mode': 'blend modes are not available; use opacity or a color-mix() colour.',
  'background-blend-mode': 'blend modes are not available; pre-mix the colours with color-mix().',
  isolation: 'not needed: there are no blend modes.',
  'background-clip': 'gradient text (background-clip: text) is not available; use a solid color.',
  '-webkit-background-clip': 'gradient text is not available; use a solid color.',
  '-webkit-text-fill-color': 'use color.',
  'text-stroke': 'not available.',
  '-webkit-text-stroke': 'not available.',
  'will-change': 'not needed; remove it.',
  'contain': 'not needed; remove it.',
  'content-visibility': 'not needed; remove it.',
  resize: 'textareas do not resize by dragging.',
  'hyphens': 'not available.',
  'overflow-wrap': 'use word-break: break-word.',
  'word-wrap': 'use word-break: break-word.',
  'vertical-align': 'align inline content with flexbox (align-items) instead.',
  'list-style-position': 'not available.',
  'transition-behavior': 'not available.',
  'background-attachment': 'backgrounds scroll with their box.',
  'border-image': 'not available; use a gradient background with padding as the "border".',
  'scrollbar-width': 'scrollbars are drawn by the engine; not configurable.',
  'scrollbar-color': 'scrollbars are drawn by the engine; not configurable.',
};

const FONT_FACE_DESCRIPTORS = new Set(['font-family', 'src', 'font-weight', 'font-style', 'font-display', 'unicode-range', 'font-stretch', 'ascent-override', 'descent-override', 'line-gap-override', 'size-adjust']);
// Properties that change nothing a person could see in a Rendrix window (rendering hints,
// browser chrome, print). Ignored silently so the lint only flags declarations that matter.
const NO_VISIBLE_EFFECT = new Set([
  '-webkit-font-smoothing', '-moz-osx-font-smoothing', 'font-smooth', 'text-rendering', 'color-scheme',
  'will-change', 'contain', 'speak', 'print-color-adjust', '-webkit-print-color-adjust',
  '-webkit-tap-highlight-color', 'overscroll-behavior', '-webkit-text-size-adjust',
  'text-size-adjust', 'forced-color-adjust', 'page-break-inside', 'break-inside',
]);
const SUPPORTED_AT_RULES = new Set(['media', 'supports', 'layer', 'container', 'keyframes', '-webkit-keyframes', 'font-face', 'import', 'charset']);
const SUPPORTED_PSEUDO_ELEMENTS = new Set(['before', 'after', 'placeholder', 'selection']);

/** Value-level gaps: a regex over the declaration value, with the advice. */
const VALUE_CHECKS = [
  { prop: /^(-webkit-)?filter$/, re: /\bdrop-shadow\(/, msg: 'drop-shadow() is not available; use box-shadow on the element.' },
  { re: /\battr\(/, msg: 'attr() is not available outside content; set the value from script.' },
  { re: /\b(-webkit-)?image-set\(/, msg: 'image-set() is not available; use url().' },
  { re: /\bcross-fade\(/, msg: 'cross-fade() is not available.' },
  { re: /\b(light-dark)\(/, msg: 'light-dark() is not available; use @media (prefers-color-scheme: dark).' },
  { re: /\bfit-content\(/, msg: 'the fit-content() function is not available; use the fit-content keyword.' },
  { re: /\b(sin|cos|tan|round|mod|rem|abs|sign|pow|sqrt|hypot|exp|log)\(/, msg: 'CSS math functions other than calc(), min(), max() and clamp() are not available.' },
];

/** min()/max()/clamp() resolve at style time, so arguments must share one kind of length. */
function mixedMinMax(value) {
  const out = [];
  const re = /\b(min|max|clamp)\(/g;
  let m;
  while ((m = re.exec(value))) {
    let depth = 0, i = m.index + m[0].length - 1, end = -1;
    for (; i < value.length; i++) {
      if (value[i] === '(') depth++;
      else if (value[i] === ')' && --depth === 0) { end = i; break; }
    }
    const inner = end > 0 ? value.slice(m.index + m[0].length, end) : '';
    const hasPct = /\d%/.test(inner);
    const hasAbs = /\d(px|r?em|vw|vh|vmin|vmax|svh|dvh|lvh|ch|ex|pt|cm|mm|in|cq[iwhb])\b/.test(inner);
    if (hasPct && hasAbs) out.push(m[0].slice(0, -1));
  }
  return out;
}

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
    for (const fn of mixedMinMax(value)) {
      report(where, `${name}: ${fn}() mixes percentages with absolute lengths, which the engine cannot resolve, so the declaration is dropped. Use one kind of unit, or calc().`);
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
