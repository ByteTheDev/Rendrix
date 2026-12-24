import React from "react";
import { Composition } from "remotion";
import { Short } from "./Short";

/** 30.5 s vertical explainer. The last frame flows into the first, so it loops. */
export const Root: React.FC = () => (
  <Composition id="Short" component={Short} durationInFrames={1830} fps={60} width={1080} height={1920} />
);
