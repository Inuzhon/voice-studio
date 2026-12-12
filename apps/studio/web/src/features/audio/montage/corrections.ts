// Each correction maps a contiguous span of timestamped tokens to a replacement.
// A missing word has no timestamp, so it is recorded together with a known neighbour.
export function voiceCorrections(words: readonly { text: string }[], text: string) {
  const tokens = (s: string): string[] => s.match(/[\p{L}\p{N}]+/gu) || []
  const normal = (s: string) => s.toLowerCase().replaceAll('ё', 'е')
  const want = tokens(text),
    heard = words.flatMap((w, k) => tokens(w.text).map((t) => ({ k, t: normal(t) })))
  const m = heard.length,
    n = want.length
  if (!m || !n || (m + 1) * (n + 1) > 1000000) return []
  const target = want.map(normal)
  const d = Array.from({ length: m + 1 }, () => new Uint32Array(n + 1))
  for (let i = 0; i <= m; i++) d[i][n] = m - i
  for (let j = 0; j <= n; j++) d[m][j] = n - j
  for (let i = m - 1; i >= 0; i--)
    for (let j = n - 1; j >= 0; j--)
      d[i][j] =
        heard[i].t === target[j]
          ? d[i + 1][j + 1]
          : 1 + Math.min(d[i + 1][j + 1], d[i][j + 1], d[i + 1][j])
  const out = []
  let i = 0,
    j = 0
  const same = () => i < m && j < n && heard[i].t === target[j]
  while (i < m || j < n) {
    if (same()) {
      i++
      j++
      continue
    }
    const a = i,
      b = j
    while ((i < m || j < n) && !same()) {
      if (i < m && j < n && d[i][j] === 1 + d[i + 1][j + 1]) {
        i++
        j++
      } else if (i < m && d[i][j] === 1 + d[i + 1][j]) i++
      else j++
    }
    const missing = a === i
    let lo = a,
      hi = i,
      from = b,
      to = j
    if (missing) {
      if (i < m) {
        hi++
        to++
      } else {
        lo--
        from--
      }
    }
    // A hyphenated word may have one timestamp for several tokens.
    while (lo > 0 && heard[lo - 1].k === heard[lo].k && from > 0) {
      lo--
      from--
    }
    while (hi < m && heard[hi].k === heard[hi - 1].k && to < n) {
      hi++
      to++
    }
    const start = heard[lo].k,
      end = heard[hi - 1].k + 1
    const before = words
      .slice(start, end)
      .map((w) => w.text)
      .join(' ')
    const after = want.slice(from, to).join(' ')
    out.push({ start, end, before, after, missing })
  }
  return out
}
