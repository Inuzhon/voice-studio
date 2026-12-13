import { describe, expect, it } from 'vitest'
import { defaults, ms, percent, selectRows, type PauseRow } from './report'

const base: PauseRow = {
  id: 'a',
  label: 'D_9',
  kind: 'patrol',
  text: 'Туда',
  speaker: 'Рация',
  durationMs: 1800,
  lossMs: 800,
  status: 'blocked',
  pauses: [],
  previous: 'old',
  reason: '',
}
const rows: PauseRow[] = [
  base,
  {
    ...base,
    id: 'b',
    label: 'D_11',
    kind: 'story',
    text: '',
    speaker: '',
    beforeGame: 'Пошёл',
    status: 'review',
    lossMs: 100,
  },
  {
    ...base,
    id: 'c',
    label: 'D_10',
    kind: 'story',
    speaker: 'Люсия',
    status: 'ready',
    lossMs: 250,
    afterLossMs: 0,
    neighbours: [{ id: 'd', label: 'D_12', dubbed: false }],
  },
]

describe('Отбор дублей для проверки пауз', () => {
  const ids = (filters = {}) => selectRows(rows, { ...defaults, ...filters }).map((row) => row.id)
  it('ставит сюжет первым, сортирует по риску в группе и не переставляет исходные строки', () => {
    expect(ids()).toEqual(['c', 'b', 'a'])
    expect(ids({ order: 'risk' })).toEqual(['a', 'c', 'b'])
    expect(ids({ order: 'label' })).toEqual(['a', 'c', 'b'])
    expect(rows[0]).toBe(base)
  })
  it('учитывает риск до правки, пустые поля и пропуски у соседей', () => {
    expect(ids({ kind: 'story', min: 250, status: 'ready' })).toEqual(['c'])
    expect(ids({ status: 'missing' })).toEqual(['c'])
    expect(ids({ query: '  ПОШЕЛ' })).toEqual(['b'])
    expect(ids({ query: 'люси', min: 500 })).toEqual([])
  })
  it('отличает ноль от отсутствия оценки', () => {
    expect(ms(0)).toBe('0 мс')
    expect(percent(0)).toBe('0%')
    expect(ms()).toBe('—')
    expect(percent(null)).toBe('—')
  })
})
