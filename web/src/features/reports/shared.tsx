import { useEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { api, message } from '@/shared/api'
import { notice, useStudio } from '@/app/store'
import { pauseDeck } from '@/features/audio/transport'

export function useReport<T>(op: 'pilot' | 'leadReport') {
  const [data, setData] = useState<T[]>([])
  const [status, setStatus] = useState('Открываем результаты…')
  useEffect(() => {
    let live = true
    api<T[]>(op)
      .then((items) => {
        if (live) {
          setData(items)
          setStatus(items.length ? '' : 'В отчёте нет записей')
        }
      })
      .catch((e) => {
        if (live) setStatus(message(e))
      })
    return () => {
      live = false
    }
  }, [op])
  return { data, status }
}

export function useReportAudio() {
  const ref = useRef<HTMLAudioElement>(null)
  const [playing, setPlaying] = useState('')
  const [label, setLabel] = useState('')
  const epoch = useRef(0)
  const url = useRef('')
  function stop() {
    ++epoch.current
    if (ref.current) {
      ref.current.pause()
      ref.current.removeAttribute('src')
    }
    if (url.current) {
      URL.revokeObjectURL(url.current)
      url.current = ''
    }
    setPlaying('')
    setLabel('')
  }
  useEffect(() => stop, [])
  async function listen(key: string, name: string, op: string, args: object) {
    stop()
    if (playing === key) return
    pauseDeck()
    const seq = epoch.current
    setLabel('Открываем запись…')
    setPlaying(key)
    try {
      const data = await api<Blob>(op, args)
      if (seq !== epoch.current || !ref.current) return
      setLabel(name)
      url.current = URL.createObjectURL(data)
      ref.current.src = url.current
      await ref.current.play()
    } catch (e) {
      if (seq === epoch.current) {
        stop()
        notice(message(e), true)
      }
    }
  }
  const control = (name: string, op: string, args: object, line: string) => {
    const key = op + JSON.stringify(args)
    return (
      <button
        className="btn"
        aria-pressed={key === playing}
        onClick={() => listen(key, name + ' · ' + line, op, args)}
      >
        {key === playing ? <Square size={13} /> : <Play size={13} />}
        {name}
      </button>
    )
  }
  return {
    stop,
    control,
    player: (
      <div className="report-player" hidden={!label}>
        <small>{label}</small>
        <audio controls ref={ref} onEnded={stop} />
      </div>
    ),
  }
}
export function Jump({ id }: { id: string }) {
  return (
    <button
      className="btn"
      onClick={() => {
        const studio = useStudio.getState()
        studio.setDialog(null)
        studio.select(id).catch((e) => notice(message(e), true))
      }}
    >
      Открыть
    </button>
  )
}
