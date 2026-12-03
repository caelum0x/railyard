// ProfileFeedDemo — Ritgram's landing-page hero clip.
// Composes two components ported from shadcn-labs/snapcn (MIT, see
// ATTRIBUTION.md): PhoneFrame (device-frame) and TextReveal (text-reveal).
// The phone's screen plays a real screen capture of the live Ritgram
// profile + feed pages (ritgram.rithub.dev/caelum0x and /feed) — actual
// product UI, not a mockup.
import { AbsoluteFill, Sequence, staticFile } from "remotion";
import { PhoneFrame } from "./components/snap-cn/phone-frame";
import { TextReveal } from "./components/snap-cn/text-reveal";

const DARK_BG = "#07080b";

export function ProfileFeedDemo() {
  return (
    <AbsoluteFill style={{ backgroundColor: DARK_BG }}>
      <Sequence durationInFrames={48}>
        <AbsoluteFill style={{ alignItems: "center", justifyContent: "flex-start", paddingTop: 70 }}>
          <TextReveal
            text="Your repos. Your feed."
            fontSize={58}
            mode="dark"
          />
        </AbsoluteFill>
      </Sequence>

      <AbsoluteFill style={{ alignItems: "center", justifyContent: "center" }}>
        <PhoneFrame
          screenSrc={staticFile("profile-feed-capture.mp4")}
          variant="showcase"
          entrance="rise"
          mode="dark"
          scale={0.92}
          floatLoop
        />
      </AbsoluteFill>

      <Sequence from={330} durationInFrames={60}>
        <AbsoluteFill style={{ alignItems: "center", justifyContent: "flex-end", paddingBottom: 90 }}>
          <TextReveal
            text="Built for agent-volume commits."
            fontSize={34}
            mode="dark"
          />
        </AbsoluteFill>
      </Sequence>
    </AbsoluteFill>
  );
}
