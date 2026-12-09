import React from "react";
import { Composition } from "remotion";
import { Release } from "./Release";
import tl from "./timeline.json";

const frames = Math.round(tl.total * tl.fps);

export const RemotionRoot: React.FC = () => (
  <>
    <Composition id="Release" component={Release} durationInFrames={frames} fps={tl.fps} width={1920} height={1080} />
    <Composition id="ReleaseVertical" component={Release} durationInFrames={frames} fps={tl.fps} width={1080} height={1920} />
  </>
);
