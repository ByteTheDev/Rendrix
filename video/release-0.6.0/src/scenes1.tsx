import React from "react";
import { AbsoluteFill } from "remotion";
import { At, BLUE, Floor, ICE, Glint, ramp, useT } from "./fx";
import { Body, Callout, Cam2, Cursor, Head, KeyCap, Win } from "./fx2";
import { Chips, Kick, Mark, Seq, Still, center, mono } from "./parts";
import { theme } from "./theme";

export const ColdOpen: React.FC = () => {
  const t = useT();
  const lines: [string, number][] = [["Real media.", 0.8], ["Real 3D.", 2.9], ["Real documents.", 5.0]];
  const lineP = ramp(t, 6.6, 7.7, 0, 1, theme.ease.inOut);
  return (
    <AbsoluteFill>
      {lines.map(([s, a]) => {
        const vis = t >= a - 0.1 && t < a + 1.95;
        if (!vis) return null;
        const o = ramp(t, a + 1.45, a + 1.95, 1, 0);
        return (
          <div key={s} style={{ ...center, top: 440, opacity: o, transform: "scale(" + (1 + (t - a) * 0.025) + ")" }}>
            <Head lines={[s]} at={a} size={128} style={{ textAlign: "center" }} />
          </div>
        );
      })}
      <div style={{ position: "absolute", left: 960 - 520 * lineP, width: 1040 * lineP, top: 537, height: 3, background: "linear-gradient(90deg, transparent, #fff, transparent)", boxShadow: "0 0 50px 10px rgba(122,200,255,0.7)", opacity: lineP }} />
    </AbsoluteFill>
  );
};

export const Title: React.FC<{ dur: number }> = ({ dur }) => {
  const t = useT();
  const ig = ramp(t, 0.2, 1.8);
  return (
    <Cam2 dur={dur} yaw={[-6, 5]} push={[-120, 40]}>
      <Floor y={720} opacity={0.4} />
      <div style={{ ...center, top: 190, gap: 6 }}>
        <div style={{ transform: "scale(" + (0.8 + ig * 0.2) + ")", opacity: ig }}><Mark width={170} glow={ig} /></div>
        <Head lines={["RENDRIX"]} at={0.8} size={230} style={{ fontStyle: "italic", fontWeight: 900, marginTop: 18, textAlign: "center" }} />
        <div style={{ fontFamily: mono, fontSize: 84, fontWeight: 700, color: ICE, letterSpacing: "0.18em", opacity: ramp(t, 1.8, 2.8), textShadow: "0 0 40px rgba(122,200,255,0.7)" }}>0.6.0</div>
        <Body text="The release where it starts handling what breaks in the wild." at={3.0} size={32} style={{ marginTop: 22 }} />
      </div>
    </Cam2>
  );
};

const addBtn: [number, number] = [120, 93];

export const Tables: React.FC<{ dur: number }> = ({ dur }) => {
  const clicks = [2.03, 3.5, 4.97, 6.43];
  return (
    <Cam2 dur={dur} yaw={[5, -3]} pitch={[2, -1]}>
      <Floor y={830} color={BLUE} opacity={0.3} />
      <div style={{ position: "absolute", left: 110, top: 300, width: 640 }}>
        <Kick text="Documents" at={0.4} />
        <Head lines={["Tables that", "size like a", "browser."]} at={0.6} size={84} accentLast />
        <Body text="Shrink-to-fit widths and table-layout: fixed, laid out the way pages expect." at={2.0} size={28} style={{ marginTop: 30 }} />
      </div>
      <At x={800} y={190} ry={-9} at={0.2} from={[500, 200, -700]}>
        <Win w={1000} h={640} title="release-board · rendrix-runtime">
          <Seq dir="board" n={220} fps={30} start={0.8} w={1000} h={640} />
          <Callout x={720} y={330} tx={650} ty={330} text="as wide as its columns" at={7.3} />
          <Cursor path={[[0.5, 640, 520], [1.85, addBtn[0] + 6, addBtn[1] + 4], [6.9, addBtn[0] + 6, addBtn[1] + 4], [8.0, 720, 420]]} clicks={clicks} />
          <Glint at={2.2} />
        </Win>
      </At>
    </Cam2>
  );
};

export const Devtools: React.FC<{ dur: number }> = ({ dur }) => {
  const clicks = [2.95, 4.15, 5.45, 6.75];
  return (
    <Cam2 dur={dur} yaw={[-4, 4]} pitch={[1, -1.5]}>
      <Floor y={830} color="#7a4bff" opacity={0.3} />
      <div style={{ position: "absolute", left: 110, top: 300, width: 640 }}>
        <Kick text="Tooling" at={0.4} />
        <Head lines={["An inspector", "drawn by the", "engine itself."]} at={0.6} size={78} accentLast />
        <Body text="Pick an element, read its box model, computed style and live engine numbers. Ordinary DOM, only when you ask." at={2.0} size={27} style={{ marginTop: 28 }} />
        <Chips items={["--devtools", "F12"]} at={3.2} style={{ marginTop: 24 }} />
      </div>
      <At x={800} y={190} ry={-9} at={0.2} from={[500, 200, -700]}>
        <Win w={1000} h={640} title="rendrix run --devtools" glow="rgba(122,75,255,0.5)">
          <Seq dir="board" n={220} fps={30} hold={219} w={1000} h={640} />
          <Still src="dt0.png" w={1000} h={640} at={1.6} />
          <Still src="dt1.png" w={1000} h={640} at={4.3} />
          <Still src="dt2.png" w={1000} h={640} at={5.6} />
          <Still src="dt3.png" w={1000} h={640} at={6.9} />
          <KeyCap label="F12" x={440} y={290} at={0.9} />
          <Cursor path={[[0.4, 760, 540], [1.3, 640, 440], [2.4, 905, 32], [2.9, 911, 30], [3.7, 345, 285], [4.1, 340, 280], [5.1, 336, 328], [5.4, 334, 326], [6.4, 124, 96], [6.7, 122, 94], [7.6, 520, 480]]} clicks={clicks} />
          <Glint at={2.0} />
        </Win>
      </At>
    </Cam2>
  );
};
