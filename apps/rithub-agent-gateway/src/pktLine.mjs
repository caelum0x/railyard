// Minimal git pkt-line codec -- just enough to read the ref-update
// COMMAND lines at the start of a `git-receive-pack` request (before the
// packfile) and to write a synthetic report-status reply back. Never
// parses or touches the packfile itself (the architecture's own rule,
// plans/rithub-docs/architecture/00-overview.md §3 "agent-gateway" row:
// "the proxy only inspects refs ... it never re-implements pack-writing
// or quarantine" -- here extended to "or rewrite it blind"). Reference:
// git's own Documentation/technical/pack-protocol.txt / protocol-common.txt.
export const FLUSH_PKT = Buffer.from("0000", "ascii");
const MAX_HEADER_BYTES = 1_000_000; // generous for even thousands of ref commands; a real push to one ref is a few hundred bytes

export function encodePktLine(payloadBuf) {
  const len = payloadBuf.length + 4;
  if (len > 0xffff) throw new Error("pkt-line payload too large");
  return Buffer.concat([Buffer.from(len.toString(16).padStart(4, "0"), "ascii"), payloadBuf]);
}

/** Attempts to parse ref-update command pkt-lines out of `buf` (everything
 * read from the request so far). Returns `null` if the flush pkt (`0000`)
 * hasn't been seen yet (caller should read more and retry) or
 * `{ commands, headerLength }` once it has -- `headerLength` is exactly
 * how many bytes of `buf` were the header (including the flush), so
 * `buf.subarray(headerLength)` is the first chunk of real pack data.
 * Throws on a structurally invalid pkt-line stream (not on "need more
 * bytes", which is the `null` case) or once MAX_HEADER_BYTES is exceeded
 * without a flush -- a real push never gets anywhere close to that. */
export function tryParseReceivePackHeader(buf) {
  if (buf.length > MAX_HEADER_BYTES) throw new Error("ref-update header exceeded the sanity cap without a flush pkt");
  let offset = 0;
  const commands = [];
  for (;;) {
    if (buf.length - offset < 4) return null;
    const lenHex = buf.toString("ascii", offset, offset + 4);
    if (lenHex === "0000") return { commands, headerLength: offset + 4 };
    const len = parseInt(lenHex, 16);
    if (!Number.isFinite(len) || len < 4 || len > 0xffff) throw new Error(`invalid pkt-line length "${lenHex}"`);
    if (buf.length - offset < len) return null;
    const payload = buf.subarray(offset + 4, offset + len);
    offset += len;
    const nul = payload.indexOf(0);
    const head = (nul >= 0 ? payload.subarray(0, nul) : payload).toString("utf8").replace(/\n$/, "");
    const caps = nul >= 0 ? payload.subarray(nul + 1).toString("utf8") : "";
    const [oldrev, newrev, ref] = head.split(" ");
    if (!oldrev || !newrev || !ref) throw new Error(`malformed ref-update command "${head}"`);
    commands.push({ oldrev, newrev, ref, caps });
    if (commands.length > 5000) throw new Error("too many ref-update commands in one push");
  }
}

export function isAllZero(sha) {
  return /^0+$/.test(sha);
}

/** Builds a synthetic `git-receive-pack` result the server itself decided
 * on (never a byte of the engine's own real response) -- used only for the
 * held-ref branch, where the real target ref was never actually touched.
 *
 * The report-status payload ("unpack ok\n", "ok/ng <ref> ...\n", flush) is
 * ALWAYS its own pkt-line-framed stream first (`inner` below) -- that part
 * is identical whether or not side-band is in effect. When the client
 * advertised `side-band-64k` (the common case for a real `git push`),
 * that whole already-framed `inner` stream is treated as an opaque byte
 * blob and sent as band 1's payload inside ONE outer pkt-line (band byte
 * `0x01` + `inner`), terminated by an outer flush -- it is NOT "one pkt-
 * line per status line, each prefixed with the band byte" (the bug this
 * comment replaces: that sends e.g. `\x01unpack ok\n` with no length
 * prefix on the inner "unpack ok\n" itself, which git's status parser
 * then fails to read with "protocol error: bad line length character",
 * confirmed live against a real `git push` client, 2026-12-01). */
export function buildReceivePackResult({ refResults, sideband }) {
  const lines = ["unpack ok\n", ...refResults.map(({ ref, ok, message }) => (ok ? `ok ${ref}\n` : `ng ${ref} ${message}\n`))];
  const inner = Buffer.concat([...lines.map((text) => encodePktLine(Buffer.from(text, "utf8"))), FLUSH_PKT]);
  if (!sideband) return inner;
  return Buffer.concat([encodePktLine(Buffer.concat([Buffer.from([0x01]), inner])), FLUSH_PKT]);
}
