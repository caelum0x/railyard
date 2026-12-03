import { Composition } from "remotion";
import { HeroDemo } from "./HeroDemo";

export const FPS = 30;
export const WIDTH = 1280;
export const HEIGHT = 720;
export const DURATION_IN_FRAMES = 430; // ~14.3s at 30fps

export function RemotionRoot() {
  return (
    <Composition
      id="HeroDemo"
      component={HeroDemo}
      durationInFrames={DURATION_IN_FRAMES}
      fps={FPS}
      width={WIDTH}
      height={HEIGHT}
    />
  );
}
