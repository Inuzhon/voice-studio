import { afterEach, expect, it, vi } from 'vitest'
import { isQwen, localName, saveEngine, selectedEngine } from './local'

afterEach(() => vi.unstubAllGlobals())

it('keeps the CPU identifier and selects explicit Qwen variants per browser', () => {
  let value = 'ElevenLabs'
  vi.stubGlobal('localStorage', {
    getItem: () => value,
    setItem: (_key: string, id: string) => {
      value = id
    },
  })
  expect(selectedEngine()).toBe('VoxCPM2')
  expect(localName('Qwen3-TTS')).toBe('Qwen3-TTS 0.6B · CPU')
  for (const id of [
    'Qwen3-TTS',
    'Qwen3-TTS 1.7B · CPU',
    'Qwen3-TTS 0.6B · CUDA',
    'Qwen3-TTS 1.7B · CUDA',
  ]) {
    saveEngine(id)
    expect(selectedEngine()).toBe(id)
    expect(isQwen(id)).toBe(true)
  }
  saveEngine('ElevenLabs')
  expect(selectedEngine()).toBe('Qwen3-TTS 1.7B · CUDA')
})
