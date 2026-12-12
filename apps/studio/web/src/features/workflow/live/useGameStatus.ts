import { useEffect } from 'react'
import { create } from 'zustand'
import { api } from '@/shared/api'
import { useStudio } from '@/app/store'
import type { GameEvents } from './types'

type State = { events?: GameEvents; failed: boolean; seen: string }
export const useGame = create<State>(() => ({ failed: false, seen: '' }))
function marker(events?: GameEvents) {
  const mark = events?.marked
  return mark ? [mark.id, mark.seq, mark.at_ms].join('/') : ''
}
export function useGameStatus() {
  const connected = useGame((s) => Boolean(s.events?.session?.connected))
  const misses = useGame((s) => s.events?.waiting ?? s.events?.session?.misses ?? 0)
  const hasMark = useGame((s) => Boolean(s.events?.marked) && marker(s.events) !== s.seen)
  return { connected, misses, hasMark }
}

export function usePollGame(enabled: boolean) {
  const visible = useStudio((s) => s.dialog === 'live' || s.dialog === 'gaps')
  const current = useGame((s) => marker(s.events))
  useEffect(() => {
    if (visible) useGame.setState({ seen: current })
  }, [visible, current])
  useEffect(() => {
    if (!enabled) return
    return () => useGame.setState({ events: undefined, failed: false, seen: '' })
  }, [enabled])
  useEffect(() => {
    if (!enabled) return
    let closed = false
    let timer: number
    async function poll() {
      if (!document.hidden) {
        try {
          const events = await api<GameEvents>('liveStatus', { monitor: visible })
          if (!closed) useGame.setState({ events, failed: false })
        } catch {
          if (!closed) useGame.setState({ failed: true })
        }
      }
      if (!closed) timer = window.setTimeout(poll, 2500)
    }
    void poll()
    return () => {
      closed = true
      window.clearTimeout(timer)
    }
  }, [enabled, visible])
}
