export const SAMPLE_RATE = 48_000

export function clock(seconds: number) {
  const ms = Math.max(0, Math.round(seconds * 1000))
  const pad = (v: number, width = 2) => String(v).padStart(width, '0')
  return pad(Math.floor(ms / 60_000)) + ':' + pad(Math.floor(ms / 1000) % 60) + '.' + pad(ms % 1000, 3)
}

export function levels(pcm: Float32Array) {
  let peak = 0,
    power = 0
  for (const sample of pcm) {
    peak = Math.max(peak, Math.abs(sample))
    power += sample * sample
  }
  const db = (level: number) => 20 * Math.log10(Math.max(0.000001, level))
  return { peak: db(peak), rms: db(Math.sqrt(power / Math.max(1, pcm.length))) }
}

// Envelope in timeline coordinates. Transients are preserved and a shorter take is not stretched.
export function envelope(data: Float32Array, samples: number, bars: number, offset = 0) {
  const result = new Float32Array(bars * 2)
  for (let i = 0; i < bars; i++) {
    const start = offset + Math.floor((i * samples) / bars)
    const stop = Math.min(data.length, offset + Math.ceil(((i + 1) * samples) / bars))
    let hi = 0,
      lo = 0
    for (let j = start; j < stop; j++) {
      const value = data[j]!
      hi = Math.max(value, hi)
      lo = Math.min(value, lo)
    }
    result[i * 2] = hi
    result[i * 2 + 1] = lo
  }
  return result
}

export function position(x: number, rect: Pick<DOMRect, 'left' | 'width'>) {
  return Math.max(0, Math.min(1, (x - rect.left) / Math.max(1, rect.width)))
}

export function download(url: string, name: string) {
  const a = document.createElement('a')
  a.href = url
  a.download = name
  a.click()
}
