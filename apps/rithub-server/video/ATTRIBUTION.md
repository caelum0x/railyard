# Attribution

The Remotion components in `src/components/snap-cn/` (`terminal-simulator.tsx`,
`text-reveal.tsx`) and their shared design-system lib in `src/lib/snap-cn-ui/`
are copied, with import paths adjusted to this project's layout, from the
[shadcn-labs/snapcn](https://github.com/shadcn-labs/snapcn) registry
(`@snapcn/terminal-simulator`, `@snapcn/text-reveal`, `@snapcn/snap-cn-ui`),
per its "own your code" (shadcn-style) distribution model. Same pattern
already used for `apps/ritgram/video` (see that project's own
`ATTRIBUTION.md`).

snapcn is MIT-licensed:

```
MIT License

Copyright (c) 2026 Sri Nath (snap-cn)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

Source files copied:

- `registry/snap-cn/terminal-simulator/index.tsx` → `src/components/snap-cn/terminal-simulator.tsx`
  (only import-path change: `@/lib/snap-cn-ui` → the relative
  `../../lib/snap-cn-ui`, no logic changes)
- `registry/snap-cn/text-reveal/index.tsx` → `src/components/snap-cn/text-reveal.tsx`
  (copied unmodified from `apps/ritgram/video`'s already-adapted version —
  same relative-import fix already applied there)
- `registry/snap-cn-ui/{color,fonts,index,item,motion,theme,timeline,types}.{ts,tsx}` → `src/lib/snap-cn-ui/`
  (copied unmodified from `apps/ritgram/video`)

All on-screen command names, flags and output shapes in `HeroDemo.tsx` are
real: taken from `packages/rithub-cli`'s own README and source
(`src/cli.mjs`'s usage text, `src/search.mjs`'s real `/code-search` response
shape) — nothing invented. No screen capture or product footage is used;
this clip is 100% code-rendered typography and terminal simulation.
