import React from "react";
import { theme, VERSION } from "../theme";

/** Hairline pill carrying the release number. */
export const VersionPill: React.FC<{ size?: number; style?: React.CSSProperties }> = ({ size = 26, style }) => (
  <div
    style={{
      fontFamily: theme.fonts.mono,
      fontSize: size,
      fontWeight: 500,
      letterSpacing: "0.18em",
      color: theme.colors.text,
      border: "1px solid rgba(255,255,255,0.5)",
      borderRadius: 999,
      padding: `${size * 0.3}px ${size * 0.95}px`,
      background: "rgba(255,255,255,0.05)",
      boxShadow: "0 0 40px rgba(255,255,255,0.08)",
      ...style,
    }}
  >
    {VERSION}
  </div>
);
