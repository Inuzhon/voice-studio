import { useMemo, useState } from 'react'
import { AudioLines, Download } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { goToLine, useTask } from '../shared/useTask'
import { downloadCsv } from './csv'
import { type Match, type Mode, modes, ranking, percent } from './ranking'
import './matches.css'

async function loadMatches() {
  await useStudio.getState().save()
  return api<Match[]>('matches')
}

async function scoreMissing() {
  await api('score')
  const state = useStudio.getState()
  if (state.dialog === 'matches') state.setDialog('jobs')
  await state.refresh()
}

const pageSize = 50

export function Matches() {
  const { data, error, reload } = useQuery(loadMatches)
  const { busy, run } = useTask()
  const owner = useStudio((s) => s.info?.team.me.role === 'owner')
  const [query, setQuery] = useState('')
  const [mode, setMode] = useState<Mode>('low')
  const [limit, setLimit] = useState(pageSize)
  const rows = useMemo(() => ranking(data ?? [], mode, query), [data, mode, query])

  if (error)
    return (
      <div className="wf-list">
        <p role="alert">{error}</p>
        <button className="btn" onClick={reload}>
          Повторить
        </button>
      </div>
    )
  if (!data) return <p role="status">Загружаем оценки…</p>
  if (!data.length) return <p className="muted">В студии пока нет дублей для сравнения.</p>
  return (
    <div className="wf-list">
      <p className="muted">
        WeSpeaker сравнивает тембр с оригиналом. При 100% направления слепков совпадают, отрицательные
        оценки показаны как 0%. На результат влияют язык, фон и эмоции. Сверяйся с записью и второй
        оценкой MECT-B2 в CSV.
      </p>
      <div className="wf-grid">
        <select
          aria-label="Сортировка и отбор"
          value={mode}
          onChange={(event) => {
            setMode(event.target.value as Mode)
            setLimit(pageSize)
          }}
        >
          {Object.entries(modes).map(([key, title]) => (
            <option key={key} value={key}>
              {title}
            </option>
          ))}
        </select>
        <input
          type="search"
          aria-label="Поиск по дублям"
          placeholder="Персонаж, модель, текст…"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value)
            setLimit(pageSize)
          }}
        />
      </div>
      <div className="wf-between">
        <span role="status">
          Дубли · {rows.length.toLocaleString('ru-RU')} из {data.length.toLocaleString('ru-RU')}
        </span>
        <div className="wf-actions">
          <button className="btn" disabled={!rows.length} onClick={() => downloadCsv(rows)}>
            <Download size={15} /> Скачать CSV
          </button>
          {owner && (
            <button className="btn" disabled={busy} onClick={() => run(scoreMissing)}>
              <AudioLines size={15} /> Оценить пропуски
            </button>
          )}
        </div>
      </div>
      {!rows.length && <p className="muted">Нет дублей с такими условиями.</p>}
      <div className="wf-matches">
        {rows.slice(0, limit).map((t) => (
          <button
            key={t.id}
            className="wf-card wf-match"
            disabled={busy}
            onClick={() => run(() => goToLine(t.line, t.id))}
          >
            <strong className="mono good">{percent(t.similarity)}</strong>
            <span>
              {t.text || t.wave}
              <small>
                {t.actor || t.wave} · {t.source} #{t.num}
                {t.chosen && ' · принят'}
              </small>
              {t.profile && (
                <small>
                  {t.profile.name} · {t.profile.percent.toLocaleString('ru-RU')}% по профилю
                </small>
              )}
            </span>
            <span>
              {t.rank.toLocaleString('ru-RU')} / 100
              <small className={t.exact ? 'good' : 'warn'}>
                {t.similarity && t.similarity.active_ms < 2000 && 'Короткая · '}
                {t.exact ? 'Слова ✓' : t.exact === false ? 'Слова ≠' : 'Слова —'}
              </small>
            </span>
          </button>
        ))}
        {limit < rows.length && (
          <button className="btn" onClick={() => setLimit((n) => n + pageSize)}>
            Показать ещё
          </button>
        )}
      </div>
    </div>
  )
}
