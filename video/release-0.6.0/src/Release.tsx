import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useVideoConfig } from "remotion";
import tl from "./timeline.json";
import { Lens, Space, SpeedCtx } from "./fx";
import { SoftCuts } from "./fx2";
import { ColdOpen, Devtools, Tables, Title } from "./scenes1";
import { Media, Numbers, Outro, Release as Eng, Statement, ThreeD } from "./scenes2";

const SPEED = 1.25;
const scenes: React.FC<{ dur: number }>[] = [ColdOpen, Title, Tables, Devtools, ThreeD, Media, Eng, Numbers, Statement, Outro];

export const Release: React.FC = () => {
  const { fps } = useVideoConfig();
  return (
    <AbsoluteFill style={{ background: "#000" }}>
      <Space />
      {scenes.map((S, i) => {
        const start = tl.starts[i]!;
        const end = tl.starts[i + 1] ?? tl.total;
        const from = Math.round(start * fps);
        return <Sequence key={i} from={from} durationInFrames={Math.round(end * fps) - from}><SpeedCtx.Provider value={SPEED}><S dur={(end - start) * SPEED} /></SpeedCtx.Provider></Sequence>;
      })}
      <SoftCuts />
      <Lens />
      <Audio src={staticFile("audio/score.wav")} />
    </AbsoluteFill>
  );
};
