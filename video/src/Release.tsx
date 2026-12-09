import React from "react";
import { AbsoluteFill, Audio, Sequence, staticFile, useVideoConfig } from "remotion";
import tl from "./timeline.json";
import { Impacts, Lens, Space } from "./fx";
import { AudioScene, ColdOpen, FloatScene, FontScene, FormScene, Montage, Outro, Statement, Title } from "./scenes";

const scenes: React.FC<{ dur: number }>[] = [ColdOpen, Title, AudioScene, FontScene, FloatScene, FormScene, Montage, Statement, Outro];

export const Release: React.FC = () => {
  const { fps } = useVideoConfig();
  return (
    <AbsoluteFill style={{ background: "#000" }}>
      <Space />
      {scenes.map((S, i) => {
        const start = tl.starts[i]!;
        const end = tl.starts[i + 1] ?? tl.total;
        const from = Math.round(start * fps);
        return (
          <Sequence key={i} from={from} durationInFrames={Math.round(end * fps) - from}>
            <S dur={end - start} />
          </Sequence>
        );
      })}
      <Impacts />
      <Lens />
      <Audio src={staticFile("audio/score.wav")} />
    </AbsoluteFill>
  );
};
