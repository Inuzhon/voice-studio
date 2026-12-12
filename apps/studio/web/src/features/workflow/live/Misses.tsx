import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowUpRight, ChevronLeft, ChevronRight } from 'lucide-react'
import { api } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { goToLine, timestamp, useTask } from '../shared/useTask'
import type { GameEvents, MissLog } from './types'

function key(pid: number, session: number | null | undefined) {
  return [pid, session ?? 0].join('/')
}

export function Misses({ eventKey, session }: { eventKey: string; session?: GameEvents['session'] }) {
  const { busy, run } = useTask()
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
        search,
        offset,
        limit: 50,
      })
      return response.missing
    }, [unresolved, selection, search, offset]),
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
            ? 'Без подмены ' + log.remaining + ' из ' + log.unique + ' · воспроизведений ' + log.total
            : error
              ? ''
              : 'Загружаем журнал…'}
        </small>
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
          {log.sceneError && <p className="warn">Не удалось прочитать список катсцен.</p>}
          {!log.unique ? (
            <p>Пропусков пока нет. Сюда попадут распознанные реплики без подмены.</p>
          ) : unresolved && !log.remaining ? (
            <p>Для всех записанных пропусков подключены дубли.</p>
          ) : (
            !log.matched && <p>По запросу ничего не найдено.</p>
          )}
          <div className="wf-misses" key={log.offset}>
            {log.items.map((item) => {
              const title =
                item.source === 'opening'
                  ? 'Катсцена'
                  : item.source === 'unknown'
                    ? 'Вне каталога'
                    : 'Реплика'
              const content = (
                <>
                  <div className="wf-between">
                    <small>
                      {title} · {timestamp(item.at_ms / 1000)} · × {item.count}
                    </small>
                    {resolved.has(item.id) && <span className="good">Дубль подключён</span>}
                  </div>
                  <span>{item.text || 'Русский текст отсутствует'}</span>
                  <small className="mono">
                    {item.label || item.id}
                    {item.source === 'catalog' && <ArrowUpRight size={13} />}
                  </small>
                </>
              )
              return item.source === 'catalog' ? (
                <button
                  className="wf-card"
                  key={item.id}
                  disabled={busy}
                  onClick={() => run(() => goToLine(item.id))}
                >
                  {content}
                </button>
              ) : (
                <article className="wf-card" key={item.id}>
                  {content}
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
