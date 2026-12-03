# Attribution

The Remotion components in `src/components/snap-cn/` (`phone-frame.tsx`,
`text-reveal.tsx`) and their shared design-system lib in `src/lib/snap-cn-ui/`
are copied, with import paths adjusted to this project's layout, from the
[shadcn-labs/snapcn](https://github.com/shadcn-labs/snapcn) registry
(`@snapcn/phone-frame`, `@snapcn/text-reveal`, `@snapcn/snap-cn-ui`), per its
"own your code" (shadcn-style) distribution model.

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

Source files copied (unmodified apart from the `@/lib/snap-cn-ui` import
path, which was rewritten to a relative path to match this project's
structure — no logic changes):

- `registry/snap-cn/phone-frame/index.tsx` → `src/components/snap-cn/phone-frame.tsx`
- `registry/snap-cn/text-reveal/index.tsx` → `src/components/snap-cn/text-reveal.tsx`
- `registry/snap-cn-ui/{color,fonts,index,item,motion,theme,timeline,types}.{ts,tsx}` → `src/lib/snap-cn-ui/`

The `profile-feed-capture.mp4` asset composited into the phone-frame's screen
is our own screen recording of the live Ritgram product
(`ritgram.rithub.dev`), not part of snapcn.
