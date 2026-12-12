import type { Take } from '@/shared/types'
import { SAMPLE_RATE } from '../waveform'

export type Span = [number, number]
/** Low-energy 7 ms windows within 100 ms of both edges are found, then a near-zero sample. */
export function quietCuts(data: Float32Array, [a, b]: Span): Span {
  function snap(point: number, min: number, max: number) {
    if (point === 0 || point === data.length || min >= max) return point
    let best = point,
      score = Infinity
    for (let i = Math.max(min, point - 4800); i <= Math.min(max, point + 4800); i += 24) {
      let cost = Math.abs(i - point) * 3.5e-8
      for (let j = Math.max(0, i - 168); j < Math.min(i + 168, data.length); j += 4)
        cost += data[j] ** 2
      if (cost < score) {
        score = cost
        best = i
      }
    }
    const center = best
    for (let i = Math.max(min, center - 64); i <= Math.min(max, center + 64); i++) {
      if (Math.abs(data[i]) < Math.abs(data[best])) best = i
    }
    return best
  }
  const start = snap(a, 0, b - 1)
  return [start, snap(b, start + 1, data.length - 1)]
}
export type Mode = 'adjust' | 'mute' | 'move' | 'replace'
export interface Step {
  note: string
  donor: string
  edit: {
    mode: Mode
    start: number
    end: number
    src_start: number
    src_end: number
    offset: number
    gain: number
    pitch: number
    tempo: number
    fade: number
    normalize: boolean
    trim: boolean
    match_pitch: boolean
    fit: boolean
  }
}
export interface Scratch {
  index: number
  steps: Step[]
  text: string
  selection: Span
}
export interface Part {
  id: string
  request: { engine: string; text: string; context?: Span }
  transcript: Take['transcript']
  seconds: number
}
export interface Report {
  start: number
  end: number
  src_start: number
  src_end: number
  dst_start: number
  dst_end: number
  tempo: number
  gain: number
  pitch: number
  fade: number
  warnings: string[]
}
export const defaults = {
  gain: 0,
  tempo: 1,
  pitch: 0,
  offset: 0,
  fade: 8,
  normalize: true,
  trim: false,
  fit: true,
  match_pitch: false,
}
export type Options = typeof defaults
export function makeStep(
  mode: Mode,
  selected: Span,
  options: Options,
  source: string,
  portion: Span,
  note: string,
): Step {
  const replace = mode === 'replace',
    adjusted = mode === 'adjust' || replace,
    fit = replace && options.fit
  const offset = mode === 'mute' || fit ? 0 : Math.round(options.offset * 48)
  if (replace && !source) throw Error('Выбери вставку')
  if (mode === 'move' && !offset) throw Error('Укажи сдвиг')
  if (mode === 'adjust' && !options.gain && !options.pitch && options.tempo === 1 && !offset)
    throw Error('Измени темп, сдвиг, уровень или тон')
  return {
    note: note.slice(0, 200),
    donor: replace ? source : '',
    edit: {
      mode,
      start: selected[0],
      end: selected[1],
      offset,
      fit,
      src_start: replace ? portion[0] : 0,
      src_end: replace ? portion[1] : 0,
      fade: Math.round(options.fade * 48),
      pitch: adjusted ? options.pitch : 0,
      gain: adjusted ? options.gain : 0,
      tempo: adjusted && !fit ? options.tempo : 1,
      trim: replace && options.trim,
      normalize: replace && options.normalize,
      match_pitch: replace && options.match_pitch,
    },
  }
}
export function unpack(packet: ArrayBuffer) {
  const size = new DataView(packet).getUint32(0, true)
  if (!size || size + 4 >= packet.byteLength) throw Error('Нет звука в ответе монтажа')
  const meta = JSON.parse(new TextDecoder().decode(packet.slice(4, 4 + size))) as {
    digest: string
    reports: Report[]
  }
  if (!meta.digest || !Array.isArray(meta.reports)) throw Error('Некорректный отчёт монтажа')
  return { ...meta, blob: new Blob([packet.slice(4 + size)], { type: 'audio/wav' }) }
}
export type Words = NonNullable<Take['transcript']>['words']
export function revisedWords(
  base: Words,
  steps: Step[],
  reports: Report[],
  donor: (key: string) => Words,
) {
  let words = base
  reports.forEach((r, i) => {
    const step = steps[i]
    const input = step.donor ? donor(step.donor) : words
    const inside = (w: Words[number], l: number, h: number) => {
      const x = ((w.start + w.end) * SAMPLE_RATE) / 2
      return x >= l && x < h
    }
    const translate = (x: number) =>
      Math.max(
        r.dst_start,
        Math.min(r.dst_end, Math.round(r.dst_start + (x * SAMPLE_RATE - r.src_start) / r.tempo)),
      ) / SAMPLE_RATE
    const patch =
      step.edit.mode === 'mute'
        ? []
        : input
            .filter((w) => inside(w, r.src_start, r.src_end))
            .map((w) => ({ ...w, start: translate(w.start), end: translate(w.end) }))
            .filter((w) => w.start < w.end)
    words = words
      .filter((w) => !inside(w, r.start, r.end))
      .concat(patch)
      .sort((a, b) => a.start - b.start)
  })
  return words
}
