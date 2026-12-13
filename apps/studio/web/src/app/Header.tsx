import { useState, useRef, useEffect } from 'react'
import {
  AudioLines,
  Boxes,
  ChevronDown,
  Gamepad2,
  ListMusic,
  Package,
  Settings,
  Users,
  ChartNoAxesColumn,
  Clapperboard,
  MicVocal,
  ScanFace,
  SplitSquareHorizontal,
} from 'lucide-react'
import { useStudio } from './store'
import { useGameStatus } from '@/features/workflow'

export function Brand() {
  const runtime = useStudio((s) => s.info?.runtime)
  return (
    <div className="brand">
      <span>
        <AudioLines size={22} strokeWidth={2.5} />
      </span>
      <b>{runtime ?? 'VODKA'}</b>
      <span>Voice Studio</span>
    </div>
  )
}

export function Header() {
  const info = useStudio((s) => s.info)
  const setDialog = useStudio((s) => s.setDialog)
  const jobs = useStudio((s) => s.jobs)
  const [expanded, setExpanded] = useState(false)
  const ref = useRef<HTMLDivElement>(null)
  const { connected, misses, hasMark } = useGameStatus()
  useEffect(() => {
    function close(e: PointerEvent) {
      if (!ref.current?.contains(e.target as Node)) setExpanded(false)
    }
    function escape(e: KeyboardEvent) {
      if (e.key === 'Escape') setExpanded(false)
    }
    document.addEventListener('pointerdown', close)
    document.addEventListener('keydown', escape)
    return () => {
      document.removeEventListener('pointerdown', close)
      document.removeEventListener('keydown', escape)
    }
  }, [])
  if (!info) return null
  const owner = info.team.me.role === 'owner'
  const pending = jobs.filter((j) => ['waiting', 'running'].includes(j.state)).length
  const go = (id: string) => {
    setExpanded(false)
    setDialog(id)
  }
  return (
    <header className="topbar">
      <Brand />
      <div className="row top-tools">
        <div ref={ref} className="menu-anchor">
          <button
            className="quiet"
            aria-expanded={expanded}
            onClick={() => setExpanded(!expanded)}
            title="Анализ"
          >
            <ChartNoAxesColumn size={17} />
            <span>Анализ</span>
            <ChevronDown size={12} />
          </button>
          {expanded && (
            <div className="flyout stack">
              <button onClick={() => go('matches')}>
                <ScanFace />
                Сходство с оригиналом
              </button>
              <button onClick={() => go('pauses')}>
                <SplitSquareHorizontal />
                Синхронизация пауз
              </button>
              {info.leads && (
                <button onClick={() => go('leads')}>
                  <MicVocal />
                  Люсия и Джейсон
                </button>
              )}
              {info.pilot && (
                <button onClick={() => go('pilot')}>
                  <Clapperboard />
                  Дубли пролога
                </button>
              )}
              {info.comparison && (
                <button onClick={() => go('comparison')}>
                  <ListMusic />
                  Сравнить 100 реплик
                </button>
              )}
              {owner && (
                <button onClick={() => go('models')}>
                  <Boxes />
                  Локальные модели
                </button>
              )}
            </div>
          )}
        </div>
        <button className="quiet" title="В игре" onClick={() => go('live')}>
          <Gamepad2 className={connected ? 'good' : ''} size={18} />
          <span>В игре</span>
          {hasMark && <i className="dot" />}
        </button>
        <button className="quiet gaps" title="Пропуски" onClick={() => go('gaps')}>
          Пропуски{misses > 0 && <b className="badge">{misses}</b>}
        </button>
        <button className="quiet" title="Очередь" onClick={() => go('jobs')}>
          <ListMusic size={17} />
          <span>Очередь</span>
          {pending > 0 && <b className="badge">{pending}</b>}
        </button>
        <button className="quiet" title="Команда" onClick={() => go('team')}>
          <Users size={17} />
          <span>Команда</span>
        </button>
        {owner && (
          <button
            className="btn primary build-package"
            title="Собрать пакет"
            onClick={() => go('build')}
          >
            <Package size={16} /> <span>Собрать пакет</span>
          </button>
        )}
        <button
          className="icon"
          aria-label="Настройки"
          title="Настройки"
          onClick={() => go('settings')}
        >
          <Settings size={17} />
        </button>
      </div>
    </header>
  )
}
export function Footer() {
  const info = useStudio((s) => s.info)
  const offline = useStudio((s) => s.offline)
  const jobs = useStudio((s) => s.jobs)
  const row = useStudio((s) => s.row)
  const setDialog = useStudio((s) => s.setDialog)
  if (!info) return null
  const active = jobs.find((j) => j.state === 'running' || j.state === 'waiting')
  const n = Object.values(info.packages).reduce((a, b) => a + b, 0)
  return (
    <footer className="studio-footer row">
      <button className="quiet" onClick={() => setDialog('jobs')}>
        <i className={offline ? 'dot red' : active ? 'dot' : 'dot green'} />
        {offline ? 'Нет связи' : active?.message || active?.title || 'Студия готова'}
      </button>
      <span className="mono footer-label" title={row?.label}>
        {row?.label}
      </span>
      <span className="push">
        {info.takes.toLocaleString('ru-RU')} дубл. · {n} в пакете
      </span>
      <span>
        {info.team.me.name} · {info.team.enabled ? 'Команда' : 'Локально'}
      </span>
    </footer>
  )
}
