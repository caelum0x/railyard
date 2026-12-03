// RIT-LEG: a small, pure-stdlib git packfile reader. Exists for exactly one
// reason -- apps/rithub-agent-gateway/bin/start.mjs's own header comment
// says "the packfile itself is never parsed or modified" (true before this
// file existed: the gateway only ever reads the pktLine ref-update header,
// then relays the raw packfile bytes untouched). agentDocScanner.mjs needs
// the actual post-push CONTENT of a few root-level files (AGENTS.md,
// CLAUDE.md, .mcp.json) to scan for secrets before the push lands --
// that content lives inside the packfile's commit/tree/blob objects, so
// this is the minimum real parser needed to get it, without shelling out
// to `git` (the agent-gateway process has no filesystem access to the
// engine's repo storage -- see plans/railyard.md RIT-LEG entry) and
// without a new npm dependency.
//
// What it resolves: whole (non-delta) commit/tree/blob objects, and
// OFS_DELTA/REF_DELTA chains where the base object is ALSO in this same
// pack. What it does NOT resolve on its own: a REF_DELTA whose base
// object lives only on the server (a genuinely "thin" pack) -- the
// overwhelming common case for this (new repo, new file, or a markdown
// file too small/first-of-its-kind for git to bother deltifying) never
// hits this, but when it does, the caller (agentDocScanner.mjs) is given
// the unresolved base sha and can supply it via `knownBases` (fetched over
// the engine's own REST raw-content API) before calling again -- see that
// file's `resolveWatchedFiles`.
//
// Deliberately narrow: this is not a general-purpose pack/clone library.
// It builds one in-memory map of every object in ONE push's packfile
// (always small -- a few files, not a repo's full history) and nothing
// else; it is never used to rewrite, write, or persist a pack.
import zlib from "node:zlib";
import { createHash } from "node:crypto";

export const OBJ_COMMIT = 1;
export const OBJ_TREE = 2;
export const OBJ_BLOB = 3;
export const OBJ_TAG = 4;
export const OBJ_OFS_DELTA = 6;
export const OBJ_REF_DELTA = 7;

const TYPE_NAME = { 1: "commit", 2: "tree", 3: "blob", 4: "tag" };

/** Inflates exactly one zlib (RFC1950) stream starting at `buf`'s first
 * byte, returning the decompressed bytes AND how many bytes of `buf` were
 * actually consumed -- `buf` is expected to have more object data after
 * the stream ends (the rest of the packfile), which is exactly the case
 * `inflate.bytesWritten` is documented to report accurately for ("bytes
 * written to the engine" == compressed bytes actually consumed up to
 * Z_STREAM_END, not the full length handed to `.end()`), verified
 * empirically before writing this file: concatenating two independent
 * zlib streams and inflating the combined buffer in one call reports
 * `bytesWritten` equal to only the first stream's compressed length. */
function inflateOneObject(buf) {
  return new Promise((resolve, reject) => {
    const inflate = zlib.createInflate();
    const chunks = [];
    let settled = false;
    inflate.on("data", (c) => chunks.push(c));
    inflate.on("error", (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    });
    inflate.on("end", () => {
      if (settled) return;
      settled = true;
      resolve({ output: Buffer.concat(chunks), bytesConsumed: inflate.bytesWritten });
    });
    inflate.end(buf);
  });
}

/** Git's loose-object SHA-1: sha1(`${type} ${byteLength}\0` + data). Used
 * to identify every resolved object so REF_DELTA bases and tree/commit
 * lookups (both reference objects by this exact hash) can be matched. */
export function gitObjectSha(typeName, data) {
  const header = Buffer.from(`${typeName} ${data.length}\0`, "utf8");
  return createHash("sha1").update(header).update(data).digest("hex");
}

function readTypeAndSize(buf, pos) {
  let byte = buf[pos++];
  const type = (byte >> 4) & 0x07;
  let size = byte & 0x0f;
  let shift = 4;
  while (byte & 0x80) {
    byte = buf[pos++];
    size |= (byte & 0x7f) << shift;
    shift += 7;
  }
  return { type, size, pos };
}

function readOfsDeltaOffset(buf, pos) {
  let byte = buf[pos++];
  let offset = byte & 0x7f;
  while (byte & 0x80) {
    byte = buf[pos++];
    offset = ((offset + 1) << 7) | (byte & 0x7f);
  }
  return { offset, pos };
}

function readDeltaVarint(buf, pos) {
  let result = 0;
  let shift = 0;
  let byte;
  do {
    byte = buf[pos++];
    result |= (byte & 0x7f) << shift;
    shift += 7;
  } while (byte & 0x80);
  return { value: result, pos };
}

/** Applies one git pack delta (the standard copy/insert instruction
 * stream used by both OFS_DELTA and REF_DELTA) against `base`, producing
 * the full reconstructed object content. */
export function applyDelta(base, delta) {
  let pos = 0;
  const srcLen = readDeltaVarint(delta, pos);
  pos = srcLen.pos;
  const dstLen = readDeltaVarint(delta, pos);
  pos = dstLen.pos;
  if (srcLen.value !== base.length) {
    throw new Error(`delta source length mismatch: expected ${srcLen.value}, base is ${base.length}`);
  }
  const out = Buffer.alloc(dstLen.value);
  let outPos = 0;
  while (pos < delta.length) {
    const op = delta[pos++];
    if (op & 0x80) {
      let copyOffset = 0;
      let copySize = 0;
      if (op & 0x01) copyOffset |= delta[pos++];
      if (op & 0x02) copyOffset |= delta[pos++] << 8;
      if (op & 0x04) copyOffset |= delta[pos++] << 16;
      if (op & 0x08) copyOffset |= delta[pos++] << 24;
      if (op & 0x10) copySize |= delta[pos++];
      if (op & 0x20) copySize |= delta[pos++] << 8;
      if (op & 0x40) copySize |= delta[pos++] << 16;
      if (copySize === 0) copySize = 0x10000;
      base.copy(out, outPos, copyOffset, copyOffset + copySize);
      outPos += copySize;
    } else if (op !== 0) {
      delta.copy(out, outPos, pos, pos + op);
      pos += op;
      outPos += op;
    } else {
      throw new Error("invalid delta opcode 0x00");
    }
  }
  return out;
}

/**
 * Parses a full receive-pack packfile (the "PACK" magic through the last
 * object -- the caller strips the trailing 20-byte pack checksum itself,
 * though this reader tolerates it being present since it simply stops
 * once `numObjects` entries have been read). Returns:
 *   - `bySha`: Map<sha, { type: 'commit'|'tree'|'blob'|'tag', data: Buffer }>
 *     for every object this reader could resolve on its own.
 *   - `unresolvedRefDeltas`: Array<{ baseSha: string }> -- REF_DELTA
 *     entries whose base object was not found inside this pack (true thin
 *     deltas). The caller can supply those exact base shas' content via
 *     `knownBases` and re-run `resolveRemaining` to finish them.
 */
export async function parsePackObjects(packBuffer, { knownBases = new Map(), resolveExternalBase = null } = {}) {
  if (packBuffer.length < 12 || packBuffer.toString("ascii", 0, 4) !== "PACK") {
    throw new Error("not a valid packfile (missing PACK magic)");
  }
  const numObjects = packBuffer.readUInt32BE(8);
  const entries = []; // { pos, type, rawType, data (delta instrs or whole content), ofsBaseAbsPos, refBaseSha }
  let pos = 12;
  for (let i = 0; i < numObjects; i++) {
    const headerStart = pos;
    const { type, pos: afterHeader } = readTypeAndSize(packBuffer, pos);
    pos = afterHeader;
    let ofsBaseAbsPos = null;
    let refBaseSha = null;
    if (type === OBJ_OFS_DELTA) {
      const { offset, pos: afterOfs } = readOfsDeltaOffset(packBuffer, pos);
      pos = afterOfs;
      ofsBaseAbsPos = headerStart - offset;
    } else if (type === OBJ_REF_DELTA) {
      refBaseSha = packBuffer.subarray(pos, pos + 20).toString("hex");
      pos += 20;
    }
    const { output, bytesConsumed } = await inflateOneObject(packBuffer.subarray(pos));
    entries.push({ pos: headerStart, type, data: output, ofsBaseAbsPos, refBaseSha });
    pos += bytesConsumed;
  }

  const byPos = new Map(entries.map((e) => [e.pos, e]));
  const bySha = new Map();
  for (const [sha, data] of knownBases) bySha.set(sha, data);

  const unresolved = new Set(entries);
  // Fixpoint resolution: whole objects resolve immediately; OFS_DELTA
  // resolves as soon as the object at its base *position* has resolved
  // (position is known up front, no sha needed); REF_DELTA resolves as
  // soon as its base *sha* appears in `bySha` (either another object this
  // same loop already resolved, or a sha the caller pre-supplied via
  // `knownBases`). Loops until a full pass makes no more progress.
  let progressed = true;
  while (progressed && unresolved.size > 0) {
    progressed = false;
    for (const entry of [...unresolved]) {
      let resolved = null;
      if (entry.type === OBJ_COMMIT || entry.type === OBJ_TREE || entry.type === OBJ_BLOB || entry.type === OBJ_TAG) {
        resolved = { type: TYPE_NAME[entry.type], data: entry.data };
      } else if (entry.type === OBJ_OFS_DELTA) {
        const base = byPos.get(entry.ofsBaseAbsPos);
        if (base && base.resolved) resolved = { type: base.resolved.type, data: applyDelta(base.resolved.data, entry.data) };
      } else if (entry.type === OBJ_REF_DELTA) {
        const base = bySha.get(entry.refBaseSha);
        if (base) resolved = { type: base.type, data: applyDelta(base.data, entry.data) };
      }
      if (resolved) {
        entry.resolved = resolved;
        const sha = gitObjectSha(resolved.type, resolved.data);
        bySha.set(sha, resolved);
        unresolved.delete(entry);
        progressed = true;
      }
    }
  }

  // Second phase: a REF_DELTA whose base object is NOT in this pack at all
  // -- a genuinely thin delta against something the pushing client
  // believes the server already has. `resolveExternalBase` (supplied by
  // the caller, e.g. agentDocScanner.mjs's docker-exec-by-sha lookup) is
  // given each such base sha; anything it finds is folded back into
  // `bySha` and the SAME fixpoint loop above runs again, since resolving
  // one external base can unlock an OFS_DELTA or another REF_DELTA that
  // was chained on top of it. Loops until neither phase makes progress.
  if (resolveExternalBase) {
    let madeExternalProgress = true;
    while (madeExternalProgress && unresolved.size > 0) {
      madeExternalProgress = false;
      const neededBases = new Set([...unresolved].filter((e) => e.type === OBJ_REF_DELTA).map((e) => e.refBaseSha));
      for (const baseSha of neededBases) {
        if (bySha.has(baseSha)) continue;
        const external = await resolveExternalBase(baseSha);
        if (external) {
          bySha.set(baseSha, external);
          madeExternalProgress = true;
        }
      }
      if (!madeExternalProgress) break;
      // Re-run the in-pack fixpoint now that one or more external bases
      // landed in `bySha` -- identical logic to the loop above, just
      // reachable again for whatever newly becomes resolvable.
      let progressedAgain = true;
      while (progressedAgain) {
        progressedAgain = false;
        for (const entry of [...unresolved]) {
          let resolved = null;
          if (entry.type === OBJ_OFS_DELTA) {
            const base = byPos.get(entry.ofsBaseAbsPos);
            if (base && base.resolved) resolved = { type: base.resolved.type, data: applyDelta(base.resolved.data, entry.data) };
          } else if (entry.type === OBJ_REF_DELTA) {
            const base = bySha.get(entry.refBaseSha);
            if (base) resolved = { type: base.type, data: applyDelta(base.data, entry.data) };
          }
          if (resolved) {
            entry.resolved = resolved;
            const sha = gitObjectSha(resolved.type, resolved.data);
            bySha.set(sha, resolved);
            unresolved.delete(entry);
            progressedAgain = true;
            madeExternalProgress = true;
          }
        }
      }
    }
  }

  const unresolvedRefDeltas = [...unresolved]
    .filter((e) => e.type === OBJ_REF_DELTA)
    .map((e) => ({ baseSha: e.refBaseSha }));

  return { bySha, unresolvedRefDeltas };
}

/** Parses a `commit` object's body just enough to pull out its tree sha
 * (the first line is always `tree <sha>`, per the git object format). */
export function commitTreeSha(commitData) {
  const text = commitData.toString("utf8", 0, Math.min(commitData.length, 200));
  const m = /^tree ([0-9a-f]{40})/.exec(text);
  return m ? m[1] : null;
}

/** Parses a `tree` object's entries: repeated `<mode> <name>\0<20-byte sha>`.
 * Returns a Map<name, sha-hex> for the ONE level this tree represents
 * (root-level lookup only -- AGENTS.md/CLAUDE.md/.mcp.json are always
 * root files, so this reader never needs to recurse into subdirectories). */
export function parseTreeEntries(treeData) {
  const out = new Map();
  let pos = 0;
  while (pos < treeData.length) {
    const spaceIdx = treeData.indexOf(0x20, pos);
    if (spaceIdx === -1) break;
    const nulIdx = treeData.indexOf(0x00, spaceIdx + 1);
    if (nulIdx === -1) break;
    const name = treeData.toString("utf8", spaceIdx + 1, nulIdx);
    const sha = treeData.subarray(nulIdx + 1, nulIdx + 21).toString("hex");
    out.set(name, sha);
    pos = nulIdx + 21;
  }
  return out;
}
