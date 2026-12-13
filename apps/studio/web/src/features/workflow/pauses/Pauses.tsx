import { useEffect, useMemo, useRef, useState } from 'react'
import { ChevronLeft, ChevronRight, RefreshCw, SlidersHorizontal } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api, isLocal } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { useTask } from '../shared/useTask'
import { defaults, kinds, ms, percent, seconds, selectRows, statuses, type PauseReport } from './report'
import { Details } from './Details'
import { Retakes } from './Retakes'
import './pauses.css'

async function loadReport() {
  const data = await api<PauseReport>('pauses')
  if (data.version !== 1 || !Array.isArray(data.rows)) throw Error('Обнови студию для просмотра пауз.')
  return data
}

const pageSize = 25

function Results({ data }: { data: PauseReport }) {
  const retakes = !!data.rows[0]?.retake
  const providers = useMemo(
    () =>
      Array.from(new Set(data.rows.flatMap((r) => (r.retake?.provider ? [r.retake.provider] : [])))),
    [data.rows],
  )
  const [filters, setFilters] = useState(defaults)
  const [offset, setOffset] = useState(0)
  const [focus, setFocus] = useState('')
  const detail = useRef<HTMLDivElement>(null)
  const queue = useRef<HTMLElement>(null)
  const rows = useMemo(() => selectRows(data.rows, filters), [data.rows, filters])
  const page = rows.slice(offset, offset + pageSize)
  const current = page.find((r) => r.id === focus) ?? page[0]
  const move = (start: number) => {
    setFocus('')
    setOffset(start)
  }
  const filter = (changes: Partial<typeof filters>) => {
    setFilters((state) => ({ ...state, ...changes }))
    move(0)
  }
  const choose = (id: string) => {
    setFocus(id)
    if (window.matchMedia('(max-width: 760px)').matches) {
      detail.current?.scrollIntoView({ block: 'start' })
    }
  }
  return (
    <>
      <div className="pause-filters">
        <input
          type="search"
          aria-label="Найти дубль с паузами"
          placeholder="Текст, голос, метка, ID…"
          value={filters.query}
          onChange={(e) => filter({ query: e.target.value })}
        />
        <select
          aria-label="Тип реплики"
          value={filters.kind}
          onChange={(e) => filter({ kind: e.target.value })}
        >
          <option value="">Все источники</option>
          {retakes && <option value="near">Соседние</option>}
          {Object.entries(kinds).map(([id, title]) => (
            <option key={id} value={id}>
              {title}
            </option>
          ))}
        </select>
        <select
          aria-label="Результат проверки"
          value={filters.status}
          onChange={(e) => filter({ status: e.target.value })}
        >
          <option value="">Все результаты</option>
          {Object.entries(statuses).map(([id, title]) => (
            <option key={id} value={id}>
              {title}
            </option>
          ))}
          {!retakes && <option value="missing">Пропуски рядом</option>}
        </select>
        {retakes ? (
          <select
            aria-label="Источник дубля"
            value={filters.provider}
            onChange={(e) => filter({ provider: e.target.value })}
          >
            <option value="">Все модели</option>
            {providers.map((name) => (
              <option key={name}>{name}</option>
            ))}
          </select>
        ) : (
          <select
            aria-label="Риск потери звука"
            value={filters.min}
            onChange={(e) => filter({ min: Number(e.target.value) })}
          >
            <option value={0}>Любой риск</option>
            {[250, 500, 1000].map((n) => (
              <option key={n} value={n}>
                От {ms(n)}
              </option>
            ))}
          </select>
        )}
        <select
          aria-label="Порядок реплик"
          value={filters.order}
          onChange={(e) => filter({ order: e.target.value })}
        >
          <option value="story">Сначала сюжет</option>
          {retakes && <option value="score">Лучшие сверху</option>}
          <option value="risk">Сначала риск</option>
          <option value="duration">Длинные сверху</option>
          <option value="label">По метке</option>
        </select>
      </div>
      {!current ? (
        <div className="wf-between">
          <span>Нет реплик с такими условиями.</span>
          <button className="btn" onClick={() => filter(defaults)}>
            Сбросить фильтры
          </button>
        </div>
      ) : (
        <div className="pause-workbench">
          <section aria-label="Очередь проверки пауз" className="pause-queue" ref={queue}>
            <div className="wf-between">
              <small role="status">
                {offset + 1}–{offset + page.length} из {rows.length}
              </small>
              <div className="wf-actions">
                <button
                  className="btn"
                  disabled={!offset}
                  aria-label="Предыдущая страница"
                  onClick={() => move(offset - pageSize)}
                >
                  <ChevronLeft size={14} />
                </button>
                <button
                  className="btn"
                  disabled={offset + pageSize >= rows.length}
                  aria-label="Следующая страница"
                  onClick={() => move(offset + pageSize)}
                >
                  <ChevronRight size={14} />
                </button>
              </div>
            </div>
            <div className="pause-scroll" key={JSON.stringify([filters, offset])}>
              {page.map((row) => (
                <button
                  key={row.id}
                  className="wf-card pause-row"
                  aria-pressed={current.id === row.id}
                  onClick={() => choose(row.id)}
                >
                  <span className="wf-between">
                    <strong>
                      {row.speaker ||
                        kinds[row.kind] ||
                        (row.retake?.neighbour ? 'Соседняя реплика' : row.kind)}
                    </strong>
                    {row.retake ? (
                      <b title="Итоговая оценка">{percent(row.retake.score)}</b>
                    ) : (
                      <b className="warn" title="Звук в паузах оригинала">
                        {ms(row.lossMs)}
                      </b>
                    )}
                  </span>
                  <span>{row.text || row.before || row.label || row.id}</span>
                  <small>
                    <span data-status={row.status}>{statuses[row.status]}</span> ·{' '}
                    {row.retake
                      ? row.retake.neighbour
                        ? 'Соседняя реплика'
                        : row.retake.provider || 'Нет дубля'
                      : seconds(row.durationMs)}
                  </small>
                </button>
              ))}
            </div>
          </section>
          <div className="pause-focus" ref={detail}>
            <Details
              key={[current.id, current.hash, current.previous].join('/')}
              row={current}
              run={data.run}
            />
            <button
              className="btn pause-back"
              onClick={() => queue.current?.scrollIntoView({ block: 'start' })}
            >
              К списку реплик
            </button>
          </div>
        </div>
      )}
    </>
  )
}

export function Pauses() {
  const { data, error, reload } = useQuery(loadReport)
  const [retakes, setRetakes] = useState(false)
  const { busy, run } = useTask()
  const owner = useStudio((s) => isLocal && s.info?.team.me.role === 'owner')
  const setDialog = useStudio((s) => s.setDialog)
  const [submitted, setSubmitted] = useState('')
  const [failure, setFailure] = useState('')
  const job = useStudio((s) =>
    s.jobs.find(
      (j) =>
        j.key === submitted ||
        (j.title === 'Синхронизация по паузам' && ['waiting', 'running'].includes(j.state)),
    ),
  )
  const working = busy || !!submitted || !!job
  const tracked = useRef('')
  useEffect(() => {
    if (job?.state === 'waiting' || job?.state === 'running') {
      tracked.current = job.key
      setFailure('')
    } else if (tracked.current || (job && job.key === submitted)) {
      tracked.current = ''
      if (job?.state === 'failed') setFailure(job.message || 'Не удалось проверить паузы')
      setSubmitted('')
      reload()
    }
  }, [job, submitted, reload])

  const start = () =>
    run(async () => {
      if (
        !confirm(
          'Проверить все подключённые дубли и подогнать речь под паузы оригинала? После проверки обновится отчёт. Озвучка в игре останется прежней.',
        )
      )
        return
      const state = useStudio.getState()
      await state.save()
      if (useStudio.getState().dialog !== 'pauses') return
      const key = await api<string>('pauseRun')
      setFailure('')
      setSubmitted(key)
      await state.poll()
    })

  const rows = data?.rows ?? []
  const ready = rows.filter((r) => r.status === 'ready').length
  return (
    <div className="wf-list pause-report">
      <div className="wf-actions">
        <button className="btn" aria-pressed={!retakes} onClick={() => setRetakes(false)}>
          Проверка пауз
        </button>
        <button className="btn" aria-pressed={retakes} onClick={() => setRetakes(true)}>
          Перезапись
        </button>
      </div>
      {retakes && data ? (
        <Retakes pauses={data} render={(report) => <Results key={report.run} data={report} />} />
      ) : (
        <>
          <div className="wf-between">
            <div className="pause-counts">
              <div>
                <small>Проверено</small>
                <strong>{data?.scanned.toLocaleString('ru-RU') ?? '—'}</strong>
              </div>
              <div>
                <small>Риск обрыва</small>
                <strong className="warn">{data ? rows.length : '—'}</strong>
              </div>
              <div>
                <small>Готово</small>
                <strong className="good">{data ? ready : '—'}</strong>
              </div>
              <div>
                <small>На проверку</small>
                <strong>{data ? rows.length - ready : '—'}</strong>
              </div>
            </div>
            <div className="wf-actions">
              <button className="btn" onClick={reload} disabled={busy}>
                <RefreshCw size={14} /> Обновить
              </button>
              {owner && (
                <button className="btn primary" disabled={working} onClick={start}>
                  <SlidersHorizontal size={14} />{' '}
                  {working ? 'В работе…' : 'Синхронизировать и проверить'}
                </button>
              )}
            </div>
          </div>
          {working && (
            <div className="wf-between">
              <span role="status">
                {job?.message || 'Проверка в очереди. Результаты обновятся после завершения.'}
              </span>
              <button className="btn" onClick={() => setDialog('jobs')}>
                Открыть очередь
              </button>
            </div>
          )}
          {error && <p role="alert">{error}</p>}
          {failure && <p role="alert">{failure}</p>}
          {!data && !error && <p role="status">Загружаем отчёт о паузах…</p>}
          {data && (
            <>
              {data.stale && (
                <p className="warn">
                  Подключённый пакет изменился. Показаны результаты прошлой проверки.
                </p>
              )}
              {!data.run ? (
                <p className="muted">
                  Студия найдёт речь в паузах оригинала, подберёт монтаж и проверит слова в режиме «Как
                  в игре».
                  {owner
                    ? ' Проверка идёт локально и не меняет озвучку игры.'
                    : ' Запустить проверку может владелец на компьютере студии.'}
                </p>
              ) : !rows.length ? (
                <p>Реплик с риском обрыва не найдено.</p>
              ) : (
                <Results key={data.run} data={data} />
              )}
            </>
          )}
        </>
      )}
    </div>
  )
}
