import { Composition } from "remotion";
import { ProfileFeedDemo } from "./ProfileFeedDemo";

export const FPS = 30;
export const DURATION_IN_FRAMES = 390; // 13s at 30fps

export function RemotionRoot() {
  return (
    <Composition
      id="ProfileFeedDemo"
      component={ProfileFeedDemo}
      durationInFrames={DURATION_IN_FRAMES}
      fps={FPS}
      width={1080}
      height={1920}
    />
  );
}
