import { useCallback, useState } from 'react'
import { RefreshCw } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api, logout } from '@/shared/api'
import { useQuery } from '../shared/useQuery'
import { useTask } from '../shared/useTask'
import { roles } from './diffs'
import { Members } from './Members'
import { Comment } from './Comment'
import { FeedItem, type Item } from './FeedItem'

type Tab = 'line' | 'pending' | 'all' | 'members'
const tabs: Record<Tab, string> = {
  line: 'Эта реплика',
  pending: 'Предложения',
  all: 'Журнал',
  members: 'Участники',
}

export function Team({ discussion = false }: { discussion?: boolean }) {
  const team = useStudio((s) => s.info!.team)
  const row = useStudio((s) => s.row)
  const owner = team.me.role === 'owner'
  const [tab, setTab] = useState<Tab>(discussion && row ? 'line' : owner ? 'members' : 'pending')
  const { busy, run } = useTask()
  return (
    <div className="wf-list">
      <div className="wf-between">
        <span>
          {team.me.name} · {roles[team.me.role]}
        </span>
        {!owner && (
          <button
            className="btn"
            disabled={busy}
            onClick={() =>
              run(async () => {
                await useStudio.getState().save()
                logout()
              })
            }
          >
            Выйти
          </button>
        )}
      </div>
      <nav className="wf-actions" aria-label="Разделы команды">
        {(Object.keys(tabs) as Tab[])
          .filter((key) => key !== 'members' || owner)
          .map((key) => (
            <button
              key={key}
              className="btn"
              aria-pressed={tab === key}
              disabled={key === 'line' && !row}
              onClick={() => setTab(key)}
            >
              {tabs[key]}
            </button>
          ))}
      </nav>
      {tab === 'members' ? (
        team.enabled ? (
          <Members port={team.port} />
        ) : (
          <p>
            Студия работает локально. Для приглашения участников перезапусти её командой{' '}
            <code>voice-studio.exe --team</code> или <code>sh start.sh</code>.
          </p>
        )
      ) : (
        <Feed tab={tab} line={row?.id ?? ''} setLine={() => setTab('line')} />
      )}
    </div>
  )
}

function Feed({
  tab,
  line,
  setLine,
}: {
  tab: Exclude<Tab, 'members'>
  line: string
  setLine: () => void
}) {
  const revision = useStudio((s) => s.entry?.revision)
  const { busy, run } = useTask()
  const { data, error, reload } = useQuery(
    useCallback(async () => {
      try {
        await useStudio.getState().save()
      } catch (e) {
        if (!useStudio.getState().entry?.conflict) throw e
      }
      if (useStudio.getState().entry?.conflict) await useStudio.getState().reload()
      return api<Item[]>('feed', { id: tab === 'line' ? line : '', pending: tab === 'pending' })
    }, [line, tab]),
  )
  const openLine = async (id: string) => {
    const state = useStudio.getState()
    await state.save()
    if (state.dialog !== useStudio.getState().dialog) return
    await state.select(id)
    if (useStudio.getState().row?.id === id) {
      setLine()
      reload()
    }
  }
  return (
    <>
      {tab === 'line' && line && <Comment key={line} id={line} reload={reload} />}
      <div className="wf-between">
        <small>{data ? data.length + ' записей' : error ? 'Ошибка' : 'Загружаем…'}</small>
        <button
          className="btn"
          disabled={busy}
          onClick={() =>
            run(async () => {
              await useStudio.getState().refresh()
              reload()
            })
          }
        >
          <RefreshCw size={14} /> Обновить
        </button>
      </div>
      {error && <p role="alert">{error}</p>}
      {data?.length === 0 && (
        <p className="muted">
          {tab === 'pending' ? 'Нет предложений на рассмотрении.' : 'Пока нет записей.'}
        </p>
      )}
      {data?.map((item) => (
        <FeedItem key={item.event.id + revision} item={item} openLine={openLine} reload={reload} />
      ))}
    </>
  )
}
