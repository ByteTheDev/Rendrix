import React from "react";
import { AbsoluteFill, interpolate } from "remotion";
import { At, BLUE, EMBER, Floor, Glint, ICE, clamp, ramp, useT } from "./fx";
import { Body, Cam2, Cursor, Head, Win } from "./fx2";
import { Chips, Kick, Mark, Seq, Typed, center, mono } from "./parts";
import { theme } from "./theme";

const sm = (u: number) => { const c = Math.min(1, Math.max(0, u)); return c * c * (3 - 2 * c); };

export const ThreeD: React.FC<{ dur: number }> = ({ dur }) => (
  <Cam2 dur={dur} yaw={[6, -2]} pitch={[1.5, -1]}>
    <Floor y={840} color="#7a4bff" opacity={0.3} />
    <At x={100} y={210} ry={8} at={0.2} from={[-500, 200, -700]}>
      <Win w={1040} h={650} title="glTF scene · shadows · PBR · rendrix-runtime" glow="rgba(122,75,255,0.5)">
        <Seq dir="3d" n={144} fps={24} start={1.8} w={1040} h={650} />
        <Cursor path={[[0.5, 640, 580], [1.7, 300, 380], [7.8, 800, 400], [9.0, 760, 560]]} clicks={[1.7]} />
        <Glint at={1.2} />
      </Win>
    </At>
    <div style={{ position: "absolute", left: 1190, top: 290, width: 660 }}>
      <Kick text="3D" at={0.4} />
      <Head lines={["Shadows, PBR,", "real glTF."]} at={0.6} size={78} accentLast />
      <Body text="The forward pass learned shadow maps and GGX metallic-roughness. RendrixScene.loadGltf brings in a .glb." at={2.0} size={26} style={{ marginTop: 28 }} />
      <Chips items={["SHADOW MAPS", "3×3 PCF", "GGX PBR", "GLTF 2.0"]} at={3.0} color="#c9b2ff" style={{ marginTop: 24 }} />
    </div>
  </Cam2>
);

const kind = (i: number) => (i % 12 === 0 ? "I" : i % 3 === 0 ? "P" : "B");
const kcol = (k: string) => (k === "I" ? "#ffb470" : k === "P" ? ICE : "#9bf0b2");
const TX = 60, TW = 880, TY = 470;
const q = (t: number) => (t < 1.6 ? 0 : t < 5.0 ? 0.62 * sm((t - 1.6) / 3.4) : t < 6.4 ? 0.62 : 0.3);

const Scrubber: React.FC = () => {
  const t = useT();
  const p = q(t);
  const idx = Math.floor(p * 40);
  const k = kind(idx);
  const sec = (p * 2).toFixed(2);
  const seeked = t >= 6.4;
  return (
    <div style={{ position: "absolute", inset: 0, background: "#080b14", fontFamily: mono, color: "#fff" }}>
      <div style={{ position: "absolute", left: 60, top: 28, width: 880, height: 360, borderRadius: 14, background: "linear-gradient(135deg, hsl(" + (210 + p * 120) + ",60%,22%), hsl(" + (240 + p * 90) + ",55%,10%))", border: "1px solid rgba(170,210,255,0.25)", display: "flex", alignItems: "center", justifyContent: "center", flexDirection: "column" }}>
        <div style={{ fontSize: 150, fontWeight: 800, color: kcol(k), textShadow: "0 0 60px " + kcol(k) }}>{k}</div>
        <div style={{ fontSize: 22, color: "#9fb4d6", letterSpacing: "0.14em" }}>{"t = " + sec + " s"}</div>
      </div>
      <div style={{ position: "absolute", left: TX, top: TY - 24, width: TW, height: 48, display: "flex", gap: 3 }}>
        {Array.from({ length: 40 }, (_, i) => { const kk = kind(i); const a = ramp(t, 0.4 + i * 0.02, 0.9 + i * 0.02); return <div key={i} style={{ flex: 1, borderRadius: 3, background: kcol(kk), opacity: a * (i <= idx ? 0.95 : 0.35), height: kk === "I" ? 48 : kk === "P" ? 34 : 22, alignSelf: "flex-end" }} />; })}
      </div>
      <div style={{ position: "absolute", left: TX + p * TW - 2, top: TY - 40, width: 4, height: 90, borderRadius: 2, background: "#fff", boxShadow: "0 0 24px #fff" }} />
      <div style={{ position: "absolute", left: 60, top: 522, display: "flex", gap: 12, whiteSpace: "nowrap" }}>
        {["MP3", "AAC", "FLAC", "VORBIS"].map((n, i) => { const a = ramp(t, 2.4 + i * 0.2, 3.0 + i * 0.2); return <div key={n} style={{ padding: "10px 18px", borderRadius: 10, border: "1px solid rgba(155,240,178,0.5)", color: "#9bf0b2", fontSize: 18, fontWeight: 700, opacity: a }}>{n + " · 0.5 s"}</div>; })}
      </div>
      {seeked && <div style={{ position: "absolute", right: 60, top: 536, fontSize: 18, color: ICE, opacity: ramp(t, 6.5, 7.1), letterSpacing: "0.06em" }}>{"seek → keyframe, roll forward → exact picture"}</div>}
    </div>
  );
};

export const Media: React.FC<{ dur: number }> = ({ dur }) => (
  <Cam2 dur={dur} yaw={[-5, 3]} pitch={[1, -1]}>
    <Floor y={830} color={BLUE} opacity={0.3} />
    <div style={{ position: "absolute", left: 110, top: 290, width: 640 }}>
      <Kick text="Media" at={0.4} />
      <Head lines={["Video that", "seeks to the", "right frame."]} at={0.6} size={78} accentLast />
      <Body text="H.264 in MP4 decodes and paints. B-frames, rotation metadata and non-square pixels handled. Audio matrix tested." at={2.0} size={26} style={{ marginTop: 28 }} />
    </div>
    <At x={800} y={200} ry={-8} at={0.2} from={[500, 200, -700]}>
      <Win w={1000} h={600} title="video timeline · illustration, not footage">
        <Scrubber />
        <Cursor path={[[0.4, 820, 560], [1.6, TX, TY + 6], [5.0, TX + TW * 0.62, TY + 6], [5.7, TX + TW * 0.45, TY - 40], [6.4, TX + TW * 0.3, TY + 6], [7.7, 700, 560]]} clicks={[1.6, 6.4]} />
        <Glint at={2.0} />
      </Win>
    </At>
  </Cam2>
);

const FILES: [string, string][] = [["package.json", "root"], ["packages/cli/package.json", "cli"], ["packages/types/package.json", "types"], ["engine/Cargo.toml", "workspace, nine crates"], ["engine/Cargo.lock", "nine crate entries"], ["engine/…/prelude/web.js", "rendrix.version"], ["bun.lock", "two entries"]];
const CI: string[] = ["Tag v* triggers the publish workflow", "Refuses a tag that disagrees with any version token", "Runs the CLI suite, publishes with provenance", "sccache + rust-cache, two engine shards per OS", "wasm-check builds rendrix-web for wasm32", "Binary size budget enforced per target"];

export const Release: React.FC<{ dur: number }> = ({ dur }) => {
  const t = useT();
  const lines = FILES.length + 3;
  const shown = Math.max(0, Math.min(lines, Math.floor((t - 3.6) / 0.4)));
  const row = Math.floor((t - 4.6) / 0.9);
  return (
    <Cam2 dur={dur} yaw={[4, -3]} pitch={[1.5, -1]}>
      <Floor y={850} color={EMBER} opacity={0.25} />
      <div style={{ position: "absolute", left: 110, top: 130, width: 1400 }}>
        <Kick text="Release engineering" at={0.4} />
        <Head lines={["One command to cut a release."]} at={0.6} size={64} />
      </div>
      <At x={110} y={290} ry={7} at={0.2} from={[-500, 200, -700]}>
        <Win w={960} h={600} title="zsh · rendrix" glow="rgba(255,154,90,0.35)">
          <div style={{ position: "absolute", inset: 0, background: "#070a12", padding: 28, boxSizing: "border-box", fontFamily: mono, fontSize: 18, color: "#cfd8ea", lineHeight: 1.55 }}>
            <Typed text="npm run release -- minor --dry-run" at={1.0} cps={26} size={20} />
            <div style={{ marginTop: 12 }}>
              {t > 3.4 && <div style={{ color: "#9bf0b2" }}>would bump 0.5.4 → 0.6.0 (16 tokens)</div>}
              {FILES.slice(0, Math.max(0, Math.min(FILES.length, shown - 1))).map(([f, d]) => <div key={f}>{"  " + f + ": 0.5.4 → 0.6.0  (" + d + ")"}</div>)}
              {shown > FILES.length && <div style={{ marginTop: 10 }}>dry run: 17 files would change, docs regenerated, then</div>}
              {shown > FILES.length + 1 && <div style={{ color: ICE }}>{"  git commit -m \"chore(release): 0.6.0\""}</div>}
            </div>
          </div>
          <Glint at={1.6} />
        </Win>
      </At>
      <At x={1120} y={290} ry={-7} at={0.5} from={[500, 200, -700]}>
        <Win w={680} h={600} title="CI · release workflow" glow="rgba(255,154,90,0.35)">
          <div style={{ position: "absolute", inset: 0, background: "#080b14", padding: "22px 0" }}>
            {CI.map((s, i) => {
              const a = ramp(t, 4.6 + i * 0.9, 5.2 + i * 0.9);
              const hov = row === i;
              return (
                <div key={s} style={{ height: 92, display: "flex", alignItems: "center", gap: 18, padding: "0 28px", background: hov ? "rgba(122,200,255,0.10)" : "transparent", opacity: a, fontFamily: theme.fonts.display, fontSize: 24, color: "#e7eefb" }}>
                  <div style={{ width: 34, height: 34, borderRadius: "50%", background: "#1d8f4e", display: "flex", alignItems: "center", justifyContent: "center", transform: "scale(" + (0.6 + a * 0.4) + ")", boxShadow: "0 0 24px rgba(40,200,100,0.6)", fontSize: 20, fontWeight: 800 }}>✓</div>
                  <div style={{ flex: 1, lineHeight: 1.25 }}>{s}</div>
                </div>
              );
            })}
          </div>
          <Cursor path={[[4.4, 620, 560], [5.0, 360, 70], [10.0, 360, 520]]} clicks={[]} />
        </Win>
      </At>
    </Cam2>
  );
};

const Count: React.FC<{ to: number; at: number; dec?: number; sep?: boolean; suffix?: string }> = ({ to, at, dec = 0, sep, suffix = "" }) => {
  const t = useT();
  const v = to * sm((t - at) / 1.8);
  let s = v.toFixed(dec);
  if (sep) s = Math.round(v).toLocaleString("en-US");
  return <>{s + suffix}</>;
};

export const Numbers: React.FC<{ dur: number }> = ({ dur }) => {
  const t = useT();
  const cards: [React.ReactNode, string, string][] = [
    [<Count to={99.5} at={1.4} dec={1} suffix=" ms" />, "cold start to first frame", "median of five quiet runs"],
    [<Count to={4.01} at={1.8} dec={2} suffix=" ms" />, "one-item text edit", "was 4.44 ms"],
    [<Count to={74298} at={2.2} sep />, "frames in a 30-minute soak", "paragraph cache stays bounded"],
    [<span>17<span style={{ opacity: 0.5 }}> / </span>18</span>, "WPT conformance subset", "94.4%, pinned to a commit"],
  ];
  const hov = t > 5.2 ? 3 : t > 4.0 ? 2 : t > 2.8 ? 1 : -1;
  return (
    <Cam2 dur={dur} yaw={[-3, 3]} pitch={[1, -1]}>
      <Floor y={850} color={BLUE} opacity={0.25} />
      <div style={{ position: "absolute", left: 110, top: 150, width: 1400 }}>
        <Kick text="Performance" at={0.4} />
        <Head lines={["Measured, then written down."]} at={0.6} size={72} />
      </div>
      <div style={{ position: "absolute", left: 110, top: 420, display: "flex", gap: 28 }}>
        {cards.map(([v, l, s], i) => {
          const a = ramp(t, 1.0 + i * 0.3, 1.8 + i * 0.3);
          const h = hov === i;
          return (
            <div key={l} style={{ width: 412, height: 330, borderRadius: 22, padding: 34, boxSizing: "border-box", background: "linear-gradient(165deg, rgba(40,52,80,0.92), rgba(9,11,18,0.96) 60%)", border: "1px solid " + (h ? ICE : "rgba(170,210,255,0.24)"), boxShadow: h ? "0 0 70px rgba(80,160,255,0.5), 0 50px 100px -30px #000" : "0 50px 100px -30px #000", opacity: a, transform: "translateY(" + (1 - a) * 50 + "px) scale(" + (h ? 1.03 : 1) + ")", transition: "none" }}>
              <div style={{ fontFamily: theme.fonts.display, fontWeight: 800, fontSize: 82, letterSpacing: "-0.03em", lineHeight: 1.05, color: "#fff", marginTop: 40, textShadow: "0 0 40px rgba(122,200,255,0.45)", whiteSpace: "nowrap" }}>{v}</div>
              <div style={{ fontFamily: mono, fontSize: 18, letterSpacing: "0.1em", textTransform: "uppercase", color: ICE, marginTop: 24 }}>{l}</div>
              <div style={{ fontFamily: theme.fonts.display, fontSize: 22, color: "#8e9ab0", marginTop: 12 }}>{s}</div>
            </div>
          );
        })}
        <Cursor path={[[1.6, 1700, 900], [2.8, 520, 560], [4.0, 960, 560], [5.2, 1390, 560], [6.6, 1500, 800]]} clicks={[]} />
      </div>
    </Cam2>
  );
};

export const Statement: React.FC<{ dur: number }> = ({ dur }) => (
  <Cam2 dur={dur + 1} yaw={[-3, 3]}>
    <Floor y={800} color={EMBER} opacity={0.4} />
    <div style={{ ...center, top: 270 }}>
      <Head lines={["Nothing aspirational."]} at={0.4} size={150} color="#ffd2b0" style={{ textAlign: "center" }} />
      <Body text="Every item is on main. Every limit is written down." at={1.8} size={36} style={{ marginTop: 34, color: "#f3d9c4" }} />
      <Chips items={["EXPERIMENTAL VUE ADAPTER", "STATIC GLTF MESHES", "SCREEN-READER PASS PENDING"]} at={3.0} color="#ffb98a" style={{ marginTop: 36, justifyContent: "center" }} />
    </div>
  </Cam2>
);

export const Outro: React.FC<{ dur: number }> = ({ dur }) => {
  const t = useT();
  return (
    <Cam2 dur={dur + 1} yaw={[3, -3]}>
      <Floor y={780} color={EMBER} opacity={0.4} />
      <div style={{ ...center, top: 200, gap: 10 }}>
        <div style={{ opacity: ramp(t, 0.3, 1.4) }}><Mark width={140} /></div>
        <Head lines={["RENDRIX 0.6.0"]} at={0.8} size={150} color="#ffd2b0" style={{ fontStyle: "italic", fontWeight: 900, textAlign: "center", marginTop: 16 }} />
        <div style={{ marginTop: 44 }}><Typed text="rendrix init my-app && cd my-app && rendrix dev" at={2.2} cps={22} size={34} /></div>
        <Body text="github.com/ByteTheDev/Rendrix" at={5.0} size={34} style={{ marginTop: 30, fontFamily: mono, color: ICE }} />
      </div>
    </Cam2>
  );
};
