import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArrowUpRight,
  ChevronLeft,
  ChevronRight,
  Play,
  Square,
  Check,
  Plus,
  EyeOff,
  Undo2,
} from 'lucide-react'
import { useSample } from '@/features/generation/hooks'
import { useStudio, notice } from '@/app/store'
import { api } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { goToLine, timestamp, useTask } from '../shared/useTask'
import type { GameEvents, MissLog } from './types'
import { BatchBar, BatchProgress, PageCheck, useMissSelection } from './MissSelection'

const groups: Record<string, string> = {
  police: 'Вся полиция открытого мира',
  patrol: 'Патрульные',
  center: 'Диспетчерская',
  heli: 'Вертолёт',
  ped: 'Прохожие',
  catalog: 'Основной каталог',
  scene: 'Катсцены',
  unknown: 'Вне каталога',
}
const editions: Record<string, string> = {
  live: 'Основная',
  pause: 'Паузы',
  retake: 'Перезапись',
  stream: 'Выпуск',
  pack: 'Пакет',
}
function edition(id: string) {
  const [kind, name] = id.split(':')
  return [editions[kind] ?? kind, name].filter(Boolean).join(' · ')
}

export type BuildStatus = { remaining: number; published?: number | null }

function key(pid: number, session: number | null | undefined) {
  return [pid, session ?? 0].join('/')
}
function voiceName(name?: string) {
  const parts = name?.match(/^(\d+)_l_([fm])_/)
  if (!parts) return name
  const title =
    name?.includes('_dispatch_') && !name.includes('_cop_')
      ? 'Диспетчер'
      : parts[2] === 'm'
        ? 'Патрульный'
        : 'Патрульная'
  return title + ' № ' + Number(parts[1])
}

export function Misses({
  eventKey,
  session,
  onBuild,
}: {
  eventKey: string
  session?: GameEvents['session']
  onBuild: (summary?: BuildStatus) => void
}) {
  const { busy, run } = useTask()
  const { play, playing, stop } = useSample()
  const role = useStudio((s) => s.info?.team.me.role)
  const ready = useStudio((s) => s.info?.recognition)
  const canEdit = role === 'owner' || role === 'editor'
  const [lastHidden, setLastHidden] = useState<MissLog['items'][number]>()
  const [picked, setPicked] = useState(false)
  const [group, setGroup] = useState('')
  const [build, setBuild] = useState('')
  const [checkBuild, setCheckBuild] = useState('')
  const table = checkBuild || build || 'live'
  const [order, setOrder] = useState('frequency')
  const [unresolved, setUnresolved] = useState(true)
  const [selected, setSelected] = useState('')
  const [input, setInput] = useState('')
  const [search, setSearch] = useState('')
  const [offset, setOffset] = useState(0)
  const markedIds = useRef<string[]>([])
  const current = session?.pid ? key(session.pid, session.session_ms) : ''
  const selection = selected === 'current' ? current : selected
  useEffect(() => {
    if (input.trim() === search) return
    const timer = window.setTimeout(() => {
      setOffset(0)
      setSearch(input.trim())
    }, 220)
    return () => window.clearTimeout(timer)
  }, [input, search])
  const {
    data: log,
    error,
    reload,
  } = useQuery(
    useCallback(async () => {
      const [pid, session_ms] = selection.split('/').map(Number)
      const response = await api<{ missing: MissLog }>('liveStatus', {
        missing: true,
        ...(markedIds.current.length && { ids: markedIds.current }),
        ...(selection && { pid, session_ms }),
        ...(build && { build }),
        ...(checkBuild && { checkBuild }),
        unresolved,
        order,
        group,
        picked,
        search,
        offset,
        limit: 50,
      })
      return response.missing
    }, [unresolved, selection, search, offset, order, group, picked, build, checkBuild]),
  )
  useEffect(() => {
    onBuild(
      (build || checkBuild || selection) && log
        ? {
            remaining: log.remaining,
            published: table === 'live' || log.buildError ? undefined : (log.buildPublished ?? null),
          }
        : undefined,
    )
  }, [build, checkBuild, selection, table, log, onBuild])
  const previous = useRef(eventKey)
  useEffect(() => {
    if (previous.current !== eventKey) {
      previous.current = eventKey
      reload()
    }
  }, [eventKey, reload])
  const resolved = new Set(log?.resolved)
  const batch = useMissSelection(log)
  useEffect(() => {
    markedIds.current = Array.from(batch.marked.keys())
  }, [batch.marked])
  const setHidden = (item: MissLog['items'][number], hidden: boolean) =>
    run(async () => {
      if (hidden && playing === item.id) stop()
      try {
        await useStudio.getState().hide(hidden, item.id)
        if (hidden) batch.toggle([item.id], false)
        setLastHidden(hidden ? item : undefined)
      } finally {
        reload()
      }
    })
  const builds = log?.builds ?? []
  const tables = builds.filter((b) => b.id !== 'live' && b.table !== false)
  const showBuilds = !!build || !!checkBuild || builds.some((b) => b.id !== 'live')
  const showCurrent =
    !!current &&
    (!build || build === 'live' || log?.sessions.some((s) => key(s.pid, s.session_ms) === current))
  const sessions = (log?.sessions ?? []).filter(
    (s) => !showCurrent || key(s.pid, s.session_ms) !== current,
  )
  const failed = builds.filter((b) => b.failed).map((b) => edition(b.id))
  return (
    <>
      {showBuilds && (
        <div className="wf-grid">
          <label className="wf-field">
            История
            <select
              aria-label="История"
              className="miss-build"
              title={build ? edition(build) : 'Все сборки без повторного учёта копий'}
              value={build}
              onChange={(e) => {
                stop()
                setBuild(e.target.value)
                setSelected('')
                setOffset(0)
              }}
            >
              <option value="">Все сборки</option>
              {build && !builds.some((b) => b.id === build) && (
                <option value={build}>{edition(build)}</option>
              )}
              {builds.map((b) => (
                <option key={b.id} value={b.id}>
                  {edition(b.id)} · × {b.total}
                </option>
              ))}
            </select>
          </label>
          <label className="wf-field">
            Проверять подмены
            <select
              aria-label="Проверять подмены"
              className="miss-build"
              title={checkBuild ? edition(checkBuild) : 'Автоматически по выбранной истории'}
              value={checkBuild}
              onChange={(e) => {
                stop()
                setCheckBuild(e.target.value)
                setOffset(0)
              }}
            >
              <option value="">
                {build && build !== 'live' ? 'Авто · основная и выбранная' : 'Авто · основная'}
              </option>
              <option value="live">Только основная</option>
              {checkBuild && checkBuild !== 'live' && !tables.some((b) => b.id === checkBuild) && (
                <option value={checkBuild}>{edition(checkBuild)}</option>
              )}
              {tables.map((b) => (
                <option key={b.id} value={b.id}>
                  {edition(b.id)}
                </option>
              ))}
            </select>
          </label>
        </div>
      )}
      <div className="wf-grid miss-filters">
        <select
          aria-label="Порядок пропусков"
          value={order}
          onChange={(e) => {
            setOrder(e.target.value)
            setOffset(0)
          }}
        >
          <option value="frequency">Сначала частые</option>
          <option value="recent">Сначала недавние</option>
        </select>
        <select
          aria-label="Источник реплики"
          value={group}
          onChange={(e) => {
            setGroup(e.target.value)
            setOffset(0)
          }}
        >
          <option value="">Все источники</option>
          {Object.entries(groups).map(([k, name]) => (
            <option key={k} value={k}>
              {name}
            </option>
          ))}
        </select>
      </div>
      <div className="wf-grid miss-filters">
        <select
          aria-label="Игровой сеанс"
          value={selected}
          onChange={(e) => {
            setSelected(e.target.value)
            setOffset(0)
          }}
        >
          <option value="">Все сеансы</option>
          {showCurrent && (
            <option value="current">
              {session?.connected ? 'Текущий' : 'Последнее подключение'} · PID {session?.pid}
            </option>
          )}
          {selected &&
            selected !== 'current' &&
            !sessions.some((s) => key(s.pid, s.session_ms) === selected) && (
              <option value={selected}>PID {selected.split('/')[0]}</option>
            )}
          {sessions.map((s) => {
            const value = key(s.pid, s.session_ms)
            return (
              <option key={value} value={value}>
                {timestamp((s.session_ms || s.at_ms) / 1000)} · PID {s.pid} · × {s.total}
                {!build && showBuilds && s.builds?.length
                  ? ' · ' + s.builds.map(edition).join(', ')
                  : ''}
              </option>
            )
          })}
        </select>
        <input
          type="search"
          aria-label="Поиск по журналу"
          placeholder="Реплика, персонаж, метка или ID"
          maxLength={160}
          value={input}
          onChange={(e) => setInput(e.target.value)}
        />
      </div>
      <div className="wf-between">
        <small role="status">
          {log
            ? 'Разных пропусков ' + log.unique + ' · воспроизведений ' + log.total
            : error
              ? ''
              : 'Загружаем журнал…'}
        </small>
        <button
          className="btn"
          aria-pressed={picked}
          onClick={() => {
            setOffset(0)
            setPicked(!picked)
          }}
        >
          Выбрано в озвучку · {log?.selected ?? '…'}
        </button>
        <label className="wf-check">
          <input
            type="checkbox"
            checked={unresolved}
            onChange={(e) => {
              setUnresolved(e.target.checked)
              setOffset(0)
            }}
          />{' '}
          Только без подмены
        </label>
        {canEdit && <PageCheck selection={batch} disabled={busy || !log} />}
        {canEdit && lastHidden && (
          <button
            className="btn miss-undo"
            title={'Вернуть ' + (lastHidden.label || lastHidden.id)}
            disabled={busy}
            onClick={() => setHidden(lastHidden, false)}
          >
            <Undo2 size={14} /> Вернуть скрытую
          </button>
        )}
      </div>
      {canEdit && (
        <BatchBar
          selection={batch}
          ready={!!ready}
          busy={busy || !log}
          submit={(action) =>
            run(async () => {
              try {
                await batch.submit(action)
              } finally {
                reload()
              }
            })
          }
        />
      )}
      {batch.jobKey && <BatchProgress jobKey={batch.jobKey} />}
      {error && (
        <p role="alert">
          {error}{' '}
          <button className="btn" onClick={reload}>
            Обновить
          </button>
        </p>
      )}
      {log && (
        <>
          {log.skipped > 0 && <p className="warn">Повреждённых записей в журнале · {log.skipped}</p>}
          {failed.length > 0 && (
            <p className="warn">
              Часть истории может отсутствовать. Не удалось прочитать журнал · {failed.join(', ')}
            </p>
          )}
          {log.buildError && (
            <p className="warn">
              Не удалось проверить дубли этой сборки. Сейчас учитывается только основная таблица.
            </p>
          )}
          {log.buildMissing && <p className="warn">Сборка больше не найдена. Выбери другой журнал.</p>}
          {table !== 'live' && log.buildPublished != null && (
            <small>
              {checkBuild
                ? 'Учитываются только дубли выбранной сборки. Очередь озвучки общая.'
                : 'Подмены проверены по выбранной сборке и основной таблице. Очередь озвучки общая.'}
            </small>
          )}
          {log.discovery && <p className="warn">{log.discovery}</p>}
          {log.sceneError && <p className="warn">Не удалось прочитать список катсцен.</p>}
          {!log.unique ? (
            <p>Пропусков пока нет. Сюда попадут распознанные реплики без подмены.</p>
          ) : unresolved && !log.remaining ? (
            <p>Для всех записанных пропусков подключены дубли.</p>
          ) : (
            !log.matched && (
              <p>
                {picked
                  ? 'Здесь пока нет выбранных реплик. Сними фильтр и нажми «В озвучку» рядом с нужной фразой.'
                  : 'По запросу ничего не найдено.'}
              </p>
            )
          )}
          <div className="wf-misses" key={log.offset}>
            {log.items.map((item) => {
              const title = groups[item.group] || 'Реплика'
              const ambient = item.label?.startsWith('AMBIENT_')
              const decoding = item.recognition === 'pending'
              const checked = batch.marked.has(item.id)
              const sources =
                item.builds?.map(
                  (b) => edition(b.id) + (item.builds!.length > 1 ? ' × ' + b.count : ''),
                ) ?? []
              const content = (
                <>
                  <div className="wf-between">
                    <small>
                      <b className="miss-count">× {item.count}</b> {title} ·{' '}
                      {timestamp(item.at_ms / 1000)}
                    </small>
                    {resolved.has(item.id) && (
                      <span className="good">
                        {table !== 'live' && !log.buildError
                          ? item.inBuild
                            ? 'В сборке'
                            : 'В основной таблице'
                          : 'Дубль подключён'}
                      </span>
                    )}
                    {!resolved.has(item.id) && item.inLive && (
                      <span className="warn">В основной таблице есть дубль</span>
                    )}
                  </div>
                  <span>
                    {item.text ||
                      item.en ||
                      (ambient ? 'Послушать и подготовить перевод' : 'Русский текст отсутствует')}
                  </span>
                  {!build && showBuilds && sources.length > 0 && (
                    <small className="miss-origins" title={sources.join(' · ')}>
                      {sources.slice(0, 2).join(' / ')}
                      {sources.length > 2 && ' +' + (sources.length - 2)}
                    </small>
                  )}
                  <small className="mono" title={item.label || item.id}>
                    {ambient
                      ? [voiceName(item.speaker), item.label?.split('_').at(-1)]
                          .filter(Boolean)
                          .join(' · ')
                      : item.label || item.id}
                    {item.source === 'catalog' && <ArrowUpRight size={13} />}
                  </small>
                </>
              )
              return (
                <article className="wf-card miss-row" data-checked={checked} key={item.id}>
                  <div className="miss-body">
                    {canEdit && (
                      <label className="wf-check miss-select">
                        <input
                          type="checkbox"
                          checked={checked}
                          aria-label={'Отметить ' + (item.label || item.id)}
                          disabled={busy || !batch.eligible.includes(item.id)}
                          onChange={(e) => batch.toggle([item.id], e.target.checked)}
                        />
                      </label>
                    )}
                    {item.source === 'catalog' ? (
                      <button
                        className="miss-open"
                        disabled={busy}
                        onClick={() =>
                          run(() => {
                            stop()
                            return goToLine(item.id)
                          })
                        }
                      >
                        {content}
                      </button>
                    ) : (
                      <div className="wf-list">{content}</div>
                    )}
                  </div>
                  <div className="wf-actions">
                    {(item.playable || item.source === 'opening') && (
                      <button
                        className="btn"
                        aria-pressed={playing === item.id}
                        onClick={() =>
                          play(item.id, () =>
                            item.source === 'opening'
                              ? api<Blob>('sceneAudio', { id: item.id })
                              : api<Blob>('audio', { id: item.id, take: '' }),
                          )
                        }
                      >
                        {playing === item.id ? <Square size={13} /> : <Play size={13} />}{' '}
                        {playing === item.id
                          ? 'Стоп'
                          : item.source === 'opening'
                            ? 'Катсцена'
                            : 'Оригинал'}
                      </button>
                    )}
                    {item.recognition && ready && canEdit && (
                      <button
                        className="btn"
                        disabled={busy || decoding}
                        onClick={() =>
                          run(async () => {
                            await api('originalSpeech', { id: item.id })
                            reload()
                            notice('GigaAM · оригинал добавлен в очередь распознавания')
                          })
                        }
                      >
                        {decoding ? 'Распознаём…' : 'Распознать'}
                      </button>
                    )}
                    {canEdit && ((!resolved.has(item.id) && !item.inLive) || item.pickedBy) && (
                      <button
                        className="btn"
                        disabled={busy}
                        aria-pressed={!!item.pickedBy}
                        onClick={() =>
                          run(async () => {
                            await api('missPick', { id: item.id, picked: !item.pickedBy })
                            reload()
                          })
                        }
                      >
                        {item.pickedBy ? <Check size={14} /> : <Plus size={14} />}{' '}
                        {item.pickedBy ? 'Убрать из очереди' : 'В озвучку'}
                      </button>
                    )}
                    {canEdit && item.source === 'catalog' && (
                      <button
                        className="btn miss-hide"
                        title="Скрыть из каталога и журнала пропусков"
                        disabled={busy}
                        onClick={() => setHidden(item, true)}
                      >
                        <EyeOff size={14} /> Скрыть
                      </button>
                    )}
                    {item.pickedBy && <small>Выбор · {item.pickedBy}</small>}
                  </div>
                </article>
              )
            })}
          </div>
          {log.matched > 0 && (
            <div className="wf-between">
              <small>
                {log.offset + 1}–{log.offset + log.items.length} из {log.matched}
              </small>
              {log.matched > log.limit && (
                <div className="wf-actions">
                  <button
                    className="btn"
                    disabled={!log.offset}
                    onClick={() => setOffset(Math.max(0, log.offset - log.limit))}
                  >
                    <ChevronLeft size={14} /> Назад
                  </button>
                  <button
                    className="btn"
                    disabled={log.offset + log.limit >= log.matched}
                    onClick={() => setOffset(log.offset + log.limit)}
                  >
                    Дальше <ChevronRight size={14} />
                  </button>
                </div>
              )}
            </div>
          )}
        </>
      )}
    </>
  )
}
