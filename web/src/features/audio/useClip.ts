import { useEffect, useState } from 'react'
import { api } from '@/shared/api'
import { levels, SAMPLE_RATE } from './waveform'

export interface Clip {
  pcm: Float32Array
  url: string
  duration: number
  peak: number
  rms: number
}

export async function decode(blob: Blob): Promise<Clip> {
  const decoder = new OfflineAudioContext(1, 1, SAMPLE_RATE)
  const buffer = await decoder.decodeAudioData(await blob.arrayBuffer())
  const pcm = buffer.getChannelData(0)
  return { pcm, url: URL.createObjectURL(blob), duration: buffer.duration, ...levels(pcm) }
}

export function useClip(id?: string, source?: string) {
  const key = id && source !== undefined ? [id, source].join('/') : ''
  const [state, set] = useState<{ key: string; clip?: Clip; error?: string }>({ key: '' })
  const [attempt, retry] = useState(0)
  useEffect(() => {
    if (!key || !id || source === undefined) {
      set({ key: '' })
      return
    }
    let current = true
    let url: string | undefined
    const payload = source.startsWith('part:')
      ? { id, take: '', part: source.slice(5) }
      : { id, take: source.replace(/^take:/, '') }
    set({ key })
    async function read() {
      const blob = await api<Blob>('audio', payload)
      if (!current) return
      const clip = await decode(blob)
      if (!current) {
        URL.revokeObjectURL(clip.url)
        return
      }
      url = clip.url
      set({ key, clip })
    }
    read().catch((error: Error) => {
      if (current) set({ key, error: error.message })
    })
    return () => {
      current = false
      if (url) URL.revokeObjectURL(url)
    }
  }, [id, key, source, attempt])
  const active = state.key === key ? state : undefined
  return {
    clip: active?.clip,
    error: active?.error,
    pending: Boolean(key && !active?.clip && !active?.error),
    retry: () => retry((i) => i + 1),
  }
}
