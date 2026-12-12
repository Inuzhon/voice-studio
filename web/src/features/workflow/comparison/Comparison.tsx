import { useCallback, useMemo, useState } from 'react'
import { api } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import { useQuery } from '../shared/useQuery'
import { useTask, goToLine } from '../shared/useTask'
import { type ComparisonData, modes, percent, preferred, roles } from './policy'
import { useListen } from './useListen'

export function Comparison() {
  const { data, error, reload } = useQuery(useCallback(() => api<ComparisonData>('compareList'), []))
  if (error)
    return (
      <p role="alert">
        {error}{' '}
        <button className="btn" onClick={reload}>
          Повторить
        </button>
      </p>
    )
  if (!data) return <p role="status">Загружаем сравнение…</p>
  if (!data.rows.some((r) => r.mode === 'original'))
    return <p>Нет оригинальных реплик для сравнения.</p>
  return <Panel data={data} />
}

function Panel({ data }: { data: ComparisonData }) {
  const current = useStudio((s) => s.row?.id)
  const edit = useStudio((s) => s.info?.team.me.role !== 'reviewer')
  const { busy, run } = useTask()
  const lookup = useMemo(() => new Map(data.rows.map((row) => [row.id + '/' + row.mode, row])), [data])
  const originals = data.rows.filter((row) => row.mode === 'original')
  const [id, setId] = useState(() => (originals.find((row) => row.id === current) ?? originals[0]).id)
  const [policy, setPolicy] = useState('best')
  const { ref, now, series, play, stop } = useListen(setId)
  const base = lookup.get(id + '/original')!
  const actor = base.actor
  const lines = originals.filter((row) => row.actor === actor)
  const available = Object.keys(modes).filter((key) => key !== 'original' && data.stats['*']?.[key]?.n)
  const selected = data.selection?.[actor]?.[policy]
  const pick = (line: string) => preferred(lookup.get(line + '/' + policy), data.picks?.[line])
  const playlist = lines.flatMap(({ id }) => {
    const mode = pick(id)
    return mode && data.picks?.[id] ? [{ id, mode, fit: true }] : []
  })
  const listen = (mode: string, fit = false) => play([{ id, mode, fit }])
  const add = (mode: string) =>
    run(async () => {
      stop()
      await api('compareImport', { id, mode })
      notice('Дубль добавлен в очередь. Выбор для пакета сохранится.')
      if (useStudio.getState().dialog === 'comparison') await goToLine(id)
    })
  return (
    <div className="wf-list">
      <p className="muted">
        «Реплика» использует оригинал каждой фразы. «Образец» сохраняет одну запись для всей роли.
        Звёздочкой отмечены варианты, прошедшие проверку слов и темпа.
      </p>
      <div className="wf-grid">
        <label className="wf-field">
          Персонаж
          <select
            value={actor}
            onChange={(e) => {
              stop()
              setId(originals.find((row) => row.actor === e.target.value)!.id)
            }}
          >
            {[...new Set(originals.map((r) => r.actor))].map((id) => (
              <option key={id} value={id}>
                {roles[id] ?? id}
              </option>
            ))}
          </select>
        </label>
        <label className="wf-field">
          Подбор для роли
          <select
            value={policy}
            onChange={(e) => {
              stop()
              setPolicy(e.target.value)
            }}
          >
            <option value="best">Лучшее сходство каждой реплики</option>
            {available
              .filter((mode) => data.selection?.['*']?.[mode])
              .map((mode) => (
                <option key={mode} value={mode}>
                  Сначала {modes[mode]}
                </option>
              ))}
          </select>
        </label>
      </div>
      <select
        aria-label="Тестовая реплика"
        value={id}
        onChange={(e) => {
          stop()
          setId(e.target.value)
        }}
      >
        {lines.map((r, i) => (
          <option key={r.id} value={r.id}>
            {data.picks?.[r.id] ? '★ ' : ''}
            {i + 1} · {r.text}
          </option>
        ))}
      </select>
      {selected && (
        <small>
          Выбрано {selected.n} из {lines.length} · Сходство с ролью {percent(selected.profile)} ·
          Стабильность {percent(selected.stable)}
          {policy !== 'best' &&
            ' · Основных ' +
              selected.preferred_count +
              ' · Запасных ' +
              (selected.n - selected.preferred_count)}
        </small>
      )}
      <div className="wf-between">
        <strong>{base.text}</strong>
        <div className="wf-actions">
          <button className="btn" onClick={() => listen('original')}>
            Оригинал
          </button>
          <button className="btn" disabled={busy} onClick={() => run(() => goToLine(id))}>
            К реплике
          </button>
        </div>
      </div>
      <div className="wf-listen">
        <audio ref={ref} controls aria-label="Прослушивание вариантов" />
        <small aria-live="polite">{now}</small>
        <button
          className="btn primary"
          disabled={!playlist.length}
          onClick={() => (series ? stop() : play(playlist, true))}
        >
          {series ? 'Остановить серию' : 'Слушать роль подряд'}
        </button>
      </div>
      <div className="wf-grid">
        {available.map((mode) => {
          const variant = lookup.get(id + '/' + mode)
          const stat = data.stats[actor]?.[mode]
          return (
            <article key={mode} className="wf-card">
              <div className="wf-between">
                <strong>{modes[mode]}</strong>
                {pick(id) === mode && (
                  <span className="good">
                    {policy === 'best' || policy === mode ? '★ Первый выбор' : '★ Запасной'}
                  </span>
                )}
              </div>
              {stat && (
                <small>
                  По роли · {stat.ok} из {stat.n} точно · стабильность {percent(stat.stable)}
                </small>
              )}
              {variant ? (
                <>
                  <span>
                    Голос {percent(variant.active ? variant.profile : null)} · Оригинал{' '}
                    {percent(variant.active ? variant.pair : null)}
                  </span>
                  <p className={variant.errors ? 'warn' : 'good'}>
                    {variant.heard || variant.reason || 'Речь не распознана'}
                  </p>
                  <small>
                    {variant.fit
                      ? 'Темп ' +
                        variant.fit.ratio.toFixed(2) +
                        '× · ' +
                        (variant.fit_ok ? 'слова совпали' : 'после подгонки есть расхождения')
                      : variant.reason || 'Без подгонки'}
                  </small>
                  <div className="wf-actions">
                    <button className="btn" onClick={() => listen(mode)}>
                      Синтез
                    </button>
                    {variant.fit && (
                      <button className="btn" onClick={() => listen(mode, true)}>
                        Подгонка
                      </button>
                    )}
                    {variant.fit && edit && (
                      <button className="btn" disabled={busy} onClick={() => add(mode)}>
                        В дубли
                      </button>
                    )}
                  </div>
                </>
              ) : (
                <span className="muted">Ожидает проверки</span>
              )}
            </article>
          )
        })}
      </div>
    </div>
  )
}
