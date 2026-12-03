// HeroDemo — rithub.dev homepage hero clip.
// Composes two components ported from shadcn-labs/snapcn (MIT, see
// ATTRIBUTION.md): TerminalSimulator (camera-flythrough terminal demo) and
// TextReveal (text-reveal). Entirely code-rendered — no screen capture, no
// stock footage, no AI-generated imagery.
//
// The command names, flags and output strings below are real: taken from
// `packages/rithub-cli`'s own README (`npm i -g @recoder.xyz/rithub`,
// `rit login`, `rit push`) and its source's literal output strings
// (`src/cli.mjs`'s `Logged in as ${username} on ${apiUrl}.`, `Created
// ${owner}/${repo} on Rithub.`, `Pushed ${branch} -> ${html_url}`; and
// `src/cli-work.mjs`'s `rit search code` hit format `${repo}:${path}:${line}:
// ${text}`). No invented flags.
import { AbsoluteFill, Sequence } from "remotion";
import {
  TerminalSimulator,
  type TerminalLine,
} from "./components/snap-cn/terminal-simulator";
import { TextReveal } from "./components/snap-cn/text-reveal";

const DARK_BG = "#07080b";

// Real `rit` output, in order: sign in, push (creates the repo on Rithub if
// it's missing, then pushes), then a code search against the just-pushed
// repo. Every string here is a real literal from the CLI's own source
// (see the file header) with plausible, clearly-example account/repo names
// (`caelum0x`, `my-app`) — not a real customer's data.
const LINES: TerminalLine[] = [
  { text: "$ rit login", type: "command", delay: 0 },
  {
    text: "Logged in as caelum0x on https://rithub.dev.",
    type: "success",
    delay: 10,
    pause: 14,
  },
  { text: "$ rit push", type: "command", delay: 14 },
  {
    text: "Created caelum0x/my-app on Rithub.",
    type: "success",
    delay: 10,
    pause: 14,
  },
  {
    text: "Pushed main -> https://rithub.dev/caelum0x/my-app",
    type: "success",
    delay: 6,
    pause: 14,
  },
  {
    text: "$ rit search code TODO --repo caelum0x/my-app",
    type: "command",
    delay: 14,
  },
  {
    text: "my-app:src/index.mjs:42: // TODO retry on 429",
    type: "success",
    delay: 10,
    pause: 14,
  },
];

const TERMINAL_FRAMES = 360;
const TAGLINE_FRAMES = 70;

export function HeroDemo() {
  return (
    <AbsoluteFill style={{ backgroundColor: DARK_BG }}>
      <Sequence durationInFrames={TERMINAL_FRAMES}>
        <TerminalSimulator
          intro="import your repos. keep your history."
          command="npm i -g @recoder.xyz/rithub"
          lines={LINES}
          mode="dark"
          fontSize={19}
        />
      </Sequence>

      <Sequence from={TERMINAL_FRAMES} durationInFrames={TAGLINE_FRAMES}>
        <AbsoluteFill style={{ alignItems: "center", justifyContent: "center" }}>
          <TextReveal
            text="The GitHub alternative, hosted."
            fontSize={48}
            mode="dark"
          />
        </AbsoluteFill>
      </Sequence>
    </AbsoluteFill>
  );
}
