import { api } from '@/shared/api'
import type { Settings } from '@/shared/types'
import { readyToRecord, type Casting } from './record'

export type ChapterCasting = Casting & { engines: string[] }
export interface ChapterOptions {
  chapter: number
  limit: number
  inferred: boolean
  emotion: boolean
  actor: string
  reference: string
  replaceImported?: boolean
}
export interface ChapterPreview {
  digest: string
  count: number
  variants: number
  preview: { wave: string; actor: string; text: string }[]
}

export function chapterRequest(options: ChapterOptions, casting: ChapterCasting, settings: Settings) {
  const actor = options.actor.trim()
  return {
    ...options,
    actor,
    reference: (actor && options.reference) || 'original',
    emotion: options.emotion && casting.engines.includes('ZONOS3-Mini'),
    casting,
    settings,
  }
}

type Request = ReturnType<typeof chapterRequest>

export async function planChapter(id: string, request: Request) {
  const { info, settings } = await readyToRecord(id)
  if (info?.team.me.role !== 'owner') throw Error('Запуск главы доступен владельцу')
  if (
    !request.casting.engines.length ||
    request.casting.engines.some((e) => !info.models[e]?.startsWith('OK'))
  )
    throw Error('Выбери доступные локальные модели')
  if (settings !== request.settings) throw Error('Настройки изменились. Обнови план.')
  return api<ChapterPreview>('chapterPlan', { request })
}

export async function confirmChapter(request: Request, plan: ChapterPreview) {
  if (!plan.digest || !plan.count) return false
  if (
    !window.confirm(
      `Глава ${request.chapter} · ${request.actor || 'Все роли'}\nРеплик · ${plan.count}\nМаксимум проб · ${plan.variants}\n\nДобавить в очередь?`,
    )
  )
    return false
  await api<string>('chapterRun', { request, digest: plan.digest })
  return true
}
