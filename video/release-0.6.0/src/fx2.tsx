import React from "react";
import { AbsoluteFill, interpolate, useCurrentFrame, useVideoConfig } from "remotion";
import { clamp, glass, ICE, ramp, useT } from "./fx";
import { theme } from "./theme";
import tl from "./timeline.json";

const mono = theme.fonts.mono;
const sm = (u: number) => u * u * (3 - 2 * u);

/** Animated mouse cursor. Path points are [time, x, y]; it eases between them on a slight arc and ripples on each click. */
export const Cursor: React.FC<{ path: [number, number, number][]; clicks?: number[]; size?: number }> = ({ path, clicks = [], size = 34 }) => {
  const t = useT();
  if (t < path[0]![0] - 0.3) return null;
  let x = path[0]![1], y = path[0]![2];
  for (let i = 0; i < path.length - 1; i++) {
    const [t0, x0, y0] = path[i]!, [t1, x1, y1] = path[i + 1]!;
    if (t >= t0 && t <= t1) {
      const u = sm(Math.min(1, Math.max(0, (t - t0) / (t1 - t0))));
      const dx = x1 - x0, dy = y1 - y0, arc = Math.sin(Math.PI * u) * 0.09;
      x = x0 + dx * u - dy * arc;
      y = y0 + dy * u + dx * arc;
      break;
    }
    if (t > t1) { x = x1; y = y1; }
  }
  const op = ramp(t, path[0]![0] - 0.3, path[0]![0], 0, 1);
  const press = Math.max(0, ...clicks.map((c) => (t >= c - 0.06 && t < c + 0.14 ? 1 : 0)));
  const at = (c: number) => { const p = path.filter((q) => q[0] <= c); const q = p.length ? p[p.length - 1]! : path[0]!; return q; };
  return (
    <div style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none", zIndex: 50, opacity: op }}>
      {clicks.map((c, i) => {
        const d = t - c;
        if (d < 0 || d > 0.7) return null;
        const q = at(c);
        const r = 10 + d * 120;
        return <div key={i} style={{ position: "absolute", left: q[1] - r, top: q[2] - r, width: r * 2, height: r * 2, borderRadius: "50%", border: "2px solid " + ICE, opacity: Math.max(0, 0.8 - d * 1.3), boxShadow: "0 0 24px " + ICE }} />;
      })}
      <svg width={size} height={size * 1.4} viewBox="0 0 24 34" style={{ position: "absolute", left: x - 3, top: y - 2, transform: "scale(" + (press ? 0.86 : 1) + ")", transformOrigin: "4px 3px", filter: "drop-shadow(0 6px 10px rgba(0,0,0,0.55))" }}>
        <path d="M3 2 L3 26 L9 20.5 L13.2 30.5 L17 29 L12.8 19.2 L21 19 Z" fill="#fff" stroke="#05070d" strokeWidth="1.8" strokeLinejoin="round" />
      </svg>
    </div>
  );
};

/** App window chrome with glass edge, title and reflection. Children are laid out in a w×h content box (cursor coordinates live there). */
export const Win: React.FC<{ w: number; h: number; title: string; children: React.ReactNode; glow?: string }> = ({ w, h, title, children, glow = "rgba(60,130,255,0.45)" }) => (
  <div style={{ ...glass, width: w, height: h + 46, borderRadius: 18, position: "relative", boxShadow: "0 70px 140px -30px rgba(0,0,0,0.95), 0 0 90px -10px " + glow + ", inset 0 1px 0 rgba(255,255,255,0.18)" }}>
    <div style={{ height: 46, display: "flex", alignItems: "center", gap: 9, padding: "0 18px", borderBottom: "1px solid rgba(170,210,255,0.14)", background: "rgba(255,255,255,0.035)" }}>
      {["#ff5f57", "#febc2e", "#28c840"].map((c) => <div key={c} style={{ width: 13, height: 13, borderRadius: "50%", background: c, opacity: 0.9 }} />)}
      <div style={{ marginLeft: 14, fontFamily: mono, fontSize: 15, color: theme.colors.faint, letterSpacing: "0.08em" }}>{title}</div>
    </div>
    <div style={{ position: "relative", width: w, height: h, overflow: "hidden" }}>{children}</div>
  </div>
);

/** Headline: quiet, heavy, sentence case. Lines rise from a mask with a soft blur. */
export const Head: React.FC<{ lines: string[]; at?: number; size?: number; color?: string; style?: React.CSSProperties; accentLast?: boolean }> = ({ lines, at = 0, size = 92, color = "#fff", style, accentLast }) => {
  const t = useT();
  return (
    <div style={{ fontFamily: theme.fonts.display, fontWeight: 800, fontSize: size, lineHeight: 1.04, letterSpacing: "-0.035em", ...style }}>
      {lines.map((l, i) => {
        const p = ramp(t, at + i * 0.16, at + i * 0.16 + 1.0);
        return (
          <div key={i} style={{ overflow: "hidden", paddingBottom: size * 0.12, marginBottom: -size * 0.12 }}>
            <div style={{ transform: "translateY(" + (1 - p) * 105 + "%)", opacity: p, filter: p < 0.98 ? "blur(" + (1 - p) * 8 + "px)" : undefined, color: accentLast && i === lines.length - 1 ? ICE : color, textShadow: "0 12px 50px rgba(0,0,0,0.6)" }}>{l}</div>
          </div>
        );
      })}
    </div>
  );
};

export const Body: React.FC<{ text: string; at: number; size?: number; style?: React.CSSProperties }> = ({ text, at, size = 30, style }) => {
  const t = useT();
  const p = ramp(t, at, at + 1);
  return <div style={{ fontFamily: theme.fonts.display, fontWeight: 400, fontSize: size, lineHeight: 1.45, color: "#b9c4d8", opacity: p, transform: "translateY(" + (1 - p) * 18 + "px)", ...style }}>{text}</div>;
};

/** Label with a leader line pointing at a spot in the parent's coordinates. */
export const Callout: React.FC<{ x: number; y: number; tx: number; ty: number; text: string; at: number; color?: string }> = ({ x, y, tx, ty, text, at, color = ICE }) => {
  const t = useT();
  const p = ramp(t, at, at + 0.8);
  const len = Math.hypot(tx - x, ty - y);
  return (
    <div style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none", opacity: p, zIndex: 40 }}>
      <svg width="2400" height="1400" style={{ position: "absolute", left: 0, top: 0, overflow: "visible" }}>
        <line x1={x} y1={y} x2={x + (tx - x) * p} y2={y + (ty - y) * p} stroke={color} strokeWidth="2" strokeDasharray={len} />
        <circle cx={tx} cy={ty} r={6 * p} fill={color} />
        <circle cx={tx} cy={ty} r={6 + 10 * ((t * 1.2) % 1)} fill="none" stroke={color} strokeOpacity={1 - ((t * 1.2) % 1)} />
      </svg>
      <div style={{ position: "absolute", left: x, top: y, transform: "translate(-4px,-50%)", whiteSpace: "nowrap", fontFamily: mono, fontSize: 19, fontWeight: 700, letterSpacing: "0.08em", color, padding: "9px 16px", borderRadius: 10, background: "rgba(6,12,28,0.82)", border: "1px solid " + color + "88", boxShadow: "0 0 30px " + color + "44" }}>{text}</div>
    </div>
  );
};

/** Slow camera: long ease-in from depth, gentle drift, soft exit. No fly-through. */
export const Cam2: React.FC<{ dur: number; children: React.ReactNode; yaw?: [number, number]; pitch?: [number, number]; push?: [number, number] }> = ({ dur, children, yaw = [-3, 3], pitch = [1.5, -1], push = [-60, 60] }) => {
  const t = useT();
  const inP = ramp(t, 0, 1.4);
  const outP = ramp(t, dur - 0.6, dur, 0, 1, theme.ease.inOut);
  const drift = interpolate(t, [0, dur], [0, 1], { ...clamp, easing: theme.ease.soft });
  return (
    <AbsoluteFill style={{ perspective: 1900, opacity: inP * (1 - outP), filter: inP < 0.98 || outP > 0.02 ? "blur(" + ((1 - inP) * 10 + outP * 10) + "px)" : undefined }}>
      <AbsoluteFill style={{ transformStyle: "preserve-3d", transform: "translateZ(" + (-(1 - inP) * 380 + interpolate(drift, [0, 1], push) + outP * 140) + "px) rotateY(" + (interpolate(drift, [0, 1], yaw) + (1 - inP) * -6) + "deg) rotateX(" + interpolate(drift, [0, 1], pitch) + "deg)" }}>
        {children}
      </AbsoluteFill>
    </AbsoluteFill>
  );
};

/** Softer cut treatment: a short light bloom and one slow shockwave. */
export const SoftCuts: React.FC = () => {
  const t = useT();
  return (
    <AbsoluteFill style={{ pointerEvents: "none", mixBlendMode: "screen" }}>
      {tl.starts.slice(1).map((s, i) => {
        const d = t - s;
        if (d < -0.1 || d > 1.2) return null;
        const a = d < 0 ? 1 + d / 0.1 : Math.exp(-d * 4.5);
        const r = Math.max(0, d) * 1500;
        return (
          <React.Fragment key={i}>
            <AbsoluteFill style={{ background: "radial-gradient(ellipse at 50% 50%, rgba(150,200,255,0.30), transparent 65%)", opacity: a * 0.9 }} />
            {d >= 0 && <div style={{ position: "absolute", left: 960 - r, top: 540 - r, width: r * 2, height: r * 2, borderRadius: "50%", border: "2px solid rgba(160,215,255,0.55)", opacity: Math.max(0, 0.5 - d * 0.55) }} />}
          </React.Fragment>
        );
      })}
    </AbsoluteFill>
  );
};

export const KeyCap: React.FC<{ label: string; x: number; y: number; at: number }> = ({ label, x, y, at }) => {
  const t = useT();
  const p = ramp(t, at, at + 0.35);
  const down = t > at + 0.35 && t < at + 0.6;
  return (
    <div style={{ position: "absolute", left: x, top: y, opacity: p * ramp(t, at + 1.6, at + 2, 1, 0), transform: "translateY(" + ((1 - p) * 16 + (down ? 5 : 0)) + "px)", fontFamily: mono, fontWeight: 700, fontSize: 24, color: "#dbe8ff", padding: "12px 22px", borderRadius: 12, background: "linear-gradient(180deg,#232b40,#121828)", border: "1px solid rgba(170,210,255,0.4)", boxShadow: down ? "0 2px 0 #060a14" : "0 7px 0 #060a14, 0 0 30px rgba(80,150,255,0.35)", zIndex: 45 }}>{label}</div>
  );
};

export { useCurrentFrame, useVideoConfig };
