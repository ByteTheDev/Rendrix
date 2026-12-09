import React from "react";
import { interpolate } from "remotion";
import { theme } from "../theme";
import { Label, MockProps, WindowFrame, ui } from "./ui";

const STAGES = ["display.woff2", "Brotli stream", "glyf / loca", "SFNT", "shaped text"];
const LOAD_AT = 34;

export const FontApp: React.FC<MockProps> = ({ width, height, f, compact }) => {
  const stage = interpolate(f, [8, LOAD_AT], [0, STAGES.length], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.soft });
  const loaded = interpolate(f, [LOAD_AT, LOAD_AT + 8], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });
  const ok = loaded > 0.5;

  const css = (
    <div style={{ borderRadius: 14, background: ui.panel, border: `1px solid ${ui.line2}`, padding: "20px 24px", fontFamily: theme.fonts.mono, fontSize: compact ? 17 : 19, lineHeight: 1.7, color: ui.dim }}>
      <Label style={{ marginBottom: 12 }}>styles.css</Label>
      <div><b style={{ color: "#fff" }}>@font-face</b> {"{"}</div>
      <div style={{ paddingLeft: 24 }}>font-family: <i style={{ color: "#d4d4d8" }}>"Display"</i>;</div>
      <div style={{ paddingLeft: 24, background: "rgba(255,255,255,0.08)", margin: "0 -10px 0 14px", paddingRight: 10, borderRadius: 6 }}>
        src: <b style={{ color: "#fff" }}>url</b>(<i style={{ color: "#d4d4d8" }}>"display.woff2"</i>);
      </div>
      <div>{"}"}</div>
      <div style={{ marginTop: 12 }}>h1 {"{"} font-family: <i style={{ color: "#d4d4d8" }}>"Display"</i>; {"}"}</div>
    </div>
  );

  const pipeline = (
    <div style={{ display: "flex", alignItems: "center", gap: compact ? 8 : 12, flexWrap: "wrap" }}>
      {STAGES.map((s, i) => {
        const p = Math.max(0, Math.min(1, stage - i));
        return (
          <React.Fragment key={s}>
            <div style={{ fontFamily: theme.fonts.mono, fontSize: compact ? 14 : 16, padding: "9px 15px", borderRadius: 10, border: `1px solid rgba(255,255,255,${0.12 + p * 0.6})`, color: p > 0.5 ? "#fff" : ui.faint, background: `rgba(255,255,255,${p * 0.07})`, transform: `translateY(${(1 - p) * 6}px)` }}>
              {s}
            </div>
            {i < STAGES.length - 1 && <div style={{ color: ui.ghost, fontFamily: theme.fonts.mono }}>→</div>}
          </React.Fragment>
        );
      })}
    </div>
  );

  const specimen = (
    <div style={{ position: "relative", borderRadius: 16, background: ui.panel, border: `1px solid ${ui.line2}`, padding: compact ? "30px 36px" : "34px 48px", flex: compact ? "none" : 1, minHeight: 0, overflow: "hidden", alignSelf: compact ? undefined : "stretch" }}>
      <Label>h1 · {ok ? "Display" : "fallback"}</Label>
      <div style={{ position: "relative", marginTop: 16, height: compact ? 330 : 270 }}>
        <div style={{ position: "absolute", inset: 0, opacity: 1 - loaded, fontFamily: "Courier New, monospace", fontSize: compact ? 78 : 96, lineHeight: 1.05, color: ui.faint }}>
          Sphinx of black quartz
        </div>
        <div style={{ position: "absolute", inset: 0, opacity: loaded, transform: `translateY(${(1 - loaded) * 14}px)`, filter: `blur(${(1 - loaded) * 6}px)`, fontFamily: theme.fonts.display, fontWeight: 900, fontStyle: "italic", fontSize: compact ? 84 : 104, lineHeight: 1.02, letterSpacing: "-0.04em", color: "#fff" }}>
          Sphinx of black quartz
        </div>
      </div>
      <div style={{ display: "flex", gap: 18, fontFamily: theme.fonts.display, fontWeight: 800, fontStyle: "italic", fontSize: 40, color: ok ? "#e4e4e7" : ui.ghost, letterSpacing: "-0.02em" }}>
        {["Aa", "Gg", "Rr", "Qq", "0123"].map((g) => <span key={g}>{g}</span>)}
      </div>
    </div>
  );

  return (
    <WindowFrame width={width} height={height} title="Typography">
      <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: compact ? "column" : "row", gap: 22, padding: compact ? "26px 30px" : "30px 34px", background: ui.bg, alignItems: compact ? "stretch" : "center", justifyContent: "center" }}>
        <div style={{ width: compact ? undefined : 540, flex: "none", display: "flex", flexDirection: "column", gap: 22 }}>
          {css}
          <div>
            <Label style={{ marginBottom: 12 }}>Unpacked in the engine</Label>
            {pipeline}
          </div>
          <div style={{ fontFamily: theme.fonts.mono, fontSize: 14, letterSpacing: "0.08em", color: ui.faint }}>
            WOFF · WOFF2 → SFNT, then shaping as usual
          </div>
        </div>
        {specimen}
      </div>
    </WindowFrame>
  );
};
