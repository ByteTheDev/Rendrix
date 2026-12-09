// The v0.5.4 cut, scene by scene. Every scene runs under the virtual camera in fx.tsx.
import React from "react";
import { AbsoluteFill } from "remotion";
import { At, BLUE, Cam, EMBER, Floor, Ghost, Glint, ICE, Kicker, ramp, Slam, Sub, useDims, useT } from "./fx";
import { RMark } from "./components/Mark";
import { MOCK_FPS, theme, VERSION } from "./theme";
import { MockProps } from "./mockups/ui";
import { AudioApp } from "./mockups/AudioApp";
import { FontApp } from "./mockups/FontApp";
import { FloatApp } from "./mockups/FloatApp";
import { FormApp } from "./mockups/FormApp";

const WARM = "#ffc299";
const col: React.CSSProperties = { position: "absolute", left: 0, right: 0, display: "flex", flexDirection: "column", alignItems: "center" };

/* 1. Cold open: three statements slammed on the beat, then the mark ignites. */
export const ColdOpen: React.FC<{ dur: number }> = () => {
  const t = useT();
  const { v, w } = useDims();
  const lines: [string[], number, number][] = [
    [["NO CHROMIUM."], 0.5, 1.9],
    [["NO ELECTRON."], 2, 3.4],
    [v ? ["NOW IT HAS", "A VOICE."] : ["NOW IT HAS A VOICE."], 3.5, 5.3],
  ];
  const ign = ramp(t, 5.2, 5.9);
  return (
    <AbsoluteFill>
      {lines.map(([ls, a, b]) => t >= a - 0.05 && t < b && (
        <div key={a} style={{ ...col, top: v ? 760 : 440, transform: `scale(${1 + (t - a) * 0.09})`, opacity: ramp(t, b - 0.12, b, 1, 0) }}>
          {ls.map((s, i) => <Slam key={s} text={s} at={a + i * 0.15} size={v ? (ls.length > 1 ? 118 : 100) : ls[0].length > 14 ? 122 : 138} italic color={a > 3 ? ICE : "#fff"} />)}
        </div>
      ))}
      {t >= 5.2 && (
        <>
          <div style={{ position: "absolute", left: w / 2 - 700 * ign, width: 1400 * ign, top: v ? 955 : 537, height: 3, background: `linear-gradient(90deg, transparent, ${ICE}, #fff, ${ICE}, transparent)`, boxShadow: "0 0 50px 12px rgba(80,160,255,0.6)" }} />
          <div style={{ ...col, top: v ? 800 : 400, opacity: ramp(t, 5.5, 5.9), filter: `drop-shadow(0 0 ${40 * ign}px ${ICE})` }}><RMark width={v ? 260 : 220} /></div>
        </>
      )}
    </AbsoluteFill>
  );
};

/* 2. Title: mark, wordmark, version. */
export const Title: React.FC<{ dur: number }> = ({ dur }) => {
  const { v } = useDims();
  return (
    <Cam dur={dur} yaw={[-12, 9]} pitch={[5, -2]} push={[-80, 90]}>
      <Floor y={v ? 1280 : 700} />
      <div style={{ ...col, top: v ? 500 : 190, gap: v ? 40 : 28 }}>
        <RMark width={v ? 230 : 180} style={{ filter: `drop-shadow(0 0 36px ${ICE})` }} />
        <Slam text="RENDRIX" at={0.15} size={v ? 168 : 230} italic />
        <Slam text={VERSION} at={1} size={v ? 110 : 120} color={ICE} italic />
        <Sub text="The release that plays audio." at={1.8} style={{ marginTop: 14, fontSize: v ? 38 : 34 }} />
      </div>
    </Cam>
  );
};

/* 3-6. Feature scenes: headline over a tilted glass window holding the app. */
type Feature = {
  dur: number;
  kicker: string;
  a: string;
  b: string;
  sub: string;
  ghost: string;
  App: React.FC<MockProps>;
  winAt: number;
  floor?: string;
  yaw: [number, number];
  pitch?: [number, number];
  tilt: number;
};

const FeatureScene: React.FC<Feature> = ({ dur, kicker, a, b, sub, ghost, App, winAt, floor = BLUE, yaw, pitch, tilt }) => {
  const t = useT();
  const { v } = useDims();
  const mf = Math.max(0, Math.round((t - winAt) * MOCK_FPS));
  const vSize = Math.min(170, Math.floor(980 / (Math.max(a.length, b.length) * 0.68)));
  const win = v ? { x: 60, y: 760, w: 960, h: 1010 } : { x: 310, y: 330, w: 1300, h: 590 };
  return (
    <Cam dur={dur} yaw={yaw} pitch={pitch} push={[-60, 60]}>
      <Ghost text={ghost} y={v ? 120 : 130} />
      <Floor y={v ? 1500 : 840} color={floor} />
      <div style={{ position: "absolute", left: v ? 0 : 130, right: v ? 0 : undefined, top: v ? 150 : 108, display: "flex", flexDirection: "column", alignItems: v ? "center" : "flex-start", transform: "translateZ(60px)" }}>
        <Kicker text={kicker} at={0.2} />
        <div style={{ display: "flex", flexDirection: v ? "column" : "row", alignItems: "center", columnGap: 34, marginTop: v ? 16 : 6 }}>
          <Slam text={a} at={0.35} size={v ? vSize : 112} italic />
          <Slam text={b} at={0.6} size={v ? vSize : 112} italic color={ICE} />
        </div>
        <Sub text={sub} at={1.2} style={{ marginTop: v ? 24 : 4, fontSize: v ? 38 : 30, maxWidth: v ? 900 : 1500, textAlign: v ? "center" : "left" }} />
      </div>
      <At x={win.x} y={win.y} z={-20} ry={v ? tilt * 0.4 : tilt} rx={v ? 0 : 2} at={winAt} from={[v ? 0 : 700, v ? 700 : 400, -800]}>
        <div style={{ position: "relative", width: win.w, height: win.h, borderRadius: 18, overflow: "hidden", boxShadow: "0 0 0 1px rgba(170,210,255,0.35)" }}>
          <App width={win.w} height={win.h} f={mf} compact={v} />
          <Glint at={winAt + 1.2} />
        </div>
      </At>
    </Cam>
  );
};

const feature = (p: Omit<Feature, "dur">): React.FC<{ dur: number }> => ({ dur }) => <FeatureScene dur={dur} {...p} />;

export const AudioScene = feature({ kicker: "New in v0.5.4", a: "AUDIO", b: "PLAYS.", sub: "A real <audio> element: WAV, FLAC, Ogg Vorbis, MP3, AAC. Clocked by the output device.", ghost: "AUDIO · AUDIO · AUDIO", App: AudioApp, winAt: 0.6, yaw: [8, -7], tilt: -9 });
export const FontScene = feature({ kicker: "@font-face", a: "REAL FONT", b: "FILES.", sub: "WOFF and WOFF2 are unpacked to SFNT inside the engine.", ghost: "WOFF2 · WOFF2 · WOFF2", App: FontApp, winAt: 0.5, floor: BLUE, yaw: [-8, 6], tilt: 9 });
export const FloatScene = feature({ kicker: "Layout", a: "TEXT FLOWS", b: "AROUND.", sub: "Lines shorten beside a float and return to full width below it.", ghost: "FLOAT · FLOAT · FLOAT", App: FloatApp, winAt: 0.5, yaw: [7, -6], tilt: -8 });
export const FormScene = feature({ kicker: "Forms", a: "VALIDATION", b: "YOU CAN SEE.", sub: "A failed submit paints a bubble on the control, mirrored into the accessibility tree.", ghost: "SUBMIT · SUBMIT · SUBMIT", App: FormApp, winAt: 0.5, yaw: [-7, 6], tilt: 8 });

/* 7. Montage: one word per beat, alternating inverted frames. */
export const Montage: React.FC<{ dur: number }> = () => {
  const t = useT();
  const { v } = useDims();
  const words = ["AUDIO", "WOFF2", "FLOATS", "FORMS", "QUICKJS", "WGPU", "NATIVE", VERSION];
  const i = Math.max(0, Math.min(7, Math.floor(t / 0.5)));
  const d = t - i * 0.5;
  return (
    <AbsoluteFill style={{ background: i % 2 ? "#eaf5ff" : "transparent", alignItems: "center", justifyContent: "center" }}>
      <div style={{ fontFamily: theme.fonts.display, fontWeight: 900, fontStyle: "italic", fontSize: v ? 175 : 280, color: i % 2 ? "#02040a" : "#fff", transform: `scale(${1 + Math.exp(-d * 18) * 0.5 + d * 0.14})` }}>{words[i]}</div>
    </AbsoluteFill>
  );
};

/* 8. Statement: the documentation line, warm. */
export const Statement: React.FC<{ dur: number }> = ({ dur }) => {
  const { v } = useDims();
  return (
    <Cam dur={dur} yaw={[-6, 6]} push={[-40, 70]}>
      <Floor y={v ? 1300 : 760} color={EMBER} />
      <div style={{ ...col, top: v ? 520 : 250, gap: v ? 18 : 10 }}>
        <Kicker text="Documentation that tells the truth" at={0.1} color={WARM} />
        <Slam text="SAY WHAT" at={0.3} size={v ? 150 : 210} italic style={{ marginTop: 20 }} />
        <Slam text="SHIPPED." at={0.7} size={v ? 150 : 210} italic color={WARM} />
        <Sub text="The README and landing page now match what the engine does." at={1.7} style={{ marginTop: 34, maxWidth: v ? 860 : 1300, textAlign: "center", fontSize: v ? 38 : 34 }} />
      </div>
    </Cam>
  );
};

/* 9. Outro: wordmark, version, the real first command. */
export const Outro: React.FC<{ dur: number }> = ({ dur }) => {
  const t = useT();
  const { v } = useDims();
  const cmd = "rendrix init my-app";
  const n = Math.max(0, Math.min(cmd.length, Math.floor((t - 2.3) * 16)));
  return (
    <Cam dur={dur + 1} yaw={[-6, 6]}>
      <Floor y={v ? 1330 : 780} color={EMBER} />
      <div style={{ ...col, top: v ? 560 : 230, gap: v ? 18 : 12 }}>
        <RMark width={v ? 190 : 150} style={{ filter: `drop-shadow(0 0 30px ${EMBER})` }} />
        <Slam text="RENDRIX" at={0.2} size={v ? 170 : 200} italic color={WARM} style={{ marginTop: 20 }} />
        <Slam text={VERSION} at={0.7} size={v ? 90 : 96} italic />
        <div style={{ marginTop: 36, fontFamily: theme.fonts.mono, fontSize: v ? 40 : 38, color: "#fff", background: "rgba(255,255,255,0.06)", border: "1px solid rgba(255,190,140,0.35)", borderRadius: 14, padding: "18px 34px", opacity: ramp(t, 2.0, 2.3), minWidth: v ? 640 : 620 }}>
          <span style={{ color: WARM }}>$ </span>{cmd.slice(0, n)}<span style={{ opacity: Math.floor(t * 2) % 2 ? 0 : 1 }}>▌</span>
        </div>
        <Sub text="github.com/ByteTheDev/Rendrix" at={3.4} style={{ fontFamily: theme.fonts.mono, fontSize: v ? 30 : 28, marginTop: 8 }} />
      </div>
    </Cam>
  );
};
