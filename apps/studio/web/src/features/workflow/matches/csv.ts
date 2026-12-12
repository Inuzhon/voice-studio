import { type Match, percent } from './ranking'

function cell(value: string | number | boolean | null | undefined) {
  if (typeof value === 'number') return String(value).replace('.', ',')
  // Quoting alone does not stop spreadsheets from evaluating formulae.
  return (
    '"' +
    String(value ?? '')
      .replace(/^\s*[=+@-]/, "'$&")
      .replaceAll('"', '""') +
    '"'
  )
}

export function matchesCsv(rows: Match[]) {
  const header =
    'Метка;Персонаж;Дубль;Источник;Сходство;WeSpeaker;MECT-B2;Звук мс;Слова совпали;Принят;Текст;ID;Баллы;Профиль;Сходство с профилем;Калибровка'
  const lines = rows.map((t) =>
    [
      t.wave,
      t.actor,
      t.num,
      t.source,
      percent(t.similarity),
      t.similarity?.cosine,
      t.similarity?.second,
      t.similarity?.active_ms,
      t.exact,
      t.chosen,
      t.text,
      t.id,
      t.rank,
      t.profile?.name,
      t.profile?.percent,
      t.profile?.calibrated,
    ]
      .map(cell)
      .join(';'),
  )
  return '\uFEFF' + [header, ...lines].join('\r\n')
}

export function downloadCsv(rows: Match[]) {
  const file = new Blob([matchesCsv(rows)], { type: 'text/csv;charset=utf-8' })
  const link = document.createElement('a')
  link.href = URL.createObjectURL(file)
  link.download = 'voice-studio.csv'
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 2000)
}
