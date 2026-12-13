import { useCallback, useState } from 'react'
import { RefreshCw, Radio, SplitSquareHorizontal } from 'lucide-react'
import { api } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import { goToLine, useTask } from '../shared/useTask'
import { useQuery } from '../shared/useQuery'
import { Misses, type BuildStatus } from './Misses'
import { actions, canPublish, type GameEvent, type LiveStatus } from './types'
import { useGame } from './useGameStatus'
import { Session } from './Session'

function EventCard({ marked, event }: { marked?: boolean; event?: GameEvent | null }) {
  const { busy, run } = useTask()
  return (
    <button
      className="wf-card"
      onClick={() => event && run(() => goToLine(event.id))}
      disabled={busy || event?.label == null}
    >
      <small>{marked ? 'Отметка · Ctrl + Alt + V' : 'Последняя реплика'}</small>
      <strong>
        {event
          ? event.label || event.text || event.scene || event.id
          : marked
            ? 'Пока нет отметки'
            : 'Ожидание игры'}
      </strong>
      {event && (
        <small>
          {new Date(event.at_ms).toLocaleString('ru-RU')} · {event.replaced ? 'подмена' : 'оригинал'}
          {event.scene ? ' · ' + event.scene : event.label == null ? ' · вне каталога' : ''}
        </small>
      )}
    </button>
  )
}

export function Live({ gaps = false }: { gaps?: boolean }) {
  const row = useStudio((s) => s.row)
  const info = useStudio((s) => s.info)
  const setDialog = useStudio((s) => s.setDialog)
  const take = useStudio((s) => s.take)
  const [expanded, setExpanded] = useState(gaps)
  const [build, setBuild] = useState<BuildStatus>()
  const [version, setVersion] = useState(0)
  const { busy, run } = useTask()
  const id = row?.id
  const {
    data: state,
    error,
    reload,
  } = useQuery(
    useCallback(() => (id ? api<LiveStatus>('liveStatus', { id }) : Promise.resolve(undefined)), [id]),
  )
  const { events, failed } = useGame()
  const latest = events ?? state
  const slice = expanded ? build : undefined
  const last = latest?.last
  const refresh = () => {
    setVersion((n) => n + 1)
    reload()
  }
  const owner = info?.team.me.role === 'owner'
  const single = row?.status === 'single'
  const approved = state && canPublish(state, single, take?.id)
  const change = (action: keyof typeof actions) =>
    run(async () => {
      if (!state || id !== useStudio.getState().row?.id) return
      if (action === 'publish' && !canPublish(state, single, useStudio.getState().take?.id)) return
      try {
        await api('live', {
          id,
          action,
          revision: state.revision,
          take: action === 'publish' ? state.selected : undefined,
        })
        notice(actions[action])
        await useStudio.getState().refresh()
      } finally {
        refresh()
      }
    })
  return (
    <div className="wf-list">
      <div className="wf-between">
        <span>
          {gaps
            ? 'Запись пропусков ведётся автоматически'
            : state
              ? 'В таблице ' + state.tracked + ' · с подменой ' + state.published
              : 'Реплики в игре'}
        </span>
        <div className="wf-actions">
          {!gaps && (
            <button className="btn" disabled={busy} onClick={() => setDialog('pauses')}>
              <SplitSquareHorizontal size={14} /> Синхронизация пауз
            </button>
          )}
          <button className="btn" disabled={busy} onClick={refresh}>
            <RefreshCw size={14} /> Обновить
          </button>
        </div>
      </div>
      {gaps && (
        <div className="miss-totals">
          <div>
            <small>В индексе</small>
            <strong>
              {latest?.globalIndex && 'covered' in latest.globalIndex
                ? latest.globalIndex.covered.toLocaleString('ru-RU')
                : '—'}
            </strong>
          </div>
          <div>
            <small>{slice ? 'Без подмены в отборе' : 'Без подмены'}</small>
            <strong>{(slice?.remaining ?? latest?.waiting)?.toLocaleString('ru-RU') ?? '—'}</strong>
          </div>
          <div>
            <small>{slice?.published !== undefined ? 'Дублей в сборке' : 'Подключено дублей'}</small>
            <strong>
              {(slice?.published !== undefined
                ? slice.published
                : latest?.publishedTotal
              )?.toLocaleString('ru-RU') ?? '—'}
            </strong>
          </div>
        </div>
      )}
      {!gaps && latest?.session && (
        <Session
          session={latest.session}
          catalogLines={latest.catalogLines}
          disk={latest.globalIndex === undefined ? state?.globalIndex : latest.globalIndex}
        />
      )}
      {!gaps && (
        <div className="wf-grid">
          <EventCard marked event={latest?.marked} />
          <EventCard event={last} />
        </div>
      )}
      {(failed || latest?.eventError) && (
        <p role="alert">Событие недоступно. Запрос повторится автоматически.</p>
      )}
      <details open={expanded} onToggle={(e) => setExpanded(e.currentTarget.open)}>
        <summary>{gaps ? 'Очередь на озвучку' : 'Журнал пропусков'}</summary>
        {expanded && (
          <Misses
            session={latest?.session}
            onBuild={setBuild}
            eventKey={[
              version,
              latest?.session?.pid,
              latest?.session?.misses,
              latest?.session?.connected,
              latest?.missingRevision ?? last?.at_ms,
            ].join('/')}
          />
        )}
      </details>
      {error && <p role="alert">{error}</p>}
      {gaps && latest?.session && (
        <details>
          <summary>Подключение и индекс игры</summary>
          <Session
            session={latest.session}
            catalogLines={latest.catalogLines}
            disk={latest.globalIndex}
          />
        </details>
      )}
      {!gaps && row && state && (
        <section className="wf-card">
          <div className="wf-between">
            <strong>{row.label || row.wave}</strong>
            <span className={state.active ? 'good' : 'muted'}>
              {state.active ? 'Дубль в игре' : state.watching ? 'Оригинал' : 'Нет в таблице'}
            </span>
          </div>
          <p>
            {!owner
              ? 'Публиковать дубли и менять отслеживание может владелец.'
              : !single
                ? 'У реплики нет однозначного звука.'
                : approved
                  ? 'Будет опубликован выбранный и принятый дубль.'
                  : state.selected
                    ? 'Для публикации выбери принятый дубль в списке.'
                    : 'Выбери дубль и нажми «Принять в пакет».'}
          </p>
          {owner && (
            <>
              <div className="wf-actions">
                {!state.watching && single && (
                  <button className="btn" disabled={busy} onClick={() => change('watch')}>
                    Отслеживать
                  </button>
                )}
                {state.active && (
                  <button className="btn" disabled={busy} onClick={() => change('remove')}>
                    Вернуть оригинал
                  </button>
                )}
                <button
                  className="btn primary"
                  disabled={!approved || busy}
                  onClick={() => change('publish')}
                >
                  <Radio size={16} /> {state.active ? 'Обновить дубль' : 'Включить дубль'}
                </button>
              </div>
              <small>
                {!state.indexed && !state.watching && single
                  ? 'При первом добавлении построится индекс Opus. '
                  : ''}
                Изменение вступит в силу при следующем воспроизведении. Выбор для пакета сохранится.
              </small>
              <button className="btn" disabled={busy} onClick={() => change('collect')}>
                Добавить все готовые индексы
              </button>
              <small>Включает отслеживание новых реплик. Опубликованные дубли сохранятся.</small>
            </>
          )}
        </section>
      )}
      <details>
        <summary>Как подключить {info?.runtime ?? 'игру'}</summary>
        <p>Запусти Play-Voice.cmd. Для собственного способа запуска укажи путь к каталогу live.</p>
        {info?.root && <code>VICTORY_VOICE_DIR={info.root}\\live</code>}
        <p>Сразу после фразы нажми Ctrl + Alt + V в окне игры, затем выбери отметку в студии.</p>
      </details>
    </div>
  )
}
