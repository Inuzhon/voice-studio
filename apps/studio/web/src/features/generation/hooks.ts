import { useEffect, useRef, useState } from 'react'
import { notice } from '@/app/store'
import { pauseDeck } from '@/features/audio/transport'

export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e))

export function useTask() {
  const lock = useRef(false)
  const [busy, setBusy] = useState(false)
  async function run(task: () => Promise<void>) {
    if (lock.current) return
    lock.current = true
    setBusy(true)
    try {
      await task()
    } catch (e) {
      notice(errorText(e), true)
    } finally {
      lock.current = false
      setBusy(false)
    }
  }
  return { busy, run }
}

export function useSample() {
  const stamp = useRef(0)
  const preview = useRef<HTMLAudioElement | null>(null)
  const [playing, setPlaying] = useState('')
  function stop() {
    ++stamp.current
    if (preview.current) {
      const el = preview.current
      el.pause()
      URL.revokeObjectURL(el.src)
      preview.current = null
    }
    setPlaying('')
  }
  useEffect(() => stop, [])
  async function play(id: string, source: () => Promise<Blob>) {
    stop()
    if (id === playing) return
    const seq = stamp.current
    setPlaying(id)
    try {
      pauseDeck()
      const data = await source()
      if (stamp.current !== seq) return
      const el = new Audio(URL.createObjectURL(data))
      preview.current = el
      el.onended = () => {
        if (stamp.current === seq) stop()
      }
      await el.play()
    } catch (e) {
      if (stamp.current === seq) {
        stop()
        notice(errorText(e), true)
      }
    }
  }
  return { play, playing, stop }
}
