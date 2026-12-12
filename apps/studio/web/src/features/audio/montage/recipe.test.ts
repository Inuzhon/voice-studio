import { describe, expect, it } from 'vitest'
import { makeStep, revisedWords, defaults, unpack, quietCuts } from './recipe'
describe('Montage recipes', () => {
  it('finds nearby pauses and respects absolute edges', () => {
    const pcm = new Float32Array(15000).fill(0.8)
    pcm.fill(0, 2000, 3000)
    pcm.fill(0, 10000, 11000)
    const [a, b] = quietCuts(pcm, [3500, 9000])
    expect(a).toBeLessThan(3000)
    expect(b).toBeGreaterThan(10000)
    expect(quietCuts(pcm, [0, pcm.length])).toEqual([0, pcm.length])
  })
  it('rejects empty corrections and a missing donor', () => {
    for (const mode of ['adjust', 'move', 'replace'] as const) {
      expect(() => makeStep(mode, [0, 4800], defaults, '', [0, 0], '')).toThrow()
    }
  })
  it('converts milliseconds to samples and skips hidden controls', () => {
    const step = makeStep(
      'move',
      [0, 4800],
      { ...defaults, offset: 10, gain: 2, tempo: 1.2 },
      'take:test',
      [5, 80],
      '',
    )
    expect(step.edit).toMatchObject({
      offset: 480,
      gain: 0,
      tempo: 1,
      fade: 384,
      src_start: 0,
      src_end: 0,
    })
    expect(step.donor).toBe('')
  })
  it('places donor words at their new timestamps', () => {
    const step = makeStep('replace', [0, 48000], defaults, 'part:x', [0, 96000], '')
    const report = {
      start: 0,
      end: 48000,
      src_start: 0,
      src_end: 96000,
      dst_start: 0,
      dst_end: 48000,
      tempo: 2,
      pitch: 0,
      gain: 0,
      fade: 0,
      warnings: [],
    }
    const result = revisedWords(
      [
        { text: 'А', start: 0, end: 0.5 },
        { text: 'Б', start: 1, end: 1.5 },
      ],
      [step],
      [report],
      () => [{ text: 'В', start: 0.5, end: 1.5 }],
    )
    expect(result).toEqual([
      { text: 'В', start: 0.25, end: 0.75 },
      { text: 'Б', start: 1, end: 1.5 },
    ])
  })
  it('reads the little-endian preview header and rejects truncated packets', () => {
    const json = new TextEncoder().encode(JSON.stringify({ reports: [], digest: 'digest' }))
    const packet = new ArrayBuffer(4 + json.length + 8)
    new DataView(packet).setUint32(0, json.length, true)
    new Uint8Array(packet).set(json, 4)
    expect(unpack(packet).blob.size).toBe(8)
    expect(() => unpack(packet.slice(0, 8))).toThrow()
  })
})
