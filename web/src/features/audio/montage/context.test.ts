import { describe, expect, it } from 'vitest'
import { withContext, match, selectionForWords, variantStyle } from './context'
const words = ['Да', 'нет', 'да', 'точно'].map((text, i) => ({ text, start: i, end: i + 1 }))
describe('Editing a single word', () => {
  it('uses the same occurrence when selecting a donor', () => {
    expect(match(words, [96000, 144000], words)).toEqual([2, 3])
    expect(match(words, [96000, 144000], words.slice(0, 2))).toBeNull()
  })
  it('includes context but selects only the replacement', () => {
    const result = withContext(words, [96000, 144000], 'может быть')
    expect(result).toEqual({ context: [2, 4], text: 'Да нет может быть точно.' })
    expect(selectionForWords(words, result.context, 4 * 48000)).toEqual([96000, 192000])
  })
  it('prevents a synthetic context without neighbours', () => {
    expect(() => withContext(words, [0, 192000], 'тест')).toThrow()
  })
  it('increments an explicit ZONOS seed across variants', () => {
    expect(variantStyle('злость, seed=100', 2)).toBe('злость, seed=102')
  })
})
