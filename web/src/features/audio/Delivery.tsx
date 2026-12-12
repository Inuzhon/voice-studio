import { useState } from 'react'
import type { Take, Contour } from '@/shared/types'
import { auditionWord } from './transport'
import { position } from './waveform'

const measures = {
  start_ms: 'Начало, мс',
  end_ms: 'Конец, мс',
  active_ms: 'Речь, мс',
  pauses: 'Паузы',
  pause_ms: 'Тишина, мс',
  median_hz: 'Тон, Гц',
  range_st: 'Размах, пт',
  range_db: 'Динамика, дБ',
} satisfies Partial<Record<keyof Contour, string>>

function curve(points: (number | null)[], scale: number) {
  let draw = false,
    d = ''
  points.forEach((value, i) => {
    if (value == null) {
      draw = false
      return
    }
    const x = ((i + 0.5) * 320) / points.length
    d += (draw ? 'L' : 'M') + x + ' ' + (32 - (28 * value) / scale) + 'h.2'
    draw = true
  })
  return d
}

export function Delivery({
  delivery,
  takeId,
}: {
  delivery: NonNullable<Take['delivery']>
  takeId: string
}) {
  const [mode, setMode] = useState<'pitch' | 'energy'>('pitch')
  const a = delivery.original,
    b = delivery.take
  const scale = Math.max(
    mode === 'pitch' ? 60 : 12,
    ...[...a[mode], ...b[mode]].map((v) => Math.abs(v ?? 0)),
  )
  return (
    <details className="take-delivery">
      <summary>Подача · расхождение {delivery.mismatch_ms} мс</summary>
      <div className="take-words">
        <button aria-pressed={mode === 'pitch'} onClick={() => setMode('pitch')}>
          Интонация
        </button>
        <button aria-pressed={mode === 'energy'} onClick={() => setMode('energy')}>
          Динамика
        </button>
      </div>
      <button
        className="take-graph"
        aria-label="Прослушать дубль с выбранного места"
        onClick={(e) => {
          const fraction = e.detail ? position(e.clientX, e.currentTarget.getBoundingClientRect()) : 0
          auditionWord(takeId, (a.duration_ms * fraction) / 1000)
        }}
      >
        <svg viewBox="0 0 320 64" width="100%" height="64" preserveAspectRatio="none" fill="none">
          <path stroke="var(--line)" d="M0 32H320" />
          <path stroke="#62dace" d={curve(a[mode], scale)} strokeWidth={1.6} />
          <path stroke="var(--accent)" d={curve(b[mode], scale)} strokeWidth={1.6} />
        </svg>
      </button>
      <table>
        <thead>
          <tr>
            <th>Измерение</th>
            <th>A</th>
            <th>B</th>
          </tr>
        </thead>
        <tbody>
          {(Object.keys(measures) as (keyof typeof measures)[]).map((k) => (
            <tr key={k}>
              <td>{measures[k]}</td>
              <td>{a[k] ?? '—'}</td>
              <td>{b[k] ?? '—'}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </details>
  )
}
