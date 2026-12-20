// Dependency-free icon material for the macOS .app and Linux desktop layouts. When a project
// has no icon we render the Rendrix logo, so every packaged app still gets a real .icns / PNG
// instead of a generic executable icon.

import path from 'node:path';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { deflateSync, crc32 } from './archive.mjs';
import { BuildError } from './build.mjs';

const PNG_SIG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const ICNS_PNG_TYPES = new Map([[16, 'icp4'], [32, 'icp5'], [64, 'icp6'], [128, 'ic07'], [256, 'ic08'], [512, 'ic09'], [1024, 'ic10']]);

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

/** Encode an RGBA byte buffer as a PNG (no external image libraries). */
export function encodePng(width, height, rgba) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0; // filter: none
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;  // bit depth
  ihdr[9] = 6;  // colour type: RGBA
  return Buffer.concat([
    PNG_SIG,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

// The Rendrix logo: a black rounded tile (64-unit grid, radius 12) with the white mark from
// website/assets/rendrix-icon.svg, fitted at x=8, y=14, 48x37 with the mark's own viewBox.
const LOGO_VIEWBOX = [480, 296, 545, 424];
const LOGO_PATH = 'M603 304H885C965 304 1020 358 1020 430C1020 500 962 552 877 562L1013 713H870L679 487H836C882 487 908 464 908 436C908 406 884 385 852 385H689L606 687H487Z';
const LOGO_RECT = { box: { x: 8, y: 14, w: 48, h: 37 }, radius: 12 };
const LOGO_MASTER_SIZE = 512;
let logoMaster = null;

/** Flatten an absolute M/H/L/C/Z path into closed polygons (curves become 12 segments). */
function flattenPath(d) {
  const tokens = d.match(/[MHLCZ]|-?\d*\.?\d+/g);
  const polys = [];
  let cur = null, x = 0, y = 0, cmd = null, i = 0;
  const num = () => Number(tokens[i++]);
  while (i < tokens.length) {
    if (/^[A-Za-z]$/.test(tokens[i])) cmd = tokens[i++];
    if (cmd === 'Z') { if (cur) polys.push(cur); cur = null; continue; }
    if (cmd === 'M') { x = num(); y = num(); cur = [[x, y]]; cmd = 'L'; }
    else if (cmd === 'L') { x = num(); y = num(); cur.push([x, y]); }
    else if (cmd === 'H') { x = num(); cur.push([x, y]); }
    else if (cmd === 'C') {
      const x1 = num(), y1 = num(), x2 = num(), y2 = num(), x3 = num(), y3 = num();
      for (let t = 1; t <= 12; t++) {
        const u = t / 12, v = 1 - u;
        cur.push([
          v * v * v * x + 3 * v * v * u * x1 + 3 * v * u * u * x2 + u * u * u * x3,
          v * v * v * y + 3 * v * v * u * y1 + 3 * v * u * u * y2 + u * u * u * y3,
        ]);
      }
      x = x3; y = y3;
    } else throw new Error(`unsupported path command in logo: ${cmd}`);
  }
  if (cur) polys.push(cur);
  return polys;
}

/** The mark, mapped into the 64-unit tile space, as a list of edges. */
function logoEdges() {
  const [vx, vy, vw, vh] = LOGO_VIEWBOX;
  const { box } = LOGO_RECT;
  const k = Math.min(box.w / vw, box.h / vh);
  const ox = box.x + (box.w - vw * k) / 2, oy = box.y + (box.h - vh * k) / 2;
  const edges = [];
  for (const poly of flattenPath(LOGO_PATH)) {
    const pts = poly.map(([px, py]) => [(px - vx) * k + ox, (py - vy) * k + oy]);
    for (let j = 0; j < pts.length; j++) {
      const [x1, y1] = pts[j], [x2, y2] = pts[(j + 1) % pts.length];
      edges.push([x1, y1, x2, y2]);
    }
  }
  return edges;
}

function insideMark(px, py, edges) {
  let winding = 0;
  for (const [x1, y1, x2, y2] of edges) {
    if (y1 <= py) {
      if (y2 > py && (x2 - x1) * (py - y1) - (px - x1) * (y2 - y1) > 0) winding++;
    } else if (y2 <= py && (x2 - x1) * (py - y1) - (px - x1) * (y2 - y1) < 0) winding--;
  }
  return winding !== 0;
}

function insideTile(x, y) {
  const r = LOGO_RECT.radius, s = 64;
  if (x < 0 || y < 0 || x > s || y > s) return false;
  const cx = Math.min(Math.max(x, r), s - r), cy = Math.min(Math.max(y, r), s - r);
  return (x - cx) ** 2 + (y - cy) ** 2 <= r * r;
}

/** High-resolution RGBA master of the logo, 2x2 supersampled, built once. */
function logoMasterPixels() {
  if (logoMaster) return logoMaster;
  const M = LOGO_MASTER_SIZE, edges = logoEdges(), out = Buffer.alloc(M * M * 4);
  for (let py = 0; py < M; py++) {
    for (let px = 0; px < M; px++) {
      let tile = 0, mark = 0;
      for (let sy = 0; sy < 2; sy++) {
        for (let sx = 0; sx < 2; sx++) {
          const X = (px + (sx + 0.5) / 2) * 64 / M, Y = (py + (sy + 0.5) / 2) * 64 / M;
          if (!insideTile(X, Y)) continue;
          tile++;
          if (insideMark(X, Y, edges)) mark++;
        }
      }
      const i = (py * M + px) * 4;
      const grey = tile ? Math.round(mark / tile * 255) : 0;
      out[i] = out[i + 1] = out[i + 2] = grey;
      out[i + 3] = Math.round(tile / 4 * 255);
    }
  }
  logoMaster = out;
  return out;
}

/** RGBA pixels of the Rendrix logo at `size` x `size`, box-filtered from the master. */
export function defaultIconPixels(size) {
  const M = LOGO_MASTER_SIZE, master = logoMasterPixels(), out = Buffer.alloc(size * size * 4);
  for (let y = 0; y < size; y++) {
    const y0 = Math.floor(y * M / size), y1 = Math.max(y0 + 1, Math.floor((y + 1) * M / size));
    for (let x = 0; x < size; x++) {
      const x0 = Math.floor(x * M / size), x1 = Math.max(x0 + 1, Math.floor((x + 1) * M / size));
      let sr = 0, sa = 0, n = 0;
      for (let my = y0; my < y1; my++) {
        for (let mx = x0; mx < x1; mx++) {
          const i = (my * M + mx) * 4, a = master[i + 3];
          sr += master[i] * a; sa += a; n++;
        }
      }
      const o = (y * size + x) * 4;
      out[o] = out[o + 1] = out[o + 2] = sa ? Math.round(sr / sa) : 0;
      out[o + 3] = Math.round(sa / n);
    }
  }
  return out;
}

export function defaultPng(size = 256) {
  return encodePng(size, size, defaultIconPixels(size));
}

function icnsChunk(type, data) {
  const header = Buffer.alloc(8);
  header.write(type, 0, 'ascii');
  header.writeUInt32BE(8 + data.length, 4);
  return Buffer.concat([header, data]);
}

/** A valid .icns containing PNG-encoded representations at the conventional sizes. */
export function defaultIcns(sizes = [16, 32, 64, 128, 256, 512]) {
  const chunks = sizes.map(size => {
    const type = ICNS_PNG_TYPES.get(size);
    if (!type) throw new Error(`unsupported icns icon size ${size}`);
    return icnsChunk(type, defaultPng(size));
  });
  const body = Buffer.concat(chunks);
  const header = Buffer.alloc(8);
  header.write('icns', 0, 'ascii');
  header.writeUInt32BE(8 + body.length, 4);
  return Buffer.concat([header, body]);
}

export function pngSize(bytes) {
  if (bytes.length < 24 || !bytes.subarray(0, 8).equals(PNG_SIG)) return null;
  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
}

/**
 * Find an icon passed via --icon or one of the conventional project filenames.
 * Returns `{ path, data, ext }`, or null when the generated default should be used.
 */
export async function resolveIcon(projectDir, iconOption) {
  let file = iconOption ? path.resolve(iconOption) : null;
  if (file && !existsSync(file)) throw new BuildError(`--icon '${iconOption}' does not exist`);
  if (!file) {
    for (const name of ['icon.icns', 'icon.png', 'app.icns', 'app.png']) {
      const candidate = path.join(projectDir, name);
      if (existsSync(candidate)) { file = candidate; break; }
    }
  }
  if (!file) return null;
  const ext = path.extname(file).toLowerCase();
  if (!['.png', '.icns'].includes(ext)) throw new BuildError(`--icon must be a .png or .icns file (got '${ext || file}')`);
  return { path: file, data: await readFile(file), ext };
}

/** Build an .icns from a user PNG, falling back to the generated default for non-square art. */
export function icnsFromIcon(icon, warn = () => {}) {
  if (!icon) return defaultIcns();
  if (icon.ext === '.icns') return icon.data;
  const size = pngSize(icon.data);
  const type = size && size.width === size.height ? ICNS_PNG_TYPES.get(size.width) : null;
  if (!type) {
    warn(`icon must be a square PNG at 16/32/64/128/256/512/1024 px for .icns output; using the generated icon instead`);
    return defaultIcns();
  }
  const header = Buffer.alloc(8);
  header.write('icns', 0, 'ascii');
  header.writeUInt32BE(16 + icon.data.length, 4);
  return Buffer.concat([header, icnsChunk(type, icon.data)]);
}

/** PNG bytes for the Linux hicolor icon (user art when square, otherwise generated). */
export function pngFromIcon(icon, warn = () => {}) {
  if (!icon) return defaultPng(256);
  if (icon.ext === '.png') {
    const size = pngSize(icon.data);
    if (size && size.width === size.height) return icon.data;
    warn('icon must be a square PNG for the Linux desktop entry; using the generated icon instead');
  } else {
    warn('.icns icons cannot be used for the Linux desktop entry; using the generated icon instead');
  }
  return defaultPng(256);
}
