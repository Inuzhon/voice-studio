export const kinds: Record<string, string> = {
  story: 'Сюжет',
  catalog: 'Каталог',
  scene: 'Кат-сцены',
  patrol: 'Патрули',
  radio: 'Рация',
  command: 'Команды',
}

export const statuses = {
  ready: 'Готово к проверке в игре',
  review: 'Прослушать',
  blocked: 'Нужна правка',
}

export interface PauseRow {
  id: string
  label: string
  kind: string
  text: string
  speaker: string
  durationMs: number
  lossMs: number
  pauses: { startMs: number; endMs: number }[]
  status: keyof typeof statuses
  reason: string
  previous: string | null
  retake?: {
    key: string
    score?: number | null
    attempts: number
    provider: string
    originalText: string
    neighbour: boolean
    variants?: {
      text?: string
      provider?: string
      score?: number | null
      wordScore?: number | null
      voiceScore?: number | null
      emotionScore?: number | null
      reason?: string
    }[]
  }
  hash?: string | null
  speed?: number | null
  afterLossMs?: number | null
  before?: string | null
  beforeGame?: string | null
  after?: string | null
  afterGame?: string | null
  wordScore?: number | null
  gameScore?: number | null
  afterScore?: number | null
  afterGameScore?: number | null
  voiceScore?: number | null
  emotionScore?: number | null
  neighbours?: { id: string; label: string; dubbed: boolean }[]
  pauseScore?: number | null
  afterPauseScore?: number | null
}

export interface PauseReport {
  version: 1
  run: string
  revision: string
  scanned: number
  rows: PauseRow[]
  stale: boolean
}

export const defaults = { query: '', kind: '', status: '', min: 0, order: 'story', provider: '' }

const normalize = (text: string) => text.toLowerCase().replaceAll('ё', 'е')

export function selectRows(rows: PauseRow[], filters: typeof defaults) {
  const { query, kind, status, min, order } = filters
  const search = normalize(query.trim())
  return rows
    .filter(
      (r) =>
        (!kind || r.kind === kind) &&
        (!filters.provider || r.retake?.provider === filters.provider) &&
        (!status ||
          (status === 'missing' ? r.neighbours?.some((n) => !n.dubbed) : r.status === status)) &&
        r.lossMs >= min &&
        (!search ||
          normalize(
            [
              r.label,
              r.speaker,
              r.text,
              r.id,
              r.before,
              r.beforeGame,
              r.after,
              r.afterGame,
              r.retake?.originalText,
            ].join(' '),
          ).includes(search)),
    )
    .sort((a, b) => {
      if (order === 'story' && a.kind !== b.kind) {
        if (a.kind === 'story') return -1
        if (b.kind === 'story') return 1
      }
      if (order === 'label') return a.label.localeCompare(b.label, 'ru', { numeric: true })
      if (order === 'score') return (b.retake?.score ?? -1) - (a.retake?.score ?? -1)
      if (order === 'duration') return b.durationMs - a.durationMs
      return b.lossMs - a.lossMs
    })
}

export const percent = (n?: number | null) =>
  n == null ? '—' : n.toLocaleString('ru-RU', { maximumFractionDigits: 1 }) + '%'
export const ms = (n?: number | null) =>
  n == null ? '—' : n.toLocaleString('ru-RU', { maximumFractionDigits: 0 }) + ' мс'
export const seconds = (n: number) =>
  (n / 1000).toLocaleString('ru-RU', { maximumFractionDigits: 3 }) + ' с'
