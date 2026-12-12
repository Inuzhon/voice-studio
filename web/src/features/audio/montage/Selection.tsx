import { useRef, useState } from 'react'
import { Play } from 'lucide-react'
import { position, SAMPLE_RATE } from '../waveform'
import type { Clip } from '../useClip'
import { Waveform } from '../WaveCanvas'
import { quietCuts, type Span, type Words } from './recipe'

interface Props {
  title: string
  clip: Clip
  span: Span
  onChange: (s: Span) => void
  words: Words
  listen: (clip: Clip, s?: Span) => void
}

export function Selection({ title, clip, span, onChange, words, listen }: Props) {
  const n = clip.pcm.length,
    [a, b] = span
  const [zoom, setZoom] = useState(false)
  const [window, setWindow] = useState<Span>([0, n])
  const [start, end] = zoom ? window : [0, n]
  const length = end - start
  const anchor = useRef(0)
  const region = (i: number, j: number): Span => [
    Math.max(0, Math.min(n - 1, Math.min(i, j))),
    Math.min(n, Math.max(i + 1, j)),
  ]
  const pick = (x: number, el: HTMLElement) =>
    Math.min(end - 1, start + Math.floor(position(x, el.getBoundingClientRect()) * length))
  const ms = (x: number) => Math.round((x / 48) * 100) / 100
  return (
    <section className="cut-region">
      <div className="cut-bar">
        <b>{title}</b>
        <input
          aria-label={title + ' начало, мс'}
          type="number"
          step={1}
          value={ms(a)}
          min={0}
          max={ms(b - 1)}
          onChange={(e) =>
            onChange([Math.max(0, Math.min(b - 1, Math.round(+e.target.value * 48))), b])
          }
        />
        <span>—</span>
        <input
          aria-label={title + ' конец, мс'}
          type="number"
          step={1}
          value={ms(b)}
          min={ms(a + 1)}
          max={ms(n)}
          onChange={(e) =>
            onChange([a, Math.min(n, Math.max(a + 1, Math.round(+e.target.value * 48)))])
          }
        />
        <span>мс</span>
        <button className="btn" onClick={() => listen(clip, span)}>
          <Play size={13} /> {ms(b - a)} мс
        </button>
        <button
          className="btn"
          title="Привязать границы к тихим местам"
          onClick={() => onChange(quietCuts(clip.pcm, span))}
        >
          К паузам
        </button>
        <button
          className="btn"
          onClick={() => {
            setWindow([Math.max(0, a - 4800), Math.min(n, b + 4800)])
            setZoom(!zoom)
          }}
        >
          {zoom ? 'Отдалить' : 'Приблизить'}
        </button>
        <button
          className="btn"
          onClick={() => {
            setZoom(false)
            onChange([0, n])
          }}
        >
          Всё
        </button>
      </div>
      <div
        className="cut-wave"
        title="Протяни мышью, чтобы выделить участок"
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId)
          anchor.current = pick(e.clientX, e.currentTarget)
        }}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            const x = pick(e.clientX, e.currentTarget)
            onChange(region(Math.min(x, anchor.current), Math.max(x, anchor.current) + 1))
          }
        }}
      >
        <Waveform data={clip.pcm} samples={length} offset={start} />
        <i
          style={{ left: ((a - start) * 100) / length + '%', width: ((b - a) * 100) / length + '%' }}
        />
      </div>
      <div className="take-words">
        {words.map((w, i) => {
          const l = Math.round(w.start * SAMPLE_RATE),
            r = Math.round(w.end * SAMPLE_RATE)
          return (
            <button
              key={i}
              title="Shift + щелчок расширяет выделение"
              aria-pressed={(l + r) / 2 >= a && (l + r) / 2 < b}
              onClick={(e) => {
                setZoom(false)
                onChange(e.shiftKey ? region(Math.min(l, a), Math.max(r, b)) : region(l, r))
              }}
            >
              {w.text}
            </button>
          )
        })}
      </div>
    </section>
  )
}
