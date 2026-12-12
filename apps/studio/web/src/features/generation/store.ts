import { create } from 'zustand'
import { saveEngine, selectedEngine } from './local'
import { api } from '@/shared/api'
import { catalog, eleven, george, providers, type CloudChoice, type Model, type Voice } from './catalog'
import type { Profile } from './profiles/types'

interface Session {
  engine: string
  cloud: CloudChoice | null
  models: Record<string, Model[]>
  names: Record<string, string>
  samples: Voice[]
  profiles: Profile[]
  reference: string
  emotion: { id: string; tag: string }
  setEngine: (engine: string) => void
  setReference: (ref: string) => void
  setEmotion: (id: string, tag: string) => void
  setPreset: (preset: string) => void
  selectCloud: (provider: string, model?: string, voice?: string) => void
  updateModels: (provider: string, list: Model[]) => void
  updateActors: (actors: Voice[]) => void
  fetchLibrary: () => Promise<void>
}

const key = (k: string) => 'vs-cloud:' + k
function read<T>(k: string): T | null {
  try {
    return JSON.parse(localStorage.getItem(key(k)) ?? 'null')
  } catch {
    return null
  }
}
function remember(k: string, value: unknown) {
  try {
    if (value === null) localStorage.removeItem(key(k))
    else localStorage.setItem(key(k), JSON.stringify(value))
  } catch {
    return false
  }
  return true
}
export function readPin(ref: string) {
  if (!ref.startsWith('profile:')) return null
  const pin = read<CloudChoice>(ref)
  return pin &&
    providers.includes(pin.provider) &&
    typeof pin.voice === 'string' &&
    typeof pin.model === 'string'
    ? pin
    : null
}
export function pinChoice(ref: string, choice: CloudChoice | null) {
  if (!ref.startsWith('profile:') || !remember(ref, choice))
    throw Error('Не удалось изменить привязку в этом браузере')
}

let latest = 0
export const useGeneration = create<Session>((set, get) => ({
  engine: selectedEngine(),
  cloud: null,
  models: catalog,
  names: { [george]: 'George' },
  profiles: [],
  samples: [],
  reference: '',
  emotion: { id: '', tag: '' },
  setEngine: (engine) => {
    saveEngine(engine)
    set({ engine, cloud: null })
  },
  setReference: (reference) => set({ reference }),
  setEmotion: (id, tag) => set({ emotion: { id, tag } }),
  setPreset(preset) {
    const cloud = get().cloud
    if (cloud?.provider !== eleven || cloud.model !== 'eleven_v4' || !cloud.voice.trim()) return
    if (!remember('v4/' + cloud.voice.trim(), preset || null))
      throw Error('Не удалось сохранить режим для этого голоса')
    set({ cloud: { ...cloud, preset } })
  },
  selectCloud(provider, model, voice) {
    const choices = get().models[provider]
    const requested = model ?? read(provider)
    const option = choices.find((x) => x.id === requested) ?? choices[0]
    if (!option) throw Error('В каталоге нет моделей')
    const voiceKey = provider + '/' + option.id
    const saved = read<string>(voiceKey)
    const value =
      voice ??
      (typeof saved === 'string'
        ? saved
        : (option.voices.find((x) => x.startsWith('ru-RU-')) ?? option.voices[0] ?? ''))
    remember(provider, option.id)
    if (voice !== undefined) remember(voiceKey, voice)
    const preset =
      provider === eleven && option.id === 'eleven_v4' ? read<string>('v4/' + value.trim()) : null
    set({
      cloud: {
        provider,
        model: option.id,
        voice: value,
        format: option.format,
        ...(preset ? { preset } : {}),
      },
    })
  },
  updateModels(provider, list) {
    if (!list.length) throw Error('Пустой каталог')
    set((s) => ({ models: { ...s.models, [provider]: list } }))
    const { cloud, selectCloud } = get()
    if (cloud?.provider === provider)
      selectCloud(
        provider,
        cloud.model,
        list.some((o) => o.id === cloud.model) ? cloud.voice : undefined,
      )
  },
  updateActors(voices) {
    const names = { ...get().names, ...Object.fromEntries(voices.map((v) => [v.id, v.name])) }
    set((s) => ({
      names,
      models: {
        ...s.models,
        [eleven]: s.models[eleven].map((m) => ({ ...m, voices: Object.keys(names) })),
      },
    }))
  },
  async fetchLibrary() {
    const seq = ++latest
    const [samples, profiles] = await Promise.all([
      api<Voice[]>('voices'),
      api<Profile[]>('profiles', { action: 'list' }),
    ])
    if (latest === seq) set({ samples, profiles })
  },
}))
