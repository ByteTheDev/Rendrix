import React from "react";
import { interpolate, spring } from "remotion";
import { theme } from "../theme";
import { Label, MockProps, WindowFrame, ui } from "./ui";

const MSG = "Please fill out this field.";
const CLICK = 16;
const BUBBLE = 20;

export const FormApp: React.FC<MockProps> = ({ width, height, f, compact }) => {
  const bubble = spring({ frame: f - BUBBLE, fps: 30, config: { damping: 15, stiffness: 190, mass: 0.7 } });
  const bp = Math.max(0, Math.min(1, bubble));
  const press = interpolate(f, [CLICK - 4, CLICK, CLICK + 5], [1, 0.95, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp" });
  const treeP = interpolate(f, [BUBBLE + 2, BUBBLE + 14], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: theme.ease.out });
  const bad = f >= BUBBLE;
  const fieldW = compact ? 760 : 620;

  const form = (
    <div style={{ width: fieldW, position: "relative" }}>
      <Label>Create account</Label>
      <div style={{ fontSize: compact ? 48 : 46, fontWeight: 800, letterSpacing: "-0.035em", margin: "10px 0 34px" }}>Join the beta</div>
      <label style={{ fontSize: 16, color: ui.dim }}>Email</label>
      <div style={{ position: "relative", marginTop: 8 }}>
        <div style={{ height: 64, borderRadius: 12, background: ui.panel, border: `1.5px solid ${bad ? "rgba(255,255,255,0.85)" : ui.line2}`, boxShadow: bad ? "0 0 0 4px rgba(255,255,255,0.08)" : "none", display: "flex", alignItems: "center", padding: "0 18px", fontSize: 22, color: ui.faint }}>
          you@example.com
        </div>
        {bp > 0.001 && (
          <div style={{ position: "absolute", left: 22, top: 64 + 14, opacity: Math.min(1, bp * 1.4), transform: `translateY(${(1 - bp) * -10}px) scale(${0.94 + bp * 0.06})`, transformOrigin: "30px 0" }}>
            <div style={{ position: "absolute", left: 18, top: -8, width: 16, height: 16, background: "#fff", transform: "rotate(45deg)", borderRadius: 3 }} />
            <div style={{ position: "relative", background: "#fff", color: "#0b0b0d", borderRadius: 10, padding: "13px 18px", fontSize: compact ? 22 : 22, fontWeight: 600, whiteSpace: "nowrap", boxShadow: "0 24px 50px -10px rgba(0,0,0,0.8)", display: "flex", alignItems: "center", gap: 12 }}>
              <div style={{ width: 22, height: 22, borderRadius: 11, background: "#0b0b0d", color: "#fff", fontSize: 14, fontWeight: 800, display: "flex", alignItems: "center", justifyContent: "center" }}>!</div>
              {MSG}
            </div>
          </div>
        )}
      </div>
      <div style={{ marginTop: 100, transition: "none" }}>
        <div style={{ display: "inline-flex", height: 54, padding: "0 30px", alignItems: "center", borderRadius: 12, background: "#fff", color: "#000", fontWeight: 700, fontSize: 19, transform: `scale(${press})` }}>
          Create account
        </div>
      </div>
    </div>
  );

  const tree = (
    <div style={{ flex: compact ? "none" : 1, minWidth: 0, borderRadius: 14, background: ui.panel, border: `1px solid ${ui.line2}`, padding: "22px 26px", alignSelf: compact ? "stretch" : "center", fontFamily: theme.fonts.mono }}>
      <Label style={{ marginBottom: 14 }}>Accessibility tree</Label>
      {[
        { d: 0, role: "form", name: "Create account", hot: false },
        { d: 1, role: "textbox", name: "Email", hot: false, extra: "required" },
        { d: 1, role: "button", name: "Create account", hot: false },
      ].map((n, i) => (
        <div key={i} style={{ paddingLeft: n.d * 26, fontSize: 20, lineHeight: 1.9, color: ui.dim }}>
          <span style={{ color: ui.faint }}>{n.role}</span> "{n.name}"{n.extra ? <span style={{ color: ui.faint }}> · {n.extra}</span> : null}
        </div>
      ))}
      <div style={{ paddingLeft: 26, fontSize: 20, lineHeight: 1.6, color: "#fff", opacity: treeP, transform: `translateX(${(1 - treeP) * 14}px)`, background: "rgba(255,255,255,0.1)", margin: "4px -10px 0 16px", padding: "8px 10px 8px 10px", borderRadius: 8, border: "1px solid rgba(255,255,255,0.4)" }}>
        <b>alert</b> "{MSG}"
      </div>
      <div style={{ marginTop: 22, fontSize: 13.5, letterSpacing: "0.08em", color: ui.faint, lineHeight: 1.6, opacity: treeP }}>
        drawn by the engine. mirrored for screen readers.
      </div>
    </div>
  );

  return (
    <WindowFrame width={width} height={height} title="Sign up">
      <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: compact ? "column" : "row", gap: compact ? 40 : 56, background: ui.bg, padding: compact ? "50px 64px" : "56px 72px", alignItems: compact ? "stretch" : "center", justifyContent: "center" }}>
        {form}
        {tree}
      </div>
    </WindowFrame>
  );
};
