import { useState } from 'react'
import { notice } from '@/app/store'
import { message } from '@/shared/api'
import { Jump, useReport, useReportAudio } from './shared'
import { type Lead, format, title, pin, medianRatio } from './leads'

export function LeadReport() {
  const { data, status } = useReport<Lead>('leadReport')
  const { player, control, stop } = useReportAudio()
  const [selected, setSelected] = useState<Lead>()
  const chosen = selected ?? data.find((r) => r.series === 'v4') ?? data[0]
  if (!chosen) return <p>{status}</p>
  const scene = chosen.series === 'scene'
  const all = data.filter((r) => r.key === chosen.key)
  const rows = all.filter((r) => (r.series === 'scene') === scene).sort((a, b) => b.profile - a.profile)
  const alternate = rows.find((r) => r.series === (chosen.series === 'v4' ? 'multi' : 'v4'))
  const toggleScene = all.find((r) => (scene ? r.series === 'v4' : r.series === 'scene'))
  function select(r: Lead) {
    stop()
    setSelected(r)
  }
  return (
    <div className="report">
      <div className="report-row">
        {[...new Set(data.map((r) => r.key))].map((key) => {
          const available = data.filter((r) => r.key === key && (r.series === 'scene') === scene)
          const item = available.find((r) => r.series === chosen.series) ?? available[0]
          return (
            item && (
              <button
                className="btn"
                key={key}
                aria-pressed={key === chosen.key}
                onClick={() => select(item)}
              >
                {item.name}
              </button>
            )
          )
        })}
        {toggleScene && (
          <button className="btn" onClick={() => select(toggleScene)}>
            {scene ? 'К сравнению моделей' : 'Пролог и погоня'}
          </button>
        )}
      </div>
      <small>
        {chosen.name} · 24 записи в профиле · {format(chosen.active_ms / 1000)} с речи ·{' '}
        {chosen.takes.length} контрольных реплик · Сходство оригиналов с профилем{' '}
        {format(chosen.baseline)} · Стабильность оригиналов {format(chosen.original_stability)}
      </small>
      {scene && <small>Метки сцен могут относиться к собеседнику. Сверяй оригинал на слух.</small>}
      <div className="report-table">
        <table>
          <thead>
            <tr>
              {['Голос и модель', 'К профилю ↓', 'К реплике', 'Стабильность', 'WER', 'Длина'].map(
                (h) => (
                  <th key={h}>{h}</th>
                ),
              )}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.series}>
                <td>
                  <button className="btn" aria-pressed={chosen === r} onClick={() => select(r)}>
                    {title(r)}
                  </button>
                </td>
                {(['profile', 'pair', 'stability'] as const).map((k) => (
                  <td className={rows.every((t) => t[k] <= r[k]) ? 'good' : ''} key={k}>
                    {format(r[k])}
                  </td>
                ))}
                <td>{format(r.wer)}%</td>
                <td>{medianRatio(r)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <details>
        <summary>Как читать результаты</summary>
        <p>
          WeSpeaker сравнивает каждый дубль с профилем и оригиналом. Стабильность показывает близость
          тембра между дублями серии. В таблице приведены медианы оценок.
        </p>
        <p>
          WER — доля ошибок в словах по GigaAM. Длина — медианное отношение длительности русской и
          исходной речи до подгонки. Прослушивание сохранённых проб бесплатно.
        </p>
      </details>
      <div className="report-row">
        <strong>{title(chosen)}</strong>
        {chosen.voice && (
          <button
            className="btn primary"
            onClick={() => {
              try {
                pin(chosen)
              } catch (e) {
                notice(message(e), true)
              }
            }}
          >
            Закрепить за профилем
          </button>
        )}
      </div>
      <small>
        Точно по GigaAM · {chosen.exact} из {chosen.takes.length} ·{' '}
        {chosen.voice ? chosen.cost + (chosen.metered ? ' по API' : ' по расчёту') : 'локально на CPU'}
      </small>
      {chosen.takes.map((take, i) => {
        const j = alternate?.takes.findIndex((t) => t.id === take.id) ?? -1
        return (
          <article key={take.id}>
            <small>
              {i + 1} · {take.label}
            </small>
            <strong>{take.text}</strong>
            <small className={take.errors ? '' : 'good'}>GigaAM · {take.asr}</small>
            <span>
              К профилю {format(take.profile)} · К реплике {format(take.original)} ·{' '}
              {format(take.original_ms / 1000)} → {format(take.ms / 1000)} с
            </span>
            {scene && <small>Оригинал к профилю · {format(take.baseline)}</small>}
            <div className="report-row">
              {control('Оригинал', 'audio', { id: take.id, take: '' }, take.text)}
              {control(
                title(chosen),
                'leadAudio',
                { series: chosen.series, key: chosen.key, idx: i },
                take.text,
              )}
              {alternate &&
                j >= 0 &&
                control(
                  title(alternate),
                  'leadAudio',
                  { series: alternate.series, key: alternate.key, idx: j },
                  take.text,
                )}
              <Jump id={take.id} />
            </div>
          </article>
        )
      })}
      {player}
    </div>
  )
}
