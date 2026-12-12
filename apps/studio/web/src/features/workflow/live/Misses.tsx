import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowUpRight, ChevronLeft, ChevronRight, Play, Square, Check, Plus } from 'lucide-react'
import { useSample } from '@/features/generation/hooks'
import { useStudio, notice } from '@/app/store'
import { api } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { goToLine, timestamp, useTask } from '../shared/useTask'
import type { GameEvents, MissLog } from './types'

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

export function Misses({ eventKey, session }: { eventKey: string; session?: GameEvents['session'] }) {
  const { busy, run } = useTask()
  const { play, playing, stop } = useSample()
  const role = useStudio((s) => s.info?.team.me.role)
  const ready = useStudio((s) => s.info?.recognition)
  const jobs = useStudio((s) => s.jobs)
  const [picked, setPicked] = useState(false)
  const [group, setGroup] = useState('')
  const [order, setOrder] = useState('frequency')
  const [unresolved, setUnresolved] = useState(true)
  const [selected, setSelected] = useState('')
  const [input, setInput] = useState('')
  const [search, setSearch] = useState('')
  const [offset, setOffset] = useState(0)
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
        ...(selection && { pid, session_ms }),
        unresolved,
        order,
        group,
        picked,
        search,
        offset,
        limit: 50,
      })
      return response.missing
    }, [unresolved, selection, search, offset, order, group, picked]),
  )
  const previous = useRef(eventKey)
  useEffect(() => {
    if (previous.current !== eventKey) {
      previous.current = eventKey
      reload()
    }
  }, [eventKey, reload])
  const resolved = new Set(log?.resolved)
  const sessions = (log?.sessions ?? []).filter((s) => key(s.pid, s.session_ms) !== current)
  return (
    <>
      <div className="wf-grid">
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
      <div className="wf-grid">
        <select
          aria-label="Игровой сеанс"
          value={selected}
          onChange={(e) => {
            setSelected(e.target.value)
            setOffset(0)
          }}
        >
          <option value="">Все сеансы</option>
          {current && (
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
      </div>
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
              const decoding = jobs.some(
                (j) =>
                  j.line === item.id &&
                  j.title.startsWith('GigaAM') &&
                  ['waiting', 'running'].includes(j.state),
              )
              const content = (
                <>
                  <div className="wf-between">
                    <small>
                      <b className="miss-count">× {item.count}</b> {title} ·{' '}
                      {timestamp(item.at_ms / 1000)}
                    </small>
                    {resolved.has(item.id) && <span className="good">Дубль подключён</span>}
                  </div>
                  <span>
                    {item.text ||
                      item.en ||
                      (ambient ? 'Послушать и подготовить перевод' : 'Русский текст отсутствует')}
                  </span>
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
                <article className="wf-card miss-row" key={item.id}>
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
                    content
                  )}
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
                    {ambient &&
                      !item.en &&
                      !item.text &&
                      ready &&
                      (role === 'owner' || role === 'editor') && (
                        <button
                          className="btn"
                          disabled={busy || decoding}
                          onClick={() =>
                            run(async () => {
                              await api('originalSpeech', { id: item.id })
                              notice('GigaAM · оригинал добавлен в очередь распознавания')
                            })
                          }
                        >
                          {decoding ? 'Распознаём…' : 'Распознать'}
                        </button>
                      )}
                    {(role === 'owner' || role === 'editor') &&
                      (!resolved.has(item.id) || item.pickedBy) && (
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
