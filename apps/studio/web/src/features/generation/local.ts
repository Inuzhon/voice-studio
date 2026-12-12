// The original CPU engine keeps its identifier for existing takes and queued jobs.
export const localName = (id: string) => (id === 'Qwen3-TTS' ? 'Qwen3-TTS 0.6B · CPU' : id)
export const isQwen = (id: string) => id === 'Qwen3-TTS' || id.startsWith('Qwen3-TTS ')

const key = 'vs-local-engine'
const localIds = [
  'VoxCPM2',
  'ZONOS3-Mini',
  'Qwen3-TTS',
  'Qwen3-TTS 1.7B · CPU',
  'Qwen3-TTS 0.6B · CUDA',
  'Qwen3-TTS 1.7B · CUDA',
]

export function selectedEngine() {
  try {
    const stored = localStorage.getItem(key)
    if (stored && localIds.includes(stored)) return stored
  } catch {
    // Session-only selection when browser storage is disabled.
  }
  return 'VoxCPM2'
}

export function saveEngine(id: string) {
  if (!localIds.includes(id)) return
  try {
    localStorage.setItem(key, id)
  } catch {
    // The selection still applies to the current session.
  }
}
