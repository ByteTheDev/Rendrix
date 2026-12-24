import React, { useEffect, useState } from "react";
import { AbsoluteFill, Audio, Easing, Img, continueRender, delayRender, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import words from "./words.json";
import { Appy, Backpack, Browser, Burst, C, Drawing, FONT, G, Ground, Mark, Museum, Phone, Robot, TOTAL, Txt, pop, ramp, shake } from "./kit";

const lin = (x: number) => x;
const shot = (n: string) => staticFile(`shots/${n}.png`);
/** Screenshot inside the SVG. <Img> makes Remotion wait for the file, which a plain SVG <image> does not. */
const Shot: React.FC<{ n: string; w: number; h: number; pos?: string }> = ({ n, w, h, pos = "center" }) => (
  <foreignObject x={-w / 2} y={-h / 2} width={w} height={h}><Img src={shot(n)} style={{ display: "block", width: w, height: h, objectFit: "cover", objectPosition: pos }} /></foreignObject>
);

/** t runs from negative (end of the reel) through zero (start), which is what makes the loop seamless. */
const Sneak: React.FC<{ t: number }> = ({ t }) => {
  const walk = t * 9;
  const zoom = ramp(t, 0, 2.4, 1, 1.12, lin);
  return (
    <>
      <Burst t={t} a="#ffd23f" b="#ffdd66" />
      <G x={540} y={1130} s={zoom}><G x={-540} y={-1130}>
        <Ground y={1130} fill="#ff9f43" />
        {Array.from({ length: 6 }, (_, i) => <rect key={i} x={((((i * 300 - t * 260) % 1800) + 1800) % 1800) - 300} y={1180} width={130} height={16} rx={8} fill={C.ink} opacity={0.25} />)}
        <G x={345} y={1075 - Math.abs(Math.sin(walk)) * 16} r={-7 + Math.sin(walk) * 3} s={1.35} sy={1 + Math.sin(walk * 2) * 0.02}><Backpack /></G>
        <G x={705} y={1125} s={1.12} r={7}><Appy t={t + 3} walk={walk} look={Math.sin(t * 5) > 0 ? 1 : -1} mood="worried" sweat /></G>
      </G></G>
    </>
  );
};

const Reveal: React.FC<{ t: number }> = ({ t }) => {
  const open = pop(t, 2.95, 0.4), out = pop(t, 4.2, 0.5);
  const wob = t < 4.2 ? Math.sin(t * 40) * ramp(t, 3.3, 4.2, 0, 7) : 0;
  return (
    <G x={shake(t, 4.3)} y={shake(t + 0.02, 4.3)}>
      <Burst t={t} a="#7b5cff" b="#8f74ff" speed={t > 4.2 ? 40 : 6} />
      <Ground y={1180} fill="#4b32b8" />
      <G x={540} y={1190} s={1.5 * ramp(t, 2.4, 2.8, 0.7, 1)} r={wob}>
        <Backpack open={Math.min(1, open)} />
        {t > 3 && t < 4.2 && [-1, 1].map((k) => <circle key={k} cx={k * 44} cy={-425} r={24} fill={C.yellow} />)}
      </G>
      {out > 0 && <G x={540} y={1000 - out * 430} s={0.25 + out * 0.95} r={Math.sin(t * 6) * 4}><Browser t={t} look={Math.sin(t * 5)} /></G>}
    </G>
  );
};

const Parade: React.FC<{ t: number }> = ({ t }) => {
  const l = t - 5.4, walk = t * 10;
  const btn = [7.2, 7.5, 7.9];
  return (
    <>
      <Burst t={t} a="#ff8fc7" b="#ffa5d2" />
      <Ground y={1180} fill="#e85fa3" />
      <>
        {[C.sky, C.yellow, C.green].map((c, i) => (
          <G key={c} x={540 + (l - 1.9) * 190 + (1 - i) * 345} y={1172} s={0.86}>
            <G y={-455 - Math.abs(Math.sin(walk + i)) * 22} r={Math.sin(walk + i) * 5} s={0.62}><Browser t={t + i} look={1} /></G>
            <Appy t={t + i} walk={walk + i} look={1} mood="worried" color={c} sweat />
          </G>
        ))}
      </>
      {["OK", "YES", "BYE"].map((b, i) => (
        <G key={b} x={230 + i * 310} y={450 + Math.sin(t * 6 + i) * 10} s={pop(t, btn[i])}>
          <rect x={-130} y={-56} width={260} height={124} rx={40} fill={C.ink} /><rect x={-130} y={-70} width={260} height={124} rx={40} fill={[C.green, C.sky, C.coral][i]} stroke={C.ink} strokeWidth={10} />
          <Txt y={18} size={70} fill={C.white} outline={12}>{b}</Txt>
        </G>
      ))}
    </>
  );
};

const MuseumScene: React.FC<{ t: number }> = ({ t }) => {
  const fall = ramp(t, 9.45, 9.87, 0, 1, Easing.in(Easing.quad));
  const land = t > 9.87 ? Math.exp(-(t - 9.87) * 8) * Math.cos((t - 9.87) * 26) * 0.16 : 0;
  const card = pop(t, 11.15);
  return (
    <G x={shake(t, 9.87, 34)} y={shake(t + 0.03, 9.87, 34)}>
      <Burst t={t} a="#6fd3ff" b="#8bdcff" />
      <Ground y={1190} fill="#4fc26a" />
      {fall > 0 && <G x={430} y={-150 + fall * 1190} s={1.05} sx={1 + land} sy={1 - land}><Museum /></G>}
      <rect x={20} y={1040} width={820} height={44} rx={12} fill={C.brown} stroke={C.ink} strokeWidth={10} />
      {[120, 330, 540, 740].map((x) => <g key={x} transform={`translate(${x} 1130) rotate(${t * 200})`}><circle r={52} fill={C.ink} /><circle r={22} fill={C.yellow} /><path d="M-22 0H22" stroke={C.ink} strokeWidth={8} /></g>)}
      <G x={905} y={1185} s={0.95}><Appy t={t} look={card > 0.5 ? 0.6 : -1} mood={t > 9.6 ? "wow" : "happy"} color={C.yellow} armsUp={card > 0.2} /></G>
      {card > 0 && <G x={800} y={690} s={card * 1.5} r={-8 + Math.sin(t * 8) * 5}><Drawing /></G>}
    </G>
  );
};

const Logo: React.FC<{ t: number }> = ({ t }) => {
  const hit = t >= 13.24, s = ramp(t, 13.12, 13.24, 5, 1, Easing.in(Easing.quad)) + (hit ? Math.exp(-(t - 13.24) * 9) * Math.sin((t - 13.24) * 30) * 0.12 : 0);
  return (
    <G x={shake(t, 13.24, 40)} y={shake(t + 0.03, 13.24, 40)}>
      {hit ? <Burst t={t} a="#2ed47a" b="#4fe092" speed={24} /> : <rect width={1080} height={1920} fill={C.ink} />}
      {!hit && Array.from({ length: 28 }, (_, i) => {
        const a = (i / 28) * Math.PI * 2, r = 1300 - ((t * 1600 + i * 137) % 1100);
        return <path key={i} d={`M${540 + Math.cos(a) * r} ${760 + Math.sin(a) * r}L${540 + Math.cos(a) * (r + 170)} ${760 + Math.sin(a) * (r + 170)}`} stroke={C.yellow} strokeWidth={9} strokeLinecap="round" />;
      })}
      {t >= 13.12 && <G x={540} y={670} s={s}><rect x={-260} y={-230} width={520} height={460} rx={110} fill={C.ink} /><Mark w={350} /></G>}
      {hit && Array.from({ length: 26 }, (_, i) => {
        const l = t - 13.24, a = i * 2.4, v = 500 + ((i * 97) % 500);
        return <rect key={i} x={-16} y={-10} width={32} height={20} rx={4} fill={[C.yellow, C.coral, C.sky, C.pink, C.white][i % 5]} transform={`translate(${540 + Math.cos(a) * v * l * 1.3} ${670 + Math.sin(a) * v * l * 1.3 + l * l * 700}) rotate(${l * 500 + i * 40})`} />;
      })}
      <G x={540} y={1090} s={pop(t, 13.3)}><Txt size={210} fill={C.white} outline={34}>RENDRIX</Txt></G>
    </G>
  );
};

const NOTE = ["1. A smiley face", "2. A big HELLO", "3. A green button"];
const PW = 430, PH = 760;
const Paint: React.FC<{ t: number }> = ({ t }) => {
  const read = t >= 15.45, paint = t >= 16.6;
  const p = ramp(t, 16.75, 18.35, 0, 1, lin);
  const row = p * 3, sweep = Math.floor(row) % 2 ? 1 - (row % 1) : row % 1;
  const full = ramp(t, 18.3, 18.75);
  const px = 745, py = 650;
  const bx = px - PW / 2 + sweep * PW, by = py - PH / 2 + ((row + 0.35) / 3) * PH;
  const rx = paint ? 255 : ramp(t, 15.45, 15.8, -250, 285), ry = 1165;
  const done = p >= 1;
  return (
    <>
      <Burst t={t} a="#fff0c2" b="#ffe9a8" />
      <Ground y={1165} fill="#ffb84d" />
      {!paint && (
        <G x={ramp(t, 15.45, 15.85, 540, 715)} y={ramp(t, 14.15, 14.45, -500, 620)} s={ramp(t, 15.45, 15.85, 1.12, 0.92)} r={ramp(t, 15.45, 15.85, -3, 4)}>
          <rect x={-330} y={-330} width={660} height={660} rx={24} fill={C.white} stroke={C.ink} strokeWidth={12} />
          {[-110, 40, 190].map((y) => <path key={y} d={`M-280 ${y + 26}H280`} stroke="#bfe6ff" strokeWidth={6} />)}
          <Txt y={-220} size={72} fill={C.coral}>MAKE THIS:</Txt>
          {NOTE.map((n, i) => {
            const shown = Math.round(ramp(t, 14.35 + i * 0.36, 14.7 + i * 0.36, 0, n.length, lin));
            const on = read && t >= 15.88 + i * 0.16;
            return <g key={n}>{on && <rect x={-296} y={-168 + i * 150} width={592} height={78} rx={16} fill={C.yellow} />}<Txt x={-280} y={-108 + i * 150} size={66} anchor="start">{n.slice(0, shown)}</Txt></g>;
          })}
        </G>
      )}
      {paint && (
        <G x={px} y={py} s={1 + full * 0.1} r={done ? Math.sin(t * 8) * 1.5 : 0}><Phone w={PW} h={PH}>
          <defs>
            <clipPath id="painted">{[0, 1, 2].map((i) => {
              const q = Math.max(0, Math.min(1, row - i));
              return <rect key={i} x={i % 2 ? PW / 2 - q * PW : -PW / 2} y={-PH / 2 + (i * PH) / 3} width={q * PW} height={PH / 3 + 1} />;
            })}</clipPath>
            <clipPath id="screen"><rect x={-PW / 2} y={-PH / 2} width={PW} height={PH} rx={30} /></clipPath>
          </defs>
          <rect x={-PW / 2} y={-PH / 2} width={PW} height={PH} rx={30} fill="#4a4060" />
          <g clipPath="url(#screen)"><g clipPath="url(#painted)"><Shot n="hello" w={PW} h={PH} /></g></g>
        </Phone></G>
      )}
      {read && <G x={rx} y={ry} s={0.95}><Robot t={t} look={paint ? 0.9 : 0.6 + Math.sin(t * 22) * 0.4} paint={[C.yellow, C.coral, C.green][Math.min(2, Math.floor(row))]}
        arm={paint && !done ? [(bx - rx) / 0.95 - 50, (by - ry) / 0.95 + 100] : [205, -250]} /></G>}
      {done && [0, 1, 2, 3, 4].map((i) => <G key={i} x={[470, 1010, 1000, 480, 760][i]} y={[260, 330, 1010, 520, 150][i]} s={pop(t, 18.35 + i * 0.06) * 0.9} r={t * 60}><path d="M0 -50L13 -13L50 0L13 13L0 50L-13 13L-50 0L-13 -13Z" fill={C.yellow} stroke={C.ink} strokeWidth={8} strokeLinejoin="round" /></G>)}
    </>
  );
};

const Free: React.FC<{ t: number }> = ({ t }) => {
  const k = Math.max(0, t - 19.2), jump = Math.max(0, Math.sin(Math.max(0, t - 19.45) * 5.5)) * 190;
  return (
    <>
      <Burst t={t} a="#6fd3ff" b="#8bdcff" speed={18} />
      <Ground y={1165} fill="#4fc26a" />
      <G x={330 - k * 900} y={1130 - k * 1500 + k * k * 900} r={-k * 420} s={1.25}><Backpack /></G>
      <G x={ramp(t, 19.2, 19.6, 700, 560)} y={1160 - jump} s={1.45} r={Math.sin(t * 9) * 4}><Appy t={t} mood={t < 19.15 ? "worried" : "happy"} look={t < 19.15 ? -1 : 0} armsUp={t > 19.15} /></G>
    </>
  );
};

const APPS = [
  { n: "notes", pos: "100% 50%", at: 22.2, c: "#ffd23f", d: "#ffdd66" },
  { n: "music", pos: "22% 50%", at: 22.8, c: "#ff5d5d", d: "#ff7575" },
  { n: "chat", pos: "62% 50%", at: 23.4, c: "#6fd3ff", d: "#8bdcff" },
  { n: "cube", pos: "50% 50%", at: 24.1, c: "#7b5cff", d: "#8f74ff" },
];
const Win: React.FC<{ n: string; w: number; h: number; pos?: string }> = ({ n, w, h, pos }) => (
  <g><rect x={-w / 2 - 14} y={-h / 2 - 64} width={w + 28} height={h + 78} rx={28} fill={C.ink} />
    {[C.coral, C.yellow, C.green].map((c, i) => <circle key={c} cx={-w / 2 + 24 + i * 38} cy={-h / 2 - 30} r={11} fill={c} />)}
    <Shot n={n} w={w} h={h} pos={pos} /></g>
);
const Apps: React.FC<{ t: number }> = ({ t }) => {
  const i = APPS.filter((a) => t >= a.at).length - 1;
  if (i < 0) return (
    <>
      <Burst t={t} a="#2ed47a" b="#4fe092" />
      {APPS.map((a, k) => <G key={a.n} x={[330, 750, 330, 750][k]} y={[430, 520, 850, 940][k]} s={pop(t, 20.5 + k * 0.16) * 0.52} r={[-7, 5, 4, -5][k] + Math.sin(t * 4 + k) * 2}><Win n={a.n === "cube" ? "cube/0008" : a.n} w={820} h={547} /></G>)}
    </>
  );
  const a = APPS[i], s = pop(t, a.at, 0.32);
  return (
    <>
      <Burst t={t} a={a.c} b={a.d} speed={14} />
      <G x={540} y={730 + Math.sin(t * 5) * 8} s={0.6 + s * 0.4} r={(1 - s) * 14 + (i % 2 ? 2 : -2)}>
        {a.n === "cube"
          ? <Win n={`cube/${String(Math.max(0, Math.floor((t - a.at) * 30)) % 36).padStart(4, "0")}`} w={940} h={900} />
          : <Win n={a.n} w={940} h={900} pos={a.pos} />}
      </G>
    </>
  );
};

const IDEAS: [string, number, number, string, number][] = [["A GAME?", 270, 330, C.coral, 25.8], ["A PET?", 800, 400, C.sky, 26.15], ["A ROBOT?", 330, 560, C.yellow, 26.5]];
const Ask: React.FC<{ t: number }> = ({ t }) => {
  const box = pop(t, 27.0), msg = "Build a...";
  return (
    <>
      <Burst t={t} a="#ff8fc7" b="#ffa5d2" />
      <Ground y={1165} fill="#e85fa3" />
      <G x={300} y={1160} s={0.95}><Robot t={t} look={0.4} /></G>
      <G x={790} y={1160} s={1.1}><Appy t={t + 1} armsUp walk={0} /></G>
      {box < 0.1 && IDEAS.map(([s, x, y, c, at], i) => (
        <G key={s} x={x} y={y + Math.sin(t * 5 + i) * 10} s={pop(t, at)} r={i % 2 ? 5 : -5}>
          <rect x={-215} y={-80} width={430} height={150} rx={70} fill={c} stroke={C.ink} strokeWidth={12} /><Txt y={26} size={84} fill={C.white} outline={14}>{s}</Txt>
        </G>
      ))}
      {box > 0 && <G x={540} y={420} s={box}>
        <path d="M-420 -130H420Q460 -130 460 -90V90Q460 130 420 130H-250L-340 220L-330 130H-420Q-460 130 -460 90V-90Q-460 -130 -420 -130Z" fill={C.white} stroke={C.ink} strokeWidth={12} strokeLinejoin="round" />
        <circle cx={-350} r={58} fill={C.purple} stroke={C.ink} strokeWidth={9} /><Txt x={-350} y={24} size={70} fill={C.white}>?</Txt>
        <Txt x={-260} y={32} size={100} anchor="start">{msg.slice(0, Math.round(ramp(t, 27.1, 27.8, 0, msg.length, lin))) + (Math.floor(t * 5) % 2 ? "|" : "")}</Txt>
      </G>}
    </>
  );
};

const SCENES: [number, React.FC<{ t: number }>][] = [[0, Sneak], [2.4, Reveal], [5.4, Parade], [8.35, MuseumScene], [12.4, Logo], [14.15, Paint], [18.92, Free], [20.44, Apps], [25.24, Ask], [28.2, ({ t }) => <Sneak t={t - TOTAL} />]];

// ---- captions: short groups, broken at punctuation, spoken word highlighted
type W = [string, number, number];
const groups: W[][] = [];
for (const w of words as W[]) {
  const g = groups[groups.length - 1], last = g?.[g.length - 1][0];
  const len = g ? g.map((x) => x[0]).join(" ").length + w[0].length + 1 : 0;
  if (!g || /[.!?,]$/.test(last!) || last === "something" || g.length >= 3 || len > 14) groups.push([w]); else g.push(w);
}
const Captions: React.FC<{ t: number }> = ({ t }) => {
  const i = groups.findIndex((g, k) => t < (groups[k + 1]?.[0][1] ?? TOTAL) && (k === 0 || t >= g[0][1]));
  if (i < 0) return null;
  const g = groups[i], s = i === 0 ? 1 : 0.8 + 0.2 * pop(t, g[0][1], 0.22);
  return (
    <div style={{ position: "absolute", left: 60, right: 60, top: 1265, display: "flex", justifyContent: "center", gap: "0 30px", flexWrap: "wrap", transform: `scale(${s})`, fontFamily: FONT, fontSize: 122, lineHeight: 1.05 }}>
      {g.map(([w, a], k) => {
        const on = t >= a && t < (g[k + 1]?.[1] ?? 99);
        return <span key={k} style={{ color: on ? C.yellow : C.white, WebkitTextStroke: `26px ${C.ink}`, paintOrder: "stroke fill", transform: on ? "translateY(-6px) scale(1.05)" : undefined }}>{w.toUpperCase()}</span>;
      })}
    </div>
  );
};

export const Short: React.FC = () => {
  const [wait] = useState(() => delayRender("font"));
  useEffect(() => {
    new FontFace("Lilita", `url(${staticFile("fonts/lilita-one-latin-400-normal.woff2")})`).load().then((f) => { (document.fonts as unknown as Set<FontFace>).add(f); continueRender(wait); });
  }, [wait]);
  const t = useCurrentFrame() / useVideoConfig().fps;
  const [start, Scene] = [...SCENES].reverse().find(([s]) => t >= s)!;
  // quick punch-in on each cut, except the opening frame (it has to match the end of the loop)
  const punch = start === 0 ? 1 : 1 + 0.09 * (1 - ramp(t, start, start + 0.35));
  return (
    <AbsoluteFill style={{ background: C.ink, overflow: "hidden" }}>
      <AbsoluteFill style={{ transform: `scale(${punch})` }}><svg width={1080} height={1920} viewBox="0 0 1080 1920"><Scene t={t} /></svg></AbsoluteFill>
      <Captions t={t} />
      <Audio src={staticFile("audio/mix.wav")} />
    </AbsoluteFill>
  );
};
