import { api } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import type { Draft, Settings, ListItem } from '@/shared/types'
import { acceptsDirection, consentText, directionFor, presetFor, type CloudChoice } from './catalog'
import { useGeneration } from './store'

export interface Casting {
  rounds: number
  target: number
  voice_min: number
}
export interface Plan {
  lines: { id: string; draft: Draft }[]
  engines: string[]
  casting: Casting | null
  cloud: CloudChoice | null
  reference: string
  settings: Settings
  tags: Map<string, string>
}

export function asDraft(item: ListItem): Draft {
  return (
    item.draft ?? {
      text: item.row.ru
        .replace(/~[^~]*~/g, ' ')
        .replace(/\s+/g, ' ')
        .trim(),
      actor: '',
      notes: '',
      style: '',
      zonos_style: '',
      star: false,
    }
  )
}

export function requests(p: Plan) {
  const cloud = p.cloud && p.engines.includes(p.cloud.provider) ? p.cloud : null
  if (cloud && p.casting) throw Error('Для внешнего синтеза повторы отключены')
  if (!p.lines.length || !p.engines.length) throw Error('Выбери модель и реплики')
  if (p.lines.length * (p.casting ? 1 : p.engines.length) > 100)
    throw Error('Лимит — 100 заданий за раз')
  if (
    p.casting &&
    (!(p.casting.rounds >= 1 && p.casting.rounds <= 6 && Number.isInteger(p.casting.rounds)) ||
      ![p.casting.voice_min, p.casting.target].every((n) => n >= 0 && n <= 100))
  )
    throw Error('Проверь пороги и число повторов')
  return p.lines.flatMap((line) =>
    (p.casting ? p.engines.slice(0, 1) : p.engines).map((engine) => {
      const remote = cloud?.provider === engine ? cloud : null
      const preset = presetFor(remote)
      const tag = acceptsDirection(remote) ? (p.tags.get(line.id) ?? '') : ''
      return {
        ...line,
        engine,
        settings: p.settings,
        reference: p.reference,
        casting: p.casting ? { ...p.casting, engines: p.engines } : null,
        ...(remote
          ? {
              confirmed: true,
              emotionTag: tag,
              cloud: {
                voice: remote.voice.trim(),
                format: remote.format,
                model: remote.model,
                ...(preset
                  ? { tuning: { stability: preset.stability, similarity: preset.similarity } }
                  : {}),
              },
            }
          : {}),
      }
    }),
  )
}

export async function submit(plan: Plan, onProgress?: (n: number) => void) {
  const jobs = requests(plan)
  const texts = jobs.filter((j) => j.cloud).map((j) => directionFor(j.draft.text, j.emotionTag ?? ''))
  if (plan.cloud && texts.length && !window.confirm(consentText(plan.cloud, texts))) return false
  let done = 0
  try {
    for (const job of jobs) {
      await api('record', job)
      done++
      onProgress?.(done)
    }
  } catch (e) {
    throw Error(
      'Принято заданий ' +
        done +
        ' из ' +
        jobs.length +
        '. ' +
        (e instanceof Error ? e.message : String(e)),
    )
  } finally {
    if (done)
      void useStudio
        .getState()
        .refresh()
        .catch((e) => notice(e.message, true))
  }
  notice('Добавлено в очередь · ' + done)
  return true
}

export async function readyToRecord(id: string) {
  const before = useStudio.getState()
  await before.save()
  const state = useStudio.getState()
  if (state.row?.id !== id || !state.entry || state.entry.conflict || state.draft !== before.draft)
    throw Error('Проверь и сохрани актуальную версию текста')
  return state
}

export async function recordOne(id: string, redo = false) {
  const { engine, cloud, emotion, reference } = useGeneration.getState()
  const { draft, settings, take } = await readyToRecord(id)
  if (redo) {
    if (!take) throw Error('Выбери дубль')
    await api('record', {
      id,
      engine: 'Обработка',
      settings,
      take: take.id,
      reference: take.reference || '',
      draft: take.draft,
    })
    notice('Пересборка добавлена в очередь')
    await useStudio.getState().refresh()
    return
  }
  await submit({
    lines: [{ id, draft }],
    engines: [cloud?.provider ?? engine],
    cloud,
    settings,
    reference,
    casting: null,
    tags: new Map([[id, emotion.id === id ? emotion.tag : '']]),
  })
}
