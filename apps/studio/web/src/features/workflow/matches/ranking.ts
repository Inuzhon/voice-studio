import type { Take } from '@/shared/types'

export type Match = Pick<Take, 'id' | 'source' | 'similarity' | 'profile'> & {
  line: string
  wave: string
  actor: string
  num: number
  text: string
  chosen: boolean
  rank: number
  exact: boolean | null
}

export const modes = {
  low: 'Сначала слабые',
  high: 'Сначала похожие',
  best: 'Лучший по тембру на реплику',
  top: 'Три лучших на реплику',
  actor: 'Близость к профилю',
  short: 'Мало звука',
  check: 'Проверить слова',
  package: 'Приняты в пакет',
} as const
export type Mode = keyof typeof modes

const number = new Intl.NumberFormat('ru-RU', { maximumFractionDigits: 1 })

export function percent(similarity: Match['similarity']) {
  return similarity ? number.format(100 * Math.max(0, similarity.cosine)) + '%' : '—'
}

function byVoice(a: Match, b: Match) {
  return (a.similarity?.cosine ?? -2) - (b.similarity?.cosine ?? -2)
}

function perLine(rows: Match[], limit: number) {
  const count = new Map<string, number>()
  return rows.filter(({ line }) => {
    const seen = count.get(line) ?? 0
    if (seen >= limit) return false
    count.set(line, seen + 1)
    return true
  })
}

export function ranking(all: Match[], mode: Mode, query: string) {
  const q = query.trim().toLowerCase()
  const rows = all.filter((t) => {
    if (mode === 'short' && (!t.similarity || t.similarity.active_ms >= 2000)) return false
    if (mode === 'check' && t.exact) return false
    if (mode === 'package' && !t.chosen) return false
    if (mode === 'actor' && !t.profile) return false
    if (mode === 'best' && !t.similarity) return false
    return (
      !q || [t.actor, t.source, t.wave, t.text, t.profile?.name].join(' ').toLowerCase().includes(q)
    )
  })

  switch (mode) {
    case 'high':
      return rows.sort((a, b) => byVoice(b, a))
    case 'best':
      // The weakest winning voices are reviewed first.
      return perLine(
        rows.sort((a, b) => byVoice(b, a)),
        1,
      ).reverse()
    case 'top':
      return perLine(
        rows.sort(
          (a, b) =>
            a.wave.localeCompare(b.wave) ||
            Number(!!b.exact) - Number(!!a.exact) ||
            b.rank - a.rank ||
            byVoice(a, b),
        ),
        3,
      )
    case 'actor':
      return rows.sort((a, b) => (a.profile?.percent ?? 0) - (b.profile?.percent ?? 0) || byVoice(a, b))
    default:
      return rows.sort(byVoice)
  }
}
