import { useEffect, useRef, useState } from 'react'
import { api } from '@/shared/api'
import { report } from '@/app/store'
import { modes } from './policy'

export interface Clip {
  id: string
  mode: string
  fit: boolean
}

export function useListen(onLine: (id: string) => void) {
  const ref = useRef<HTMLAudioElement>(null)
  const ticket = useRef(0)
  const [now, setNow] = useState('')
  const [series, setSeries] = useState(false)
  const clear = (player: HTMLAudioElement) => {
    player.onended = null
    player.pause()
    if (player.src.startsWith('blob:')) URL.revokeObjectURL(player.src)
    player.removeAttribute('src')
    player.load()
  }
  useEffect(() => {
    const player = ref.current
    return () => {
      ticket.current++
      if (player) clear(player)
    }
  }, [])
  const stop = () => {
    ticket.current++
    if (ref.current) clear(ref.current)
    setNow('')
    setSeries(false)
  }
  const play = (clips: Clip[], batch = false) => {
    stop()
    const active = ticket.current
    const player = ref.current
    if (!player) return
    setSeries(batch)
    let index = 0
    const next = async () => {
      if (active !== ticket.current) return
      if (index === clips.length) {
        setSeries(false)
        return
      }
      clear(player)
      const clip = clips[index++]
      onLine(clip.id)
      setNow('Загрузка…')
      try {
        const blob = await api<Blob>('compareAudio', clip)
        if (active !== ticket.current) return
        player.src = URL.createObjectURL(blob)
        player.onended = () => void next()
        setNow(
          (batch ? index + ' / ' + clips.length + ' · ' : '') +
            (modes[clip.mode] || clip.mode) +
            (clip.fit ? ' · подгонка' : ''),
        )
        await player.play()
      } catch (e) {
        if (active === ticket.current) {
          stop()
          report(e)
        }
      }
    }
    void next()
  }
  return { ref, now, series, play, stop }
}
