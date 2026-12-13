import { useStudio } from '@/app/store'
import { Modal } from '@/shared/ui'
import { Team } from './team/Team'
import { Live } from './live/Live'
import { usePollGame } from './live/useGameStatus'
import { Queue } from './queue/Queue'
import { Build } from './build/Build'
import { Comparison } from './comparison/Comparison'
import { Matches } from './matches/Matches'
import { Pauses } from './pauses/Pauses'
import { Gallery } from './Gallery'
import './workflow.css'

export function WorkflowDialogs() {
  const dialog = useStudio((s) => s.dialog)
  const setDialog = useStudio((s) => s.setDialog)
  const info = useStudio((s) => s.info)
  usePollGame(Boolean(info))
  if (!info || !dialog) return null
  const owner = info.team.me.role === 'owner'
  const view = {
    gallery: ['Галерея голосов', <Gallery />],
    team: ['Команда', <Team />],
    discussion: ['Обсуждение', <Team discussion />],
    jobs: ['Очередь студии', <Queue />],
    build: ['Сборка пакета', owner ? <Build /> : <p>Пакет собирает владелец студии.</p>],
    live: ['Реплики в игре', <Live />],
    gaps: ['Пропуски в игре', <Live gaps />],
    comparison: ['100 реплик · Сравнение голосов', <Comparison />],
    matches: ['Сходство с оригиналом', <Matches />],
    pauses: ['Синхронизация пауз', <Pauses />],
  } as const
  if (!Object.hasOwn(view, dialog)) return null
  const [title, content] = view[dialog as keyof typeof view]
  return (
    <Modal
      title={title}
      onClose={() => setDialog(null)}
      wide={['comparison', 'matches', 'gallery', 'pauses'].includes(dialog)}
    >
      <div className="wf" key={dialog}>
        {content}
      </div>
    </Modal>
  )
}
