import { useLayoutEffect, useRef } from 'react'
import { envelope } from './waveform'

type WaveProps = { data?: Float32Array; samples: number; offset?: number }

export function Waveform({ data, samples, offset = 0 }: WaveProps) {
  const ref = useRef<HTMLCanvasElement>(null)
  useLayoutEffect(() => {
    const canvas = ref.current!
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const paint = () => {
      const width = canvas.clientWidth,
        height = canvas.clientHeight
      if (!width || !height) return
      const ratio = window.devicePixelRatio || 1
      canvas.width = width * ratio
      canvas.height = height * ratio
      ctx.setTransform(ratio, 0, 0, ratio, 0, 0)
      ctx.fillStyle = getComputedStyle(canvas).color
      ctx.globalAlpha = 0.3
      ctx.fillRect(0, height / 2, width, 1)
      if (!data || !samples) return
      const bars = Math.ceil(width / 2)
      const peaks = envelope(data, samples, bars, offset)
      ctx.globalAlpha = 1
      for (let i = 0; i < bars; i++) {
        const high = peaks[2 * i]!,
          low = peaks[2 * i + 1]!
        if (high !== low)
          ctx.fillRect(i * 2, ((1 - high) * height) / 2, 1.5, Math.max(1, ((high - low) * height) / 2))
      }
    }
    const observer = new ResizeObserver(paint)
    observer.observe(canvas)
    paint()
    return () => observer.disconnect()
  }, [data, samples, offset])
  return <canvas aria-hidden="true" ref={ref} className="audio-wave" />
}
