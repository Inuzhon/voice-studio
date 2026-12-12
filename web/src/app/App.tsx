import { lazy, Suspense, useCallback, useState } from 'react'
import { Library } from '@/features/catalog/Library'
import { ClipTitle, LineEditor } from '@/features/draft/LineEditor'
import { AudioDeck, Takes } from '@/features/audio'
import { GenerationPanel } from '@/features/generation'
import { WorkflowDialogs } from '@/features/workflow'
import { Modal, Toast } from '@/shared/ui'
import { useStudio } from './store'
import { Brand, Footer, Header } from './Header'
import { Session, Preferences } from './Session'
import { useStudioSession } from './useStudioSession'
import './layout.css'

const Scenes = lazy(() => import('@/features/catalog/Scenes').then((m) => ({ default: m.Scenes })))
const Leads = lazy(() => import('@/features/reports').then((m) => ({ default: m.LeadReport })))
const Pilot = lazy(() => import('@/features/reports').then((m) => ({ default: m.PilotReport })))

function Reports() {
  const dialog = useStudio((s) => s.dialog)
  const setDialog = useStudio((s) => s.setDialog)
  const config = {
    leads: ['Люсия и Джейсон', <Leads />],
    pilot: ['Пролог · сравнение', <Pilot />],
    scenes: ['Дубли в кат-сценах', <Scenes />],
  } as const
  if (!dialog || !Object.hasOwn(config, dialog)) return null
  const [title, content] = config[dialog as keyof typeof config]
  return (
    <Modal
      title={title}
      wide
      onClose={() => {
        if (location.pathname === '/leads') history.replaceState(null, '', '/')
        setDialog(null)
      }}
    >
      <Suspense fallback={<p>Загружаем записи…</p>}>{content}</Suspense>
    </Modal>
  )
}
export function App() {
  const { phase, problem, shutdown, retry } = useStudioSession()
  const dialog = useStudio((s) => s.dialog)
  const [panel, setPanel] = useState('editor')
  const showEditor = useCallback(() => setPanel('editor'), [])
  if (phase === 'invite' || phase === 'error')
    return <Session invite={phase === 'invite'} problem={problem} retry={retry} />
  if (phase !== 'open')
    return (
      <div className="splash">
        <div className="stack">
          <Brand />
          <p>{phase === 'stopped' ? 'Студия закрыта. Вкладку можно закрыть.' : 'Открываем каталог…'}</p>
        </div>
      </div>
    )
  return (
    <div className="studio">
      <Header />
      <nav className="mobile-tabs">
        {Object.entries({ library: 'Реплики', editor: 'Редактор', generation: 'Запись' }).map(
          ([id, name]) => (
            <button key={id} className="quiet" aria-pressed={panel === id} onClick={() => setPanel(id)}>
              {name}
            </button>
          ),
        )}
      </nav>
      <main className="workspace" data-panel={panel}>
        <Library onSelect={showEditor} />
        <div className="edit-column">
          <ClipTitle />
          <AudioDeck />
          <LineEditor />
          <Takes />
        </div>
        <aside className="inspector">
          <GenerationPanel />
        </aside>
      </main>
      <Footer />
      <WorkflowDialogs />
      {dialog === 'settings' && <Preferences shutdown={shutdown} />}
      <Reports />
      <Toast />
    </div>
  )
}
