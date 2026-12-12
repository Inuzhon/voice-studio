import { describe, expect, it } from 'vitest'
import { clock, envelope, levels, position } from './waveform'

describe('Waveform and shared cursor', () => {
  it('retains fast transients, and silence beyond a shorter dub', () => {
    expect(Array.from(envelope(new Float32Array([0, 1, -1, 0.25]), 8, 4))).toEqual([
      1, 0, 0.25, -1, 0, 0, 0, 0,
    ])
  })
  it('paints zoomed windows using the original sample indices', () => {
    expect(Array.from(envelope(new Float32Array([0, 1, -1, 0.25]), 2, 1, 2))).toEqual([0.25, -1])
  })
  it('shows a real RMS and peak, without infinities for silence', () => {
    const values = levels(new Float32Array([1, 0]))
    expect(values.peak).toBe(0)
    expect(values.rms).toBeCloseTo(-3.01)
    expect(levels(new Float32Array(2)).peak).toBe(-120)
  })
  it('clamps a drag outside the timeline', () => {
    const rect = { left: 30, width: 400 }
    expect([0, 230, 500].map((x) => position(x, rect))).toEqual([0, 0.5, 1])
  })
  it('carries milliseconds into the next minute', () => {
    expect(clock(59.9998)).toBe('01:00.000')
  })
})
