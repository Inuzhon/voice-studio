import type { GameEvents } from './types'
import { goToLine, useTask } from '../shared/useTask'

export function Session({ session: s }: { session: NonNullable<GameEvents['session']> }) {
  const { busy, run } = useTask()
  const id = s.last_miss
  return (
    <section className="wf-card">
      <div className="wf-between">
        <strong className={s.connected ? 'good' : ''}>
          {s.connected ? 'Игра подключена' : s.pid ? 'Сеанс завершён' : 'Прямой связи нет'}
        </strong>
        {s.pid > 0 && (
          <small>
            PID {s.pid} · Пропуски за сеанс {s.misses}
          </small>
        )}
      </div>
      <small>
        {s.pid
          ? 'Моно ' +
            s.mono +
            ' · В два канала ' +
            s.dual +
            ' · Стерео ' +
            s.stereo +
            ' · Подмена ' +
            (s.dub_frames / 48000).toFixed(1) +
            ' с · Позиций ' +
            s.anchors
          : 'Доступен журнал. Для прямой связи открой студию до запуска игры.'}
      </small>
      {id && (
        <button className="btn" disabled={!s.label || busy} onClick={() => run(() => goToLine(id))}>
          Последний пропуск · {s.text || s.label || id}
        </button>
      )}
    </section>
  )
}
