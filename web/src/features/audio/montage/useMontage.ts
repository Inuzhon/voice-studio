import { useEffect, useRef, useState } from 'react'
import { api, message } from '@/shared/api'
import { notice } from '@/app/store'
import { decode, type Clip } from '../useClip'
import { SAMPLE_RATE } from '../waveform'
import { unpack, type Scratch, type Span, type Report, type Step } from './recipe'

interface View {
  clip: Clip
  digest: string
  reports: Report[]
}
export interface Snapshot extends View {
  recipe: { base: string; steps: Step[] }
}

export function useMontage(
  id: string,
  base: string,
  original: Clip,
  initialText: string,
  close: () => void,
  reopen?: Snapshot,
) {
  const steps = reopen?.recipe.steps ?? []
  const [state, setState] = useState<Scratch>({
    steps,
    index: steps.length,
    selection: [0, original.pcm.length],
    text: initialText,
  })
  const [view, setView] = useState<View>(reopen ?? { clip: original, digest: '', reports: [] })
  const [offer, setOffer] = useState<Scratch | null>(null)
  const [busy, setBusy] = useState(false)
  const [saving, setSaving] = useState(false)
  const [status, setStatus] = useState('')
  const context = useRef<AudioContext | null>(null)
  const player = useRef<AudioBufferSourceNode | null>(null)
  const [loop, setLoop] = useState(false)
  const mounted = useRef(true)
  const stop = () => {
    player.current?.stop()
    player.current?.disconnect()
    player.current = null
  }
  function listen(clip: Clip, s?: Span) {
    stop()
    const [a, b] = s ?? [0, clip.pcm.length]
    if (a >= b) return
    // AudioBufferSourceNode schedules the exact selection, including sub-word splices.
    const ctx = (context.current ??= new AudioContext({ sampleRate: SAMPLE_RATE }))
    const buffer = ctx.createBuffer(1, b - a, SAMPLE_RATE)
    buffer.getChannelData(0).set(clip.pcm.subarray(a, b))
    const source = ctx.createBufferSource()
    player.current = source
    source.buffer = buffer
    source.loop = loop
    source.connect(ctx.destination)
    source.onended = () => {
      source.disconnect()
      if (player.current === source) player.current = null
    }
    source.start()
    void ctx.resume().catch((e) => notice(message(e), true))
  }
  useEffect(() => {
    let live = true
    mounted.current = true
    api<Scratch | null>('montageDraft', { id, base })
      .then((saved) => {
        if (live) setOffer(saved)
      })
      .catch((e) => notice(message(e), true))
    return () => {
      live = false
      mounted.current = false
      stop()
      void context.current?.close()
      context.current = null
    }
  }, [id, base])
  useEffect(
    () => () => {
      if (view.clip !== original && view.clip !== reopen?.clip) URL.revokeObjectURL(view.clip.url)
    },
    [view, original, reopen?.clip],
  )

  async function save(s: Scratch) {
    setSaving(true)
    try {
      await api('montageDraft', { id, base, data: s })
      setOffer(null)
      setStatus('Черновик сохранён')
    } catch (e) {
      setStatus('Черновик не сохранён · ' + message(e))
    } finally {
      setSaving(false)
    }
  }
  async function apply(next: Scratch, previewOnly = false) {
    stop()
    setBusy(true)
    try {
      const recipe = { base, steps: next.steps.slice(0, next.index) }
      let result: View = { clip: original, reports: [], digest: '' }
      if (next.index) {
        const { blob, digest, reports } = unpack(await api<ArrayBuffer>('preview', { id, recipe }))
        const clip = await decode(blob)
        if (!mounted.current) {
          URL.revokeObjectURL(clip.url)
          return
        }
        result = { clip, digest, reports }
      }
      const [a, b] = next.selection
      if (previewOnly && result.clip !== original) URL.revokeObjectURL(result.clip.url)
      listen(result.clip, [Math.max(0, a - 12000), Math.min(original.pcm.length, b + 12000)])
      if (previewOnly) {
        setStatus(['Проба без сохранения', ...(result.reports.at(-1)?.warnings ?? [])].join(' · '))
        return
      }
      setView(result)
      setState(next)
      await save(next)
    } catch (e) {
      notice(message(e), true)
    } finally {
      setBusy(false)
    }
  }
  async function publish() {
    if (!view.digest || !state.index) return
    setBusy(true)
    try {
      await api('montage', {
        id,
        recipe: { base, steps: state.steps.slice(0, state.index) },
        digest: view.digest,
        text: state.text,
      })
      notice('Монтаж добавлен в очередь отдельным дублем')
      close()
    } catch (e) {
      notice(message(e), true)
    } finally {
      setBusy(false)
    }
  }
  return {
    state,
    view,
    offer,
    busy: busy || saving,
    status,
    apply,
    listen,
    stop,
    publish,
    loop,
    toggleLoop: () => {
      stop()
      setLoop(!loop)
    },
    toggle: () => (player.current ? stop() : listen(view.clip, state.selection)),
    save: () => save(state),
    edit: (changes: Partial<Scratch>) => {
      setState({ ...state, ...changes })
      setStatus('Черновик изменён')
    },
  }
}
