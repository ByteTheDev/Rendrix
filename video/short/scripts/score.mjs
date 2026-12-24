// Original music bed + sound effects for the short. Fully synthesized, no samples.
// 16 bars fill the video exactly and tails wrap around, so the reel loops without a seam.
import fs from "node:fs";
const SR = 44100, TOTAL = 30.5, N = Math.round(TOTAL * SR), TAU = Math.PI * 2;
const beat = TOTAL / 64;
const music = new Float32Array(N), sfx = new Float32Array(N);
let seed = 7;
const noise = () => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2147483648) - 1;
const hz = (m) => 440 * 2 ** ((m - 69) / 12);
const put = (out, at, dur, fn) => {
  const s = Math.round(at * SR);
  for (let k = 0; k < dur * SR; k++) out[(s + k) % N] += fn(k / SR);
};
const lp = () => { let y = 0; return (x, f) => (y += (1 - Math.exp((-TAU * f) / SR)) * (x - y)); };

// ---- instruments
const marimba = (t, m, g) => put(music, t, 0.5, (x) => (Math.sin(TAU * hz(m) * x) * Math.exp(-x * 9) + Math.sin(TAU * hz(m) * 4 * x) * Math.exp(-x * 30) * 0.35) * g);
const strum = (t, notes, g) => notes.forEach((m, i) => { let p = 0; const f = lp(); put(music, t + i * 0.012, 0.28, (x) => { p = (p + hz(m) / SR) % 1; return f(p * 2 - 1, 700 + 3200 * Math.exp(-x * 20)) * Math.exp(-x * 13) * Math.min(1, x * 500) * g; }); });
const bass = (t, m, d) => put(music, t, d, (x) => Math.tanh(Math.sin(TAU * hz(m) * x) * 1.6) * Math.min(1, x * 200) * Math.min(1, (d - x) * 60) * 0.2);
const kick = (t, g = 0.5) => { let p = 0; put(music, t, 0.3, (x) => { p += (TAU * (48 + 120 * Math.exp(-x * 35))) / SR; return Math.sin(p) * Math.exp(-x * 12) * g; }); };
const clap = (t, g = 0.2) => { const a = lp(), b = lp(); put(music, t, 0.18, (x) => { const n = noise(); return (a(n, 5200) - b(n, 900)) * Math.exp(-x * 26) * g; }); };
const shaker = (t, g = 0.035) => { const a = lp(); put(music, t, 0.05, (x) => { const n = noise(); return (n - a(n, 6000)) * Math.exp(-x * 70) * g; }); };

// C  Am  F  G, one bar each. The full beat drops when Rendrix appears.
const chords = [[36, [60, 64, 67]], [33, [57, 60, 64]], [41, [60, 65, 69]], [43, [59, 62, 67]]];
const riff = [12, null, 7, 12, null, 16, 12, 7];
const drop = 13.24;
for (let bar = 0; bar < 16; bar++) {
  const [root, ch] = chords[bar % 4], t = bar * beat * 4;
  const full = t > drop - beat * 2 && bar < 15;
  for (let k = 0; k < 4; k++) {
    strum(t + (k + 0.5) * beat, ch, 0.055);
    if (full || k % 2 === 0) kick(t + k * beat, full ? 0.5 : 0.36);
    if (k % 2) clap(t + k * beat, full ? 0.24 : 0.14);
    for (let j = 0; j < 2; j++) shaker(t + (k + j / 2 + 0.25) * beat, full ? 0.05 : 0.03);
  }
  bass(t, root, beat * 0.9); bass(t + beat * 1.5, root, beat * 0.45); bass(t + beat * 2, root + 7, beat * 0.8); bass(t + beat * 3, root, beat * 0.8);
  riff.forEach((n, i) => { if (n !== null) marimba(t + (i * beat) / 2, ch[0] + n, full ? 0.1 : 0.07); });
}
// small hole in the music right before the name lands
for (let i = Math.round(12.45 * SR); i < 13.24 * SR; i++) music[i] *= 0.12;

// ---- sound effects, placed on the animation beats
const pop = (t, f = 500, g = 0.4) => { let p = 0; put(sfx, t, 0.12, (x) => { p += (TAU * (f + f * 2.4 * Math.min(1, x * 14))) / SR; return Math.sin(p) * Math.exp(-x * 32) * g; }); };
const whoosh = (t, d = 0.35, g = 0.28) => { const a = lp(), b = lp(); put(sfx, t, d, (x) => { const q = x / d, n = noise(); return (a(n, 500 + 5000 * Math.sin(Math.PI * q)) - b(n, 300)) * Math.sin(Math.PI * q) ** 2 * g; }); };
const thud = (t, g = 0.8) => { let p = 0; const a = lp(); put(sfx, t, 0.6, (x) => { p += (TAU * (38 + 110 * Math.exp(-x * 18))) / SR; return (Math.tanh(Math.sin(p) * 1.8) * Math.exp(-x * 7) + a(noise(), 1400) * Math.exp(-x * 16) * 0.8) * g; }); };
const boing = (t, g = 0.3) => { let p = 0; put(sfx, t, 0.55, (x) => { p += (TAU * (210 + 130 * Math.sin(x * 48) * Math.exp(-x * 5) + x * 260)) / SR; return Math.sin(p) * Math.exp(-x * 5.5) * g; }); };
const ding = (t, m = 84, g = 0.2) => [0, 7, 12].forEach((o, i) => put(sfx, t + i * 0.05, 0.7, (x) => Math.sin(TAU * hz(m + o) * x) * Math.exp(-x * 7) * g));
const scribble = (t, d, g = 0.12) => { const a = lp(), b = lp(); put(sfx, t, d, (x) => { const n = noise(); return (a(n, 5200) - b(n, 2000)) * Math.abs(Math.sin(x * 34)) * g; }); };
pop(2.44, 420); boing(2.88); whoosh(4.0, 0.3); thud(4.3, 0.6); boing(4.36, 0.2);
whoosh(5.3); [7.2, 7.5, 7.9].forEach((t, i) => pop(t, 480 + i * 130));
whoosh(8.25); thud(9.87, 1); pop(11.2, 700); ding(11.9, 79, 0.1);
whoosh(12.45, 0.8, 0.4); thud(13.24, 1); ding(13.3, 84, 0.16);
whoosh(14.1, 0.25); scribble(14.35, 1.05); [15.9, 16.05, 16.2].forEach((t, i) => pop(t, 700 + i * 120, 0.2));
whoosh(16.7, 0.55); whoosh(17.2, 0.55); whoosh(17.75, 0.55); ding(18.3, 84, 0.22);
boing(19.05, 0.34); whoosh(19.2, 0.7, 0.35); ding(20.1, 88, 0.1);
whoosh(20.4, 0.3); [22.2, 22.8, 23.4, 24.15].forEach((t, i) => { whoosh(t - 0.05, 0.22, 0.2); pop(t + 0.06, 520 + i * 110, 0.34); });
whoosh(25.15, 0.3); [25.8, 26.15, 26.5].forEach((t, i) => pop(t, 520 + i * 130, 0.3)); ding(26.95, 86, 0.14); scribble(27.05, 0.8, 0.06);
whoosh(28.1, 0.3); pop(29.9, 300, 0.3);

const wav = (name, x) => {
  const pcm = Buffer.alloc(N * 2);
  for (let i = 0; i < N; i++) pcm.writeInt16LE(Math.round(Math.tanh(x[i]) * 32000), i * 2);
  const h = Buffer.alloc(44);
  h.write("RIFF", 0); h.writeUInt32LE(36 + pcm.length, 4); h.write("WAVEfmt ", 8); h.writeUInt32LE(16, 16); h.writeUInt16LE(1, 20); h.writeUInt16LE(1, 22);
  h.writeUInt32LE(SR, 24); h.writeUInt32LE(SR * 2, 28); h.writeUInt16LE(2, 32); h.writeUInt16LE(16, 34); h.write("data", 36); h.writeUInt32LE(pcm.length, 40);
  fs.writeFileSync(new URL(`../public/audio/${name}.wav`, import.meta.url), Buffer.concat([h, pcm]));
};
wav("music", music); wav("sfx", sfx);
