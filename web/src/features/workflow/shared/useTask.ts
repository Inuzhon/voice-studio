import { useRef, useState } from 'react'
import { notice, useStudio } from '@/app/store'

export function useTask() {
  const [busy, setBusy] = useState(false)
  const lock = useRef(false)
  const run = async (task: () => Promise<void>) => {
    if (lock.current) return
    lock.current = true
    setBusy(true)
    try {
      await task()
    } catch (e) {
      notice(e instanceof Error ? e.message : String(e), true)
    } finally {
      lock.current = false
      setBusy(false)
    }
  }
  return { busy, run }
}

export async function goToLine(line: string, take?: string | null) {
  const { dialog, save, select } = useStudio.getState()
  await save()
  if (useStudio.getState().entry?.conflict)
    throw Error('Сначала проверь параллельную правку в обсуждении.')
  if (useStudio.getState().dialog !== dialog) return
  await select(line)
  const state = useStudio.getState()
  if (state.dialog !== dialog || state.row?.id !== line) return
  if (take && state.entry?.takes.some((t) => t.id === take)) state.setTake(take)
  state.setDialog(null)
}

export function timestamp(seconds: number) {
  return new Date(seconds * 1000).toLocaleString('ru-RU', {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
  })
}
