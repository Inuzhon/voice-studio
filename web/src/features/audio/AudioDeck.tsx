import { useState } from 'react'
import { Download, Repeat, Pause, Play, RotateCw, Scissors, SkipBack } from 'lucide-react'
import { useStudio } from '@/app/store'
import type { Line, Take } from '@/shared/types'
import { useClip } from './useClip'
import { useTransport } from './useTransport'
import { clock, download, position, SAMPLE_RATE } from './waveform'
import { Waveform } from './WaveCanvas'
import { pauseDeck, type Lane } from './transport'
import { Montage } from './montage/Montage'
import './deck.css'

export function AudioDeck() {
  const row = useStudio((s) => s.row)
  const take = useStudio((s) => s.take)
  if (!row) return null
  return <Deck key={row.id} line={row} take={take} />
}

function Deck({ line, take }: { line: Line; take: Take | null }) {
  const single = line.status === 'single'
  const role = useStudio((s) => s.info?.team.me.role)
  const number = useStudio((s) => (s.entry?.takes.findIndex((t) => t.id === take?.id) ?? -1) + 1)
  const a = useClip(single ? line.id : undefined, '')
  const b = useClip(line.id, take?.id)
  const transport = useTransport(take?.id, a.clip, b.clip)
  const { active, playing, lane, cursor, toggle, seek, rate, setRate, repeat, setRepeat } = transport
  const [cut, setCut] = useState<string>()
  const total = line.samples / SAMPLE_RATE
  const canEdit = role === 'owner' || role === 'editor'
  const lanes: Lane[] = ['A', 'B']

  return (
    <section className="audio-deck" aria-label="Сравнение оригинала и дубля">
      <div className="audio-controls">
        <button
          className="audio-play"
          aria-label={playing ? 'Пауза' : 'Воспроизвести'}
          title="Пробел"
          disabled={!active}
          onClick={() => toggle(lane)}
        >
          {playing ? <Pause size={15} fill="currentColor" /> : <Play size={15} fill="currentColor" />}
        </button>
        <button
          className="audio-icon"
          disabled={!active}
          title="В начало · Home"
          aria-label="В начало"
          onClick={() => seek(lane, 0)}
        >
          <SkipBack size={15} />
        </button>
        <output className="audio-clock" aria-live="off">
          {clock(cursor)}
          <span> / {clock(total)}</span>
        </output>
        <div className="audio-spacer" />
        <button
          className="audio-icon"
          onClick={() => setRepeat(!repeat)}
          aria-pressed={repeat}
          title="Повтор"
          aria-label="Повтор"
        >
          <Repeat size={15} />
        </button>
        <select
          aria-label="Скорость прослушивания"
          value={rate}
          onChange={(e) => setRate(+e.target.value)}
        >
          {[0.5, 0.75, 1, 1.25, 1.5, 2].map((n) => (
            <option key={n} value={n}>
              {n.toLocaleString('ru-RU')}×
            </option>
          ))}
        </select>
        {canEdit && (
          <button
            className="btn audio-cut"
            disabled={!take || !b.clip}
            onClick={() => {
              pauseDeck()
              setCut(take?.id)
            }}
            aria-label="Монтаж"
          >
            <Scissors size={14} />
            <span>Монтаж</span>
          </button>
        )}
      </div>
      <div className="audio-grid">
        <div className="audio-ruler" aria-hidden="true">
          {[0, 1, 2, 3, 4].map((t) => (
            <span key={t}>{((t * total) / 4).toFixed(2)}</span>
          ))}
        </div>
        {lanes.map((k) => {
          const isA = k === 'A'
          const { clip, pending, error, retry } = isA ? a : b
          const title = isA ? 'Оригинал' : number ? 'Дубль ' + number : 'Дубль'
          const hint = isA
            ? single
              ? ''
              : 'Нет однозначной записи'
            : 'Создай дубль или импортируй WAV'
          const at = (ratio: number) => seek(k, ratio * total)
          return (
            <div key={k} className={'audio-lane lane-' + k} data-active={lane === k}>
              <button
                className="audio-label"
                onClick={() => toggle(k)}
                disabled={!clip}
                aria-label={title + ' · ' + k}
                title={title + ' · клавиша ' + k}
              >
                <strong>{k}</strong>
                <span>
                  {title}
                  {clip && (
                    <small title={'Уровень RMS · пик ' + clip.peak.toFixed(1) + ' дБ'}>
                      {clip.rms.toFixed(1)} дБ
                    </small>
                  )}
                </span>
              </button>
              <div className="audio-track">
                <Waveform data={clip?.pcm} samples={line.samples} />
                {clip ? (
                  <input
                    className="audio-seek"
                    type="range"
                    min="0"
                    max={line.samples}
                    step="1"
                    value={Math.min(line.samples, Math.round(cursor * SAMPLE_RATE))}
                    aria-label={'Позиция · ' + title}
                    aria-valuetext={clock(cursor)}
                    onPointerDown={(e) => {
                      e.preventDefault()
                      e.currentTarget.setPointerCapture(e.pointerId)
                      at(position(e.clientX, e.currentTarget.getBoundingClientRect()))
                    }}
                    onPointerMove={(e) => {
                      if (e.currentTarget.hasPointerCapture(e.pointerId))
                        at(position(e.clientX, e.currentTarget.getBoundingClientRect()))
                    }}
                    onChange={(e) => seek(k, +e.target.value / SAMPLE_RATE)}
                  />
                ) : (
                  <div className="audio-hint">
                    {error ? (
                      <button title={error} onClick={retry}>
                        <RotateCw size={13} /> Повторить загрузку
                      </button>
                    ) : pending ? (
                      'Загружаем звук…'
                    ) : (
                      hint
                    )}
                  </div>
                )}
              </div>
              <button
                className="audio-icon"
                aria-label={'Скачать · ' + title}
                title={'Скачать WAV · ' + title}
                disabled={!clip}
                onClick={() => {
                  if (clip)
                    download(
                      clip.url,
                      line.wave + '-' + (isA ? 'original' : take?.id.slice(0, 8)) + '.wav',
                    )
                }}
              >
                <Download size={14} />
              </button>
            </div>
          )
        })}
        <div className="audio-overlay">
          <i style={{ left: Math.min(100, total ? (cursor / total) * 100 : 0) + '%' }} />
        </div>
      </div>
      {cut && take && take.id === cut && b.clip && (
        <Montage line={line} take={take} base={b.clip} close={() => setCut(undefined)} />
      )}
    </section>
  )
}
