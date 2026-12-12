import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowUpRight } from 'lucide-react'
import { api } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { goToLine, timestamp, useTask } from '../shared/useTask'
import type { MissLog } from './types'

export function Misses({ eventKey }: { eventKey: string }) {
  const { busy, run } = useTask()
  const [unresolved, setUnresolved] = useState(false)
  const {
    data: log,
    error,
    reload,
  } = useQuery(
    useCallback(
      async () => (await api<{ missing: MissLog }>('liveStatus', { missing: true })).missing,
      [],
    ),
  )
  const previous = useRef(eventKey)
  useEffect(() => {
    if (previous.current !== eventKey) {
      previous.current = eventKey
      reload()
    }
  }, [eventKey, reload])
  if (error)
    return (
      <p role="alert">
        {error}{' '}
        <button className="btn" onClick={reload}>
          Обновить
        </button>
      </p>
    )
  if (!log) return <p role="status">Загружаем журнал…</p>
  const resolved = new Set(log.resolved)
  return (
    <>
      <div className="wf-between">
        <small>
          Без дубля {log.remaining} из {log.unique} · воспроизведений {log.total}
        </small>
        <label className="wf-check">
          <input
            type="checkbox"
            checked={unresolved}
            onChange={(e) => setUnresolved(e.target.checked)}
          />{' '}
          Без дубля
        </label>
      </div>
      {log.skipped > 0 && <p className="warn">Повреждённых записей в журнале · {log.skipped}</p>}
      {log.sceneError && <p className="warn">Не удалось прочитать список катсцен.</p>}
      {!log.unique && <p>Пока нет пропусков. Здесь появятся фразы, прозвучавшие в оригинале.</p>}
      {unresolved && !log.remaining && log.unique > 0 && <p>Все записанные пропуски уже озвучены.</p>}
      <div className="wf-misses">
        {log.items.map((item) => {
          if (unresolved && resolved.has(item.id)) return null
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
      {log.unique > log.items.length && (
        <small>Показаны первые {log.items.length} записей. Сначала идут неозвученные.</small>
      )}
    </>
  )
}
