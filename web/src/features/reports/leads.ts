import { notice } from '@/app/store'
import { eleven } from '@/features/generation/catalog'
import { pinChoice, readPin, useGeneration } from '@/features/generation/store'
export interface Lead {
  name: string
  series: string
  key: string
  model: string
  voice: string | null
  cost: number
  metered: boolean
  active_ms: number
  baseline: number
  original_stability: number
  exact: number
  profile: number
  pair: number
  stability: number
  wer: number
  takes: {
    id: string
    label: string
    text: string
    asr: string
    errors: number
    profile: number
    original: number
    ms: number
    original_ms: number
    baseline: number
  }[]
}
const titles: Record<string, string> = {
  v4: 'Eleven v4',
  v3: 'Eleven v3',
  multi: 'Multilingual v2',
  flash: 'Flash v2.5',
  qwen: 'Qwen 0.6B',
  scene: 'Eleven v4 · сюжет',
}
export const title = (r: Lead) =>
  r.series === 'stock'
    ? 'Библиотека · ' + (r.name === 'Люсия' ? 'Laura' : 'Callum') + ' · v3'
    : titles[r.series] || r.series
export const format = (n: number, digits = 1) => n.toFixed(digits).replace('.', ',')
export function medianRatio(r: Lead) {
  const values = r.takes
    .filter((t) => t.original_ms > 0)
    .map((t) => t.ms / t.original_ms)
    .sort((a, b) => a - b)
  const i = Math.floor(values.length / 2)
  if (!values.length) return '—'
  return format(values.length % 2 ? values[i] : (values[i - 1] + values[i]) / 2, 2) + '×'
}
export function pin(r: Lead) {
  const { models, profiles, selectCloud, updateActors, setReference } = useGeneration.getState()
  if (!r.voice || !models[eleven].some((m) => m.id === r.model))
    return notice('Модель недоступна', true)
  const previous = readPin(r.key)
  if (
    previous &&
    (previous.model !== r.model || previous.provider !== eleven || previous.voice !== r.voice) &&
    !confirm('Заменить голос профиля «' + r.name + '» в этом браузере?')
  )
    return
  pinChoice(r.key, { provider: eleven, model: r.model, voice: r.voice, format: 'mp3' })
  if (profiles.some((p) => 'profile:' + p.id === r.key)) {
    updateActors([{ id: r.voice, name: r.series === 'stock' ? title(r) : r.name }])
    selectCloud(eleven, r.model, r.voice)
    setReference(r.key)
    notice('Голос выбран и закреплён в этом браузере')
  } else notice('Привязка сохранена для исходной версии профиля')
}
