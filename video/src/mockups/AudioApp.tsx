import React from "react";
import { interpolate } from "remotion";
import { theme, MOCK_FPS as FPS } from "../theme";
import { Icon, Label, MockProps, WindowFrame, ui } from "./ui";

const SR = 44100;
const START_F = 10;
const SEEK_F = 72;
const SEEK_TO = 38;
const DURATION = 64;

const hash = (n: number) => {
  const s = Math.sin(n * 127.1 + 311.7) * 43758.5453;
  return s - Math.floor(s);
};
const BARS = Array.from({ length: 120 }, (_, i) => {
  const env = 0.35 + 0.65 * Math.abs(Math.sin(i * 0.09 + 0.5)) * (0.6 + 0.4 * Math.sin(i * 0.031));
  return Math.max(0.08, Math.min(1, env * (0.55 + 0.45 * hash(i))));
});

const TRACKS = [
  { name: "rendrix-score.wav", fmt: "WAV", len: "1:04" },
  { name: "harbor-ambience.ogg", fmt: "OGG", len: "3:12" },
  { name: "stems-bass.flac", fmt: "FLAC", len: "2:41" },
  { name: "radio-edit.mp3", fmt: "MP3", len: "3:47" },
  { name: "voiceover.m4a", fmt: "AAC", len: "0:48" },
];
const FORMATS = ["WAV", "FLAC", "OGG VORBIS", "MP3", "AAC IN MP4"];

/** media time at a local frame: plays from 0, then a seek to SEEK_TO */
const mediaTime = (f: number) => {
  if (f < START_F) return 0;
  if (f < SEEK_F) return (f - START_F) / FPS;
  return SEEK_TO + (f - SEEK_F) / FPS;
};

type Ev = { f: number; name: string; t: number };
const EVENTS: Ev[] = (() => {
  const out: Ev[] = [
    { f: START_F - 2, name: "loadedmetadata", t: 0 },
    { f: START_F, name: "play", t: 0 },
  ];
  for (let f = START_F + 7.5; f < 170; f += 7.5) {
    if (f > SEEK_F - 0.1 && f < SEEK_F + 7) continue;
    out.push({ f: Math.round(f), name: "timeupdate", t: mediaTime(Math.round(f)) });
  }
  out.push({ f: SEEK_F, name: "seeking", t: SEEK_TO });
  out.push({ f: SEEK_F + 2, name: "seeked", t: SEEK_TO });
  return out.sort((a, b) => a.f - b.f);
})();

const fmtClock = (t: number) => {
  const m = Math.floor(t / 60);
  const s = t - m * 60;
  return `${m}:${s.toFixed(2).padStart(5, "0")}`;
};

const Panel: React.FC<{ children: React.ReactNode; style?: React.CSSProperties }> = ({ children, style }) => (
  <div style={{ borderRadius: 14, background: ui.panel, border: `1px solid ${ui.line2}`, padding: "16px 18px", ...style }}>{children}</div>
);

const CODE_LINES: { text: React.ReactNode; at: number }[] = [
  { at: 0, text: (<><b style={{ color: "#fff" }}>const</b> a = <b style={{ color: "#fff" }}>new</b> Audio(<i style={{ color: "#d4d4d8" }}>"rendrix-score.wav"</i>);</>) },
  { at: START_F - 4, text: (<><b style={{ color: "#fff" }}>await</b> a.play();</>) },
  { at: SEEK_F - 4, text: (<>a.currentTime = <span style={{ color: "#fff" }}>{SEEK_TO}</span>;</>) },
];

export const AudioApp: React.FC<MockProps> = ({ width, height, f, compact }) => {
  const playing = f >= START_F;
  const t = mediaTime(f);
  const frames = Math.round(t * SR);
  const seekFlash = interpolate(f, [SEEK_F, SEEK_F + 14], [1, 0], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });
  const glide = interpolate(f, [SEEK_F, SEEK_F + 7], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });
  const shown = f < SEEK_F ? t : (SEEK_F - START_F) / FPS * (1 - glide) + (SEEK_TO + (f - SEEK_F) / FPS) * glide;
  const progress = shown / DURATION;
  const visible = EVENTS.filter((e) => e.f <= f).slice(-(compact ? 5 : 4));
  const nBars = compact ? 80 : 120;
  const showLibrary = !compact && width >= 1400;

  const waveform = (
    <div style={{ position: "relative", height: compact ? 190 : 230, display: "flex", alignItems: "center", gap: 3 }}>
      {BARS.slice(0, nBars).map((a, i) => {
        const pos = i / nBars;
        const played = pos <= progress;
        const near = Math.max(0, 1 - Math.abs(pos - progress) * 14);
        const wob = playing ? 1 + Math.sin(f / 5 + i * 0.7) * 0.06 * near : 1;
        return (
          <div
            key={i}
            style={{
              flex: 1,
              height: `${a * 92 * wob}%`,
              borderRadius: 2,
              background: played ? "#fff" : "rgba(255,255,255,0.2)",
              opacity: played ? 0.55 + near * 0.45 : 1,
            }}
          />
        );
      })}
      <div
        style={{
          position: "absolute",
          left: `${progress * 100}%`,
          top: -8,
          bottom: -8,
          width: 2,
          background: "#fff",
          boxShadow: `0 0 ${14 + seekFlash * 26}px rgba(255,255,255,${0.6 + seekFlash * 0.4})`,
        }}
      />
    </div>
  );

  const transport = (
    <div style={{ display: "flex", alignItems: "center", gap: 20, marginTop: 20 }}>
      <div style={{ width: 58, height: 58, borderRadius: 29, background: "#fff", display: "flex", alignItems: "center", justifyContent: "center", transform: `scale(${interpolate(f, [START_F - 3, START_F, START_F + 4], [1, 0.9, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp" })})` }}>
        {playing ? (
          <div style={{ display: "flex", gap: 6 }}>
            <div style={{ width: 7, height: 22, background: "#000", borderRadius: 2 }} />
            <div style={{ width: 7, height: 22, background: "#000", borderRadius: 2 }} />
          </div>
        ) : (
          <Icon name="play" size={26} color="#000" />
        )}
      </div>
      <div style={{ fontFamily: theme.fonts.mono, fontSize: compact ? 34 : 40, fontWeight: 500, letterSpacing: "-0.02em", color: "#fff" }}>
        {fmtClock(shown)}
        <span style={{ color: ui.faint }}> / {fmtClock(DURATION)}</span>
      </div>
      <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 12, fontFamily: theme.fonts.mono, fontSize: 14, color: ui.faint }}>
        VOL
        <div style={{ width: 120, height: 4, borderRadius: 2, background: ui.line2, position: "relative" }}>
          <div style={{ position: "absolute", inset: 0, width: "72%", background: ui.dim, borderRadius: 2 }} />
        </div>
      </div>
    </div>
  );

  const chips = (
    <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginTop: 22, alignItems: "center" }}>
      {FORMATS.map((n, i) => (
        <div key={n} style={{ fontFamily: theme.fonts.mono, fontSize: 13, letterSpacing: "0.1em", padding: "6px 12px", borderRadius: 999, border: `1px solid ${i === 0 ? "rgba(255,255,255,0.7)" : ui.line2}`, color: i === 0 ? "#fff" : ui.dim }}>
          {n}
        </div>
      ))}
      <div style={{ fontFamily: theme.fonts.mono, fontSize: 13, letterSpacing: "0.1em", color: ui.faint, marginLeft: 6 }}>DECODED IN PURE RUST</div>
    </div>
  );

  const code = (
    <Panel>
      <Label style={{ marginBottom: 12 }}>app.ts</Label>
      <div style={{ fontFamily: theme.fonts.mono, fontSize: compact ? 16 : 16, lineHeight: 1.75, color: ui.dim }}>
        {CODE_LINES.map((L, i) => {
          const p = interpolate(f - L.at, [0, 8], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });
          const active = i === 2 ? f >= SEEK_F - 4 : i === 1 ? f >= START_F - 4 && f < SEEK_F - 4 : false;
          return (
            <div key={i} style={{ opacity: p, transform: `translateX(${(1 - p) * -10}px)`, background: active ? "rgba(255,255,255,0.08)" : "transparent", margin: "0 -10px", padding: "0 10px", borderRadius: 6 }}>
              {L.text}
            </div>
          );
        })}
      </div>
    </Panel>
  );

  const rows: [string, string, boolean][] = [
    ["currentTime", t.toFixed(3), true],
    ["frames consumed", frames.toLocaleString("en-US"), false],
    ["sample rate", SR.toLocaleString("en-US"), false],
  ];
  const clock = (
    <Panel>
      <Label style={{ marginBottom: 12 }}>Clock</Label>
      {rows.map(([k, v, strong]) => (
        <div key={k} style={{ display: "flex", justifyContent: "space-between", fontFamily: theme.fonts.mono, fontSize: 16, padding: "5px 0", color: strong ? "#fff" : ui.dim }}>
          <span>{k}</span>
          <span style={{ fontWeight: strong ? 700 : 400, fontVariantNumeric: "tabular-nums", background: seekFlash > 0.02 && strong ? `rgba(255,255,255,${seekFlash * 0.25})` : "transparent", padding: "0 6px", borderRadius: 4 }}>{v}</span>
        </div>
      ))}
      {compact && (
        <div style={{ marginTop: 10, paddingTop: 10, borderTop: `1px solid ${ui.line}`, fontFamily: theme.fonts.mono, fontSize: 12.5, lineHeight: 1.5, letterSpacing: "0.04em", color: ui.faint }}>
          frames consumed by the output device ÷ sample rate. not a timer.
        </div>
      )}
    </Panel>
  );

  const log = (
    <Panel style={{ flex: 1, minHeight: 0, overflow: "hidden" }}>
      <Label style={{ marginBottom: 10 }}>Events</Label>
      {visible.map((e, i) => {
        const last = i === visible.length - 1;
        const seek = e.name === "seeking" || e.name === "seeked";
        return (
          <div key={e.f + e.name} style={{ display: "flex", justifyContent: "space-between", fontFamily: theme.fonts.mono, fontSize: 14.5, padding: "3px 0", color: last || seek ? "#fff" : ui.faint, opacity: last ? 1 : 0.8 }}>
            <span>{e.name}</span>
            <span style={{ fontVariantNumeric: "tabular-nums" }}>{e.t.toFixed(2)}s</span>
          </div>
        );
      })}
    </Panel>
  );

  const main = (
    <div style={{ flex: 1, minWidth: 0, padding: compact ? "26px 32px" : "30px 38px", display: "flex", flexDirection: "column", justifyContent: "center" }}>
      <Label>Now playing</Label>
      <div style={{ fontSize: compact ? 40 : 46, fontWeight: 800, letterSpacing: "-0.035em", margin: "8px 0 24px" }}>rendrix-score.wav</div>
      {waveform}
      {transport}
      {chips}
      {!compact && (
        <div style={{ marginTop: 18, fontFamily: theme.fonts.mono, fontSize: 14, letterSpacing: "0.06em", color: ui.dim }}>
          currentTime = frames consumed by the output device ÷ sample rate. not a timer.
        </div>
      )}
    </div>
  );

  return (
    <WindowFrame width={width} height={height} title="Soundcheck">
      <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: compact ? "column" : "row", background: ui.bg }}>
        {showLibrary && (
          <div style={{ width: 300, flex: "none", borderRight: `1px solid ${ui.line}`, padding: "28px 20px" }}>
            <Label style={{ marginBottom: 12 }}>Library</Label>
            {TRACKS.map((tr, i) => (
              <div key={tr.name} style={{ display: "flex", alignItems: "center", gap: 10, padding: "12px 12px", borderRadius: 10, marginTop: 4, background: i === 0 ? "rgba(255,255,255,0.08)" : "transparent", color: i === 0 ? "#fff" : ui.dim, fontSize: 16 }}>
                <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{tr.name}</span>
                <span style={{ fontFamily: theme.fonts.mono, fontSize: 12, color: ui.faint }}>{tr.len}</span>
              </div>
            ))}
          </div>
        )}
        {main}
        {compact ? (
          <div style={{ display: "flex", gap: 16, padding: "0 32px 30px", flex: "none", alignItems: "stretch" }}>
            <div style={{ flex: 1, display: "flex", flexDirection: "column", gap: 14 }}>{code}{clock}</div>
            <div style={{ flex: 1, display: "flex", flexDirection: "column" }}>{log}</div>
          </div>
        ) : (
          <div style={{ width: 430, flex: "none", borderLeft: `1px solid ${ui.line}`, padding: "28px 22px", display: "flex", flexDirection: "column", gap: 14 }}>
            {code}
            {clock}
            {log}
          </div>
        )}
      </div>
    </WindowFrame>
  );
};
