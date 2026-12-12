import { useEffect, useState } from 'react'
import { keepDraft } from '@/features/draft/autosave'
import { message, token } from '@/shared/api'
import { useStudio, report } from './store'

export function useStudioSession() {
  const [phase, setPhase] = useState<'invite' | 'boot' | 'error' | 'open' | 'stopped'>(
    token() ? 'boot' : 'invite',
  )
  const [problem, setProblem] = useState('')
  const init = useStudio((s) => s.init)
  useEffect(() => {
    if (phase !== 'boot') return
    let alive = true
    init()
      .then(() => {
        if (!alive) return
        if (location.pathname === '/leads') useStudio.getState().setDialog('leads')
        setPhase('open')
      })
      .catch((e) => {
        if (!alive) return
        setProblem(message(e))
        setPhase(token() ? 'error' : 'invite')
      })
    return () => {
      alive = false
    }
  }, [phase, init])
  useEffect(() => {
    const expired = () => {
      setPhase('invite')
      setProblem('Нужен действующий код приглашения')
    }
    window.addEventListener('session-expired', expired)
    return () => window.removeEventListener('session-expired', expired)
  }, [])
  useEffect(() => {
    if (phase !== 'open') return
    const get = useStudio.getState
    const guard = (e: BeforeUnloadEvent) => {
      if (get().dirty) {
        e.preventDefault()
        e.returnValue = ''
      }
    }
    const flush = () => keepDraft(get)
    const timer = setInterval(() => get().poll(), 1400)
    const keys = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('dialog[open]')) return
      if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
        e.preventDefault()
        get().save().catch(report)
        return
      }
      if (
        e.ctrlKey ||
        e.metaKey ||
        e.altKey ||
        (e.target instanceof Element &&
          e.target.closest('input,textarea,select,[contenteditable=true]'))
      )
        return
      if (e.code === 'Slash') {
        e.preventDefault()
        document.getElementById('catalog-search')?.focus()
        return
      }
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
      e.preventDefault()
      const { row, rows, search, total, offset, select, pendingId } = get()
      const index = rows.findIndex((x) => x.row.id === (pendingId || row?.id))
      const next = index === -1 ? 0 : index + (e.key === 'ArrowDown' ? 1 : -1)
      if (rows[next]) select(rows[next].row.id).catch(report)
      else if (next < 0 && offset > 0) search({}, offset - 70, '', 'last').catch(report)
      else if (next >= rows.length && offset + 70 < total)
        search({}, offset + 70, '', 'first').catch(report)
    }
    window.addEventListener('keydown', keys)
    window.addEventListener('beforeunload', guard)
    window.addEventListener('pagehide', flush)
    return () => {
      clearInterval(timer)
      window.removeEventListener('keydown', keys)
      window.removeEventListener('beforeunload', guard)
      window.removeEventListener('pagehide', flush)
    }
  }, [phase])
  return { phase, problem, retry: () => setPhase('boot'), shutdown: () => setPhase('stopped') }
}
