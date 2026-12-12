import { useEffect, useRef, useState } from 'react'
import { notice, useStudio } from '@/app/store'
import { cues, type Lane } from './transport'
import type { Clip } from './useClip'

export function useTransport(take: string | undefined, a?: Clip, b?: Clip) {
  const [player] = useState(() => new Audio())
  const [lane, focus] = useState<Lane>('A')
  const [playing, setPlaying] = useState(false)
  const [cursor, setCursor] = useState(0)
  const [rate, setRate] = useState(1)
  const [repeat, setRepeat] = useState(false)
  const playSerial = useRef(0)
  const active = lane === 'A' ? a : b
  useEffect(() => {
    player.loop = repeat
    player.playbackRate = rate
  }, [player, repeat, rate])
  useEffect(() => {
    const ended = () => {
      setCursor(0)
      setPlaying(false)
    }
    const paused = () => {
      if (player.paused) setPlaying(false)
    }
    player.addEventListener('ended', ended)
    player.addEventListener('pause', paused)
    return () => {
      player.removeEventListener('ended', ended)
      player.removeEventListener('pause', paused)
      player.pause()
      player.removeAttribute('src')
      player.load()
    }
  }, [player])
  useEffect(() => {
    if (!playing) return
    let frame = 0
    function tick() {
      if (!player.paused) {
        setCursor(player.currentTime)
        frame = requestAnimationFrame(tick)
      }
    }
    tick()
    return () => cancelAnimationFrame(frame)
  }, [player, playing])
  function pause() {
    playSerial.current++
    if (!player.paused) setCursor(player.currentTime)
    player.pause()
    setPlaying(false)
  }
  useEffect(() => {
    if (!active && lane === 'B') {
      pause()
      focus('A')
      setCursor(0)
    }
  }, [active, lane])
  function jump(key: Lane, seconds: number, run: boolean) {
    const clip = key === 'A' ? a : b
    if (!clip) return
    const serial = ++playSerial.current
    const next = seconds >= clip.duration && run ? 0 : Math.max(0, Math.min(clip.duration, seconds))
    if (player.src !== clip.url) player.src = clip.url
    focus(key)
    player.currentTime = next
    player.playbackRate = rate
    setCursor(next)
    if (!run) {
      player.pause()
      setPlaying(false)
      return
    }
    void player
      .play()
      .then(() => {
        if (serial === playSerial.current) setPlaying(true)
      })
      .catch((e: Error) => {
        if (serial === playSerial.current && e.name !== 'AbortError') notice(e.message, true)
      })
  }
  function toggle(key: Lane) {
    if (!player.paused && lane === key) pause()
    else jump(key, player.paused ? cursor : player.currentTime, true)
  }
  const seek = (key: Lane, seconds: number) => jump(key, seconds, !player.paused)

  const controls = useRef({ toggle, seek, pause, jump, lane, take })
  useEffect(() => {
    controls.current = { toggle, seek, pause, jump, lane, take }
  })
  useEffect(
    () =>
      useStudio.subscribe((state, prev) => {
        if (
          (state.dialog && state.dialog !== prev.dialog) ||
          (state.pendingId !== prev.pendingId && state.pendingId)
        )
          controls.current.pause()
      }),
    [],
  )
  useEffect(
    () =>
      cues.subscribe((cue) => {
        const controlsNow = controls.current
        if ('pause' in cue) controlsNow.pause()
        else if (controlsNow.take === cue.take) controlsNow.jump('B', cue.seconds, true)
      }),
    [],
  )
  useEffect(() => {
    function keydown(event: KeyboardEvent) {
      if (event.defaultPrevented || event.repeat || event.metaKey || event.ctrlKey || event.altKey)
        return
      if (document.querySelector('dialog[open], [role="dialog"]')) return
      if (
        event.target instanceof Element &&
        event.target.closest('input,textarea,select,[contenteditable="true"]')
      )
        return
      if (event.code === 'Space' && event.target instanceof HTMLButtonElement) return
      const { toggle, seek, lane } = controls.current
      switch (event.code) {
        case 'KeyA':
          toggle('A')
          break
        case 'KeyB':
          toggle('B')
          break
        case 'Space':
          toggle(lane)
          break
        case 'Home':
          seek(lane, 0)
          break
        default:
          return
      }
      event.preventDefault()
    }
    document.addEventListener('keydown', keydown)
    return () => document.removeEventListener('keydown', keydown)
  }, [])
  return { lane, cursor, playing, toggle, seek, rate, setRate, repeat, setRepeat, active }
}
