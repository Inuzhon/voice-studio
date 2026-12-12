import type { GameEvents } from './types'
import { goToLine, useTask } from '../shared/useTask'

const format = (n: number) => n.toLocaleString('ru-RU')

function coverage(lines: number, total?: number) {
  if (!total || lines > total) return format(lines)
  const percent = ((100 * lines) / total).toLocaleString('ru-RU', { maximumFractionDigits: 2 })
  return format(lines) + ' из ' + format(total) + ' (' + percent + ' %)'
}

export function Session({
  session: s,
  catalogLines,
  disk,
}: {
  session: NonNullable<GameEvents['session']>
  catalogLines?: number
  disk?: GameEvents['globalIndex']
}) {
  const { busy, run } = useTask()
  const id = s.last_miss
  const lines = s.global_lines
  return (
    <section className="wf-card">
      <div className="wf-between">
        <strong className={s.connected ? 'good' : ''}>
          {s.connected ? 'Игра подключена' : s.pid ? 'Сеанс завершён' : 'Прямой связи нет'}
        </strong>
        {s.pid > 0 && (
          <small>
            PID {s.pid} · Пропусков за подключение {format(s.misses)}
          </small>
        )}
      </div>
      {disk !== undefined && (
        <div className="wf-between">
          <span>Глобальный индекс на диске</span>
          {!disk || 'error' in disk ? (
            <small className="warn">
              {disk ? 'Проверь файлы индекса' : 'Не найден'} · sh start.sh --ensure-global
            </small>
          ) : (
            <strong title={'Пар пакетов ' + format(disk.anchors) + ' · ' + disk.hash}>
              {coverage(disk.covered, disk.eligible)}
            </strong>
          )}
        </div>
      )}
      {s.pid > 0 && (
        <>
          <div className="wf-between">
            <span>{s.connected ? 'Загружено игрой' : 'Индекс в последнем сеансе'}</span>
            <strong className={lines && s.connected ? 'good' : lines === 0 ? 'warn' : 'muted'}>
              {lines == null
                ? s.anchors || s.mono || s.dual || s.stereo
                  ? 'Эта версия игры не сообщает покрытие'
                  : 'Нет данных от игры'
                : lines === 0
                  ? 'Не загружен'
                  : coverage(
                      lines,
                      disk && 'eligible' in disk && disk.covered === lines
                        ? disk.eligible
                        : catalogLines,
                    )}
            </strong>
          </div>
          {lines != null && lines > 0 && (
            <small>
              Распознаваемые записи игры
              {s.global_pairs != null ? ' · пар пакетов ' + format(s.global_pairs) : ''}
            </small>
          )}
          <small>
            {lines === 0 && 'Распознавание ограничено таблицей подмены. '}
            Счётчик учитывает повторы распознанных реплик без подмены с момента подключения. Журнал
            объединяет повторы и хранит прошлые сеансы.
          </small>
        </>
      )}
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
