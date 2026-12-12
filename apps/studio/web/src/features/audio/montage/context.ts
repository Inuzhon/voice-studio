import { SAMPLE_RATE } from '../waveform'
import type { Span, Words } from './recipe'

const token = (word: string) => word.toLowerCase().replaceAll('ё', 'е')
export function wordSpan(words: Words, selection: Span): Span | null {
  const i = words.findIndex((w) => ((w.start + w.end) * SAMPLE_RATE) / 2 >= selection[0])
  if (i < 0) return null
  let j = i
  while (j < words.length && ((words[j].start + words[j].end) * SAMPLE_RATE) / 2 < selection[1]) j++
  return j > i ? [i, j] : null
}

export function withContext(words: Words, selection: Span, text: string) {
  const found = wordSpan(words, selection)
  if (!found) throw Error('Для контекста выдели слово в размеченном дубле')
  const [a, b] = found
  const phrase = words.map((w) => w.text)
  const left = phrase.slice(Math.max(0, a - 3), a),
    right = phrase.slice(b, b + 3)
  const middle = text.match(/[\p{L}\p{N}]+/gu) ?? []
  if (!middle.length || (!left.length && !right.length))
    throw Error('Для вставки нужны новые слова и хотя бы одно соседнее')
  const context: Span = [left.length, left.length + middle.length]
  return { context, text: [...left, ...middle, ...right].join(' ') + '.' }
}

// The same occurrence of repeated words is matched when borrowing audio from a different take.
export function match(words: Words, selection: Span, source: Words): Span | null {
  const found = wordSpan(words, selection)
  if (!found) return null
  const [a, b] = found
  const wanted = words.slice(a, b).map((w) => token(w.text))
  let skip = words.slice(0, a).filter((w) => token(w.text) === wanted[0]).length
  for (let i = 0; i < source.length; i++) {
    if (token(source[i].text) !== wanted[0]) continue
    if (skip-- > 0) continue
    if (wanted.every((word, k) => source[i + k] && token(source[i + k].text) === word))
      return [i, i + b - a]
    break
  }
  return null
}

export function selectionForWords(words: Words, range: Span | null, n: number): Span {
  if (!range || range[0] < 0 || range[1] > words.length || range[1] <= range[0]) return [0, n]
  const start = Math.max(0, Math.round(words[range[0]].start * SAMPLE_RATE))
  const end = Math.min(n, Math.round(words[range[1] - 1].end * SAMPLE_RATE))
  return start < end ? [start, end] : [0, n]
}

export function variantStyle(style: string, index: number) {
  const parts = style.split(/[,;\n]/).filter((t) => t.trim() && !/^\s*seed=/i.test(t))
  const seed = style.match(/(?:^|[,;\n])\s*seed=(\d+)/i)
  const next = seed
    ? (Number(seed[1]) + index) % 2147483648
    : crypto.getRandomValues(new Uint32Array(1))[0] >>> 1
  return [...parts, 'seed=' + next].join(', ')
}
