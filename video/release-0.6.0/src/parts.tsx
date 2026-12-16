import React from "react";
import { Img, staticFile } from "remotion";
import { ICE, ramp, useT } from "./fx";
import { theme } from "./theme";

export const mono = theme.fonts.mono;
export const center: React.CSSProperties = { position: "absolute", left: 0, right: 0, display: "flex", flexDirection: "column", alignItems: "center" };

export const Seq: React.FC<{ dir: string; n: number; fps: number; start?: number; w: number; h: number; hold?: number }> = ({ dir, n, fps, start = 0, w, h, hold }) => {
  const t = useT();
  const i = hold !== undefined ? hold : Math.max(0, Math.min(n - 1, Math.floor((t - start) * fps)));
  return <Img src={staticFile("f/" + dir + "/" + String(i).padStart(3, "0") + ".png")} style={{ width: w, height: h, display: "block" }} />;
};

export const Still: React.FC<{ src: string; w: number; h: number; at: number; fade?: number }> = ({ src, w, h, at, fade = 0.35 }) => {
  const t = useT();
  return <Img src={staticFile("f/" + src)} style={{ position: "absolute", left: 0, top: 0, width: w, height: h, opacity: ramp(t, at, at + fade) }} />;
};

export const Chips: React.FC<{ items: string[]; at: number; color?: string; style?: React.CSSProperties }> = ({ items, at, color = ICE, style }) => {
  const t = useT();
  return (
    <div style={{ display: "flex", flexWrap: "wrap", gap: 12, ...style }}>
      {items.map((s, i) => {
        const p = ramp(t, at + i * 0.18, at + i * 0.18 + 0.7);
        return <div key={s} style={{ fontFamily: mono, fontSize: 20, fontWeight: 700, letterSpacing: "0.06em", color, padding: "9px 16px", borderRadius: 999, border: "1px solid " + color + "66", background: "rgba(20,40,80,0.35)", opacity: p, transform: "translateY(" + (1 - p) * 14 + "px)" }}>{s}</div>;
      })}
    </div>
  );
};

export const Kick: React.FC<{ text: string; at: number; color?: string }> = ({ text, at, color = ICE }) => {
  const t = useT();
  const p = ramp(t, at, at + 1);
  return <div style={{ fontFamily: mono, fontSize: 22, fontWeight: 700, textTransform: "uppercase", letterSpacing: (0.6 - p * 0.36) + "em", color, opacity: p, marginBottom: 22, whiteSpace: "nowrap" }}>{text}</div>;
};

export const Typed: React.FC<{ text: string; at: number; cps?: number; size?: number; prompt?: string; color?: string }> = ({ text, at, cps = 20, size = 34, prompt = "$", color = "#fff" }) => {
  const t = useT();
  const n = Math.max(0, Math.min(text.length, Math.floor((t - at) * cps)));
  const blink = Math.floor(t * 2.2) % 2 === 0 || n < text.length;
  return (
    <div style={{ fontFamily: mono, fontSize: size, color, whiteSpace: "pre", opacity: t >= at ? 1 : 0 }}>
      <span style={{ color: ICE }}>{prompt} </span>{text.slice(0, n)}<span style={{ opacity: blink ? 1 : 0, color: ICE }}>█</span>
    </div>
  );
};

export const Mark: React.FC<{ width: number; glow?: number }> = ({ width, glow = 1 }) => (
  <svg viewBox="480 296 545 424" width={width} height={(width * 424) / 545} style={{ display: "block", overflow: "visible", filter: "drop-shadow(0 0 " + 40 * glow + "px rgba(122,200,255," + 0.7 * glow + "))" }}>
    <path d="M603 304H885C965 304 1020 358 1020 430C1020 500 962 552 877 562L1013 713H870L679 487H836C882 487 908 464 908 436C908 406 884 385 852 385H689L606 687H487Z" fill="#fff" />
  </svg>
);
