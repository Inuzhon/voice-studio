import { expect, it } from 'vitest'
import { matchesCsv } from './csv'
import { type Match, percent, ranking } from './ranking'

function sample(id: string, line: string, cosine: number, patch: Partial<Match> = {}): Match {
  return {
    id,
    line,
    source: 'test',
    num: 1,
    wave: line,
    actor: 'Люсия',
    chosen: false,
    rank: cosine * 100,
    text: 'Привет!',
    exact: true,
    similarity: { cosine, active_ms: 2400, second: null, version: '1' },
    profile: null,
    ...patch,
  }
}

const takes = [
  sample('1', 'b', 0.8),
  sample('2', 'a', 0.7),
  sample('3', 'b', 0.95, { exact: false }),
  sample('4', 'b', 0.85, { chosen: true }),
  sample('5', 'b', 0.1),
  sample('6', 'a', 0, { similarity: null, exact: null }),
]
it('выбирает победителей по тембру и даёт проверить самых слабых первыми', () => {
  expect(ranking(takes, 'best', 'лЮсИЯ').map((t) => t.id)).toEqual(['2', '3'])
  expect(ranking(takes, 'low', '')[0].id).toBe('6')
  expect(ranking(takes, 'high', '')[0].id).toBe('3')
  expect(takes[0].id).toBe('1')
})
it('в тройке на реплику отдаёт предпочтение верным словам', () => {
  expect(ranking(takes, 'top', '').map((t) => t.id)).toEqual(['2', '6', '4', '1', '5'])
  expect(ranking(takes, 'check', '').map((t) => t.id)).toEqual(['6', '3'])
  expect(ranking(takes, 'package', '').map((t) => t.id)).toEqual(['4'])
})
it('различает короткую и неоценённую запись и ищет по голосовому профилю', () => {
  const match = sample('7', 'c', 0.23, {
    profile: {
      id: 'p',
      name: 'Героиня',
      percent: 82,
      samples: 2,
      calibrated: null,
      nearest: null,
      margin: null,
      warning: null,
    },
    similarity: { cosine: -0.1, active_ms: 1999, second: null, version: '1' },
  })
  expect(ranking([...takes, match], 'short', '')).toEqual([match])
  expect(ranking([...takes, match], 'actor', 'героиня')).toEqual([match])
  expect(percent(match.similarity)).toBe('0%')
  expect(percent(null)).toBe('—')
})
it('пишет в CSV только выборку и экранирует пользовательские формулы', () => {
  const csv = matchesCsv([sample('8', 'a', 0.721, { text: '  =SUM(2);"!"' })])
  expect(csv.startsWith('\uFEFFМетка;')).toBe(true)
  expect(csv.split('\r\n')).toHaveLength(2)
  expect(csv).toContain('"72,1%";0,721;')
  expect(csv).toContain('"\'  =SUM(2);""!"""')
})
