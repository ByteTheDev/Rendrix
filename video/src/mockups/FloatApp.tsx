import React from "react";
import { interpolate } from "remotion";
import { theme } from "../theme";
import { Label, MockProps, WindowFrame, ui } from "./ui";

const COPY =
  "Text now flows around floats. Line boxes shorten beside a floated box, then return to the full width as soon as they clear it. Stack several floats and each band narrows in turn, and the block grows to fit what flows beside them. Layout is Rendrix's own, written for exactly this.";

export const FloatApp: React.FC<MockProps> = ({ width, height, f, compact }) => {
  const FLIP = 38;
  const right = f >= FLIP;
  const grow = interpolate(f, [4, 26], [0.55, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.inOut });
  const fw = (compact ? 300 : 320) * grow;
  const fh = (compact ? 280 : 230) * grow;
  const fs = compact ? 40 : 32;
  const lh = 1.55;
  const colW = compact ? width - 120 : 900;
  const tag = interpolate(f, [FLIP - 4, FLIP + 4], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  const edgeP = interpolate(f, [24, 36], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });

  return (
    <WindowFrame width={width} height={height} title="Article">
      <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: compact ? "column" : "row", background: ui.bg, padding: compact ? "34px 60px" : "30px 64px", gap: 44, alignItems: compact ? "stretch" : "center", justifyContent: compact ? "center" : undefined }}>
        <div style={{ width: colW, flex: "none", position: "relative" }}>
          <Label>Layout</Label>
          <div style={{ fontSize: compact ? 58 : 46, fontWeight: 800, letterSpacing: "-0.035em", lineHeight: 1.02, margin: "12px 0 22px" }}>Flow around the float</div>
          <div style={{ position: "relative" }}>
            <div
              style={{
                float: right ? "right" : "left",
                width: fw,
                height: fh,
                margin: right ? "6px 0 14px 26px" : "6px 26px 14px 0",
                borderRadius: 14,
                border: "1px solid rgba(255,255,255,0.55)",
                background: "linear-gradient(135deg, rgba(255,255,255,0.2), rgba(255,255,255,0.04))",
                display: "flex",
                alignItems: "flex-end",
                padding: 14,
                boxSizing: "border-box",
                fontFamily: theme.fonts.mono,
                fontSize: 14,
                color: "#fff",
                letterSpacing: "0.06em",
              }}
            >
              float: {right ? "right" : "left"}
            </div>
            <div style={{ fontSize: fs, lineHeight: lh, color: ui.dim, fontWeight: 400 }}>{COPY}</div>
          </div>
        </div>
        {!compact && (
          <div style={{ flex: 1, display: "flex", flexDirection: "column", gap: 18 }}>
            {[
              ["beside the float", "lines shorten", edgeP],
              ["below it", "full width again", edgeP],
            ].map(([a, b, p], i) => (
              <div key={a as string} style={{ opacity: p as number, transform: `translateX(${(1 - (p as number)) * 16}px)`, borderLeft: "2px solid rgba(255,255,255,0.5)", paddingLeft: 18 }}>
                <div style={{ fontFamily: theme.fonts.mono, fontSize: 14, letterSpacing: "0.16em", color: ui.faint, textTransform: "uppercase" }}>{a as string}</div>
                <div style={{ fontSize: 28, fontWeight: 700, letterSpacing: "-0.02em", color: i === 0 ? "#fff" : ui.dim, marginTop: 4 }}>{b as string}</div>
              </div>
            ))}
            <div style={{ marginTop: 14, fontFamily: theme.fonts.mono, fontSize: 15, color: ui.dim, opacity: tag, lineHeight: 1.8 }}>
              <div><span style={{ color: ui.faint }}>.card {"{"}</span> float: <b style={{ color: "#fff" }}>{right ? "right" : "left"}</b>; <span style={{ color: ui.faint }}>{"}"}</span></div>
            </div>
          </div>
        )}
      </div>
    </WindowFrame>
  );
};
