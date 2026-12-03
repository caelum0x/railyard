// Relevance ranking for git-grep hits -- no persistent index (box disk is
// ~91%, there is no room for a real inverted index, see plans/railyard.md
// item 12). The base score is the classic Okapi BM25 formula, computed over
// this query's own retrieved candidate set (the grep hits themselves) since
// there is no corpus-wide term/doc index to read stats from:
//
//   idf(t)         = ln(1 + (N - df_t + 0.5) / (df_t + 0.5))
//   tf_component(t) = tf_t * (k1 + 1) / (tf_t + k1 * (1 - b + b * len / avgdl))
//   score(file)    = sum over query terms t of idf(t) * tf_component(t)
//
// This is the exact scorer decover-tech/kosha (Apache-2.0) uses for its own
// lexical search -- see `crates/kosha-query/src/lib.rs` ("BM25 scorer"
// section: `idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln()`, `tf_component =
// (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * doc_len / avgdl))`). Reused
// here with attribution, over the grep result set rather than a real index --
// kosha itself is not deployed or run anywhere in this app.
//
// Four code-search-specific boosts on top of the base BM25 sum:
//   - path/filename match: a query term appearing in the file's own path
//   - symbol-definition line: a hit line that *defines* the symbol
//     (function/def/class/fn/const X = ..., etc.), not just mentions it
//   - shorter path: a mild preference for files nearer the repo root
//   - recent commit: a mild preference for recently-touched files, only
//     applied when the caller already computed it cheaply (see
//     `fileCommitAgeSec` in grep.mjs) -- never required, never blocks a result.

const K1 = 1.2;
const B = 0.75;
// A line that *defines* a symbol, not just mentions it: a keyword followed by
// an identifier and an opening/assignment token. Covers JS/TS, Python, Go,
// Rust, Java/Kotlin/Swift-ish declarations without needing a real parser.
const SYMBOL_DEF_RE =
  /\b(function|def|class|fn|const|let|var|type|interface|struct|enum|impl|trait|module|func|public|private|protected|static)\b[^=\n]{0,40}?[A-Za-z_$][\w$]*\s*[:=({<]/;

function fileKey(h) {
  return `${h.repo}\u0000${h.path}`;
}

/**
 * @param {Array<{repo:string, path:string, line:number, text:string}>} hits
 * @param {string[]} terms lower/upper mixed query terms (matched case-insensitively)
 * @param {{ commitAgeByFile?: Map<string, number> }} [opts] commitAgeByFile: fileKey -> seconds since last commit
 * @returns hits with a `score` field, sorted best-first
 */
export function rankHits(hits, terms, { commitAgeByFile = new Map() } = {}) {
  if (hits.length === 0) return hits;
  const lowerTerms = [...new Set(terms.map((t) => t.toLowerCase()).filter(Boolean))];
  if (lowerTerms.length === 0) return hits.map((h) => ({ ...h, score: 0 }));

  const byFile = new Map();
  for (const h of hits) {
    const key = fileKey(h);
    if (!byFile.has(key)) byFile.set(key, []);
    byFile.get(key).push(h);
  }
  const files = [...byFile.keys()];
  const N = files.length;

  // Per-file doc length (proxy: total characters across the matched lines we
  // got back -- the real file length isn't available without reading the
  // whole file, which this service deliberately never does) and per-term
  // frequency within those same lines.
  const docLen = new Map();
  const termFreq = new Map(); // fileKey -> Map<term, count>
  for (const [key, fileHits] of byFile) {
    let len = 0;
    const tf = new Map();
    for (const h of fileHits) {
      len += h.text.length;
      const lower = h.text.toLowerCase();
      for (const t of lowerTerms) {
        let count = 0;
        let i = 0;
        while ((i = lower.indexOf(t, i)) !== -1) {
          count++;
          i += t.length;
        }
        if (count) tf.set(t, (tf.get(t) || 0) + count);
      }
    }
    docLen.set(key, len || 1);
    termFreq.set(key, tf);
  }
  const avgdl = files.reduce((sum, key) => sum + docLen.get(key), 0) / N || 1;

  const df = new Map();
  for (const t of lowerTerms) {
    let count = 0;
    for (const key of files) if (termFreq.get(key).get(t)) count++;
    df.set(t, count);
  }

  const fileScore = new Map();
  for (const key of files) {
    const tf = termFreq.get(key);
    const len = docLen.get(key);
    let s = 0;
    for (const t of lowerTerms) {
      const tfT = tf.get(t) || 0;
      if (!tfT) continue;
      const dfT = df.get(t) || 1;
      const idf = Math.log(1 + (N - dfT + 0.5) / (dfT + 0.5));
      const tfComponent = (tfT * (K1 + 1)) / (tfT + K1 * (1 - B + (B * len) / avgdl));
      s += idf * tfComponent;
    }

    const [, path] = key.split("\u0000");
    const pathLower = path.toLowerCase();
    const pathHitTerms = lowerTerms.filter((t) => pathLower.includes(t)).length;
    s *= 1 + 0.5 * (pathHitTerms / lowerTerms.length); // up to +50% when every term is also in the path

    const depth = path.split("/").length;
    s *= 1 / (1 + 0.04 * depth); // shorter path, mild preference for files nearer the repo root

    const ageSec = commitAgeByFile.get(key);
    if (typeof ageSec === "number" && ageSec >= 0) {
      const ageDays = ageSec / 86400;
      s *= 1 + 0.25 * Math.exp(-ageDays / 60); // up to +25% for a same-day commit, decays over ~2 months
    }
    fileScore.set(key, s);
  }

  const ranked = hits.map((h) => {
    const key = fileKey(h);
    const lowerText = h.text.toLowerCase();
    const onTerm = lowerTerms.some((t) => lowerText.includes(t));
    const isDef = onTerm && SYMBOL_DEF_RE.test(h.text);
    return { ...h, score: fileScore.get(key) || 0, _isDef: isDef };
  });
  ranked.sort((a, b) => b.score - a.score || Number(b._isDef) - Number(a._isDef) || a.line - b.line);
  return ranked.map(({ _isDef, score, ...h }) => ({ ...h, score: Number(score.toFixed(4)) }));
}
