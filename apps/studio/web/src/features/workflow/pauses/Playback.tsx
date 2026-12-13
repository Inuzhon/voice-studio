import { useCallback, useEffect, useRef, useState } from 'react'
import { Gamepad2, Play } from 'lucide-react'
import { api, message } from '@/shared/api'
import { decode, type Clip } from '@/features/audio/useClip'
import { Waveform } from '@/features/audio/WaveCanvas'
import { position, SAMPLE_RATE } from '@/features/audio/waveform'
import { seconds, type PauseRow } from './report'

type Variant = 'original' | 'before' | 'beforeGame' | 'after' | 'afterGame'
type Track = 'before' | 'after'

// A keyed player owns the clips for a single row of a single report.
export function Playback({
  run,
  row,
  selection,
  previous,
}: {
  run: string
  row: Pick<PauseRow, 'id' | 'hash' | 'durationMs' | 'pauses'>
  selection?: string
  previous?: string | null
}) {
  const { id, hash, pauses, durationMs } = row
  const player = useRef<HTMLAudioElement>(null)
  const request = useRef(0)
  const cache = useRef(new Map<Variant, Promise<Clip>>())
  const [tracks, setTracks] = useState<Partial<Record<Track, Clip>>>({})
  const [active, setActive] = useState<Variant>()
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const [cursor, setCursor] = useState(0)

  const load = useCallback(
    (variant: Variant) => {
      const clips = cache.current
      const saved = clips.get(variant)
      if (saved) return saved
      const source = selection
        ? api<Blob>('retakeAudio', {
            key: selection,
            run,
            id,
            variant,
            hash: variant === 'before' ? (previous ?? null) : hash,
          })
        : api<Blob>('pauseAudio', { run, id, variant })
      const next = source
        .then(decode)
        .then((clip) => {
          if (clips === cache.current && (variant === 'before' || variant === 'after'))
            setTracks((old) => ({ ...old, [variant]: clip }))
          return clip
        })
        .catch((e) => {
          clips.delete(variant)
          throw e
        })
      clips.set(variant, next)
      return next
    },
    [run, id, selection, hash, previous],
  )

  useEffect(() => {
    const audio = player.current
    const clips = cache.current
    // Do not fetch a sequence of full WAVs during typing or rapid navigation.
    const timer = setTimeout(() => {
      void load('before').catch(() => undefined)
      if (hash) void load('after').catch(() => undefined)
    }, 220)
    return () => {
      clearTimeout(timer)
      request.current++
      audio?.pause()
      audio?.removeAttribute('src')
      audio?.load()
      cache.current = new Map()
      for (const clip of clips.values())
        void clip.then(
          ({ url }) => URL.revokeObjectURL(url),
          () => undefined,
        )
    }
  }, [hash, load])

  async function play(variant: Variant, from = 0) {
    const audio = player.current
    if (!audio) return
    const token = ++request.current
    audio.pause()
    audio.removeAttribute('src')
    audio.load()
    setActive(variant)
    setCursor(0)
    setError('')
    setPending(true)
    try {
      const clip = await load(variant)
      if (request.current !== token) return
      audio.src = clip.url
      audio.currentTime = from * clip.duration
      await audio.play()
    } catch (e) {
      if (request.current === token) {
        setError(message(e))
        setActive(undefined)
      }
    } finally {
      if (request.current === token) setPending(false)
    }
  }

  function lane(track: Track, title: string) {
    const game = track === 'before' ? 'beforeGame' : 'afterGame'
    const clip = tracks[track]
    const name = !selection
      ? 'Целиком'
      : track === 'after'
        ? 'Лучший дубль'
        : previous
          ? 'Старый дубль'
          : 'Оригинал'
    return (
      <div className="pause-lane" key={track}>
        <strong>{title}</strong>
        <button
          className="pause-wave"
          aria-label={title + ' · воспроизвести с выбранного места'}
          title="Нажми на волну, чтобы послушать с этого места"
          onClick={(e) =>
            void play(
              active === game ? game : track,
              e.detail === 0 ? 0 : position(e.clientX, e.currentTarget.getBoundingClientRect()),
            )
          }
        >
          <Waveform
            data={clip?.pcm}
            samples={clip?.pcm.length ?? Math.round((durationMs * SAMPLE_RATE) / 1000)}
          />
          {pauses.map(({ startMs, endMs }) => (
            <i
              key={startMs}
              style={{
                left: (startMs / durationMs) * 100 + '%',
                width: ((endMs - startMs) / durationMs) * 100 + '%',
              }}
            />
          ))}
          {active && <b style={{ left: cursor + '%' }} />}
        </button>
        <div className="wf-actions">
          <button
            className="btn"
            aria-label={title + ' · ' + name}
            aria-pressed={active === track}
            onClick={() => void play(track)}
          >
            <Play size={13} /> {name}
          </button>
          {!selection && (
            <button
              className="btn"
              aria-label={title + ' · Как в игре'}
              aria-pressed={active === game}
              onClick={() => void play(game)}
            >
              <Gamepad2 size={15} /> Как в игре
            </button>
          )}
        </div>
      </div>
    )
  }

  return (
    <section className="pause-player" aria-label="Сравнить озвучку">
      {lane('before', 'До')}
      {hash && lane('after', 'После')}
      <div className="wf-actions pause-controls">
        {!selection && (
          <button
            className="btn"
            onClick={() => void play('original')}
            aria-pressed={active === 'original'}
          >
            <Play size={13} /> Оригинал
          </button>
        )}
        <audio
          ref={player}
          controls
          aria-label="Воспроизведение реплики"
          onTimeUpdate={(e) => {
            const audio = e.currentTarget
            setCursor(audio.duration ? Math.min(100, (audio.currentTime / audio.duration) * 100) : 0)
          }}
        />
        {pending && <small role="status">Загрузка…</small>}
      </div>
      {error && <p role="alert">{error}</p>}
      {!selection && (
        <small>
          <span className="pause-swatch" /> «Как в игре» заглушает все отмеченные паузы. Игра может
          пропустить только часть.
        </small>
      )}
      {pauses.length > 0 && (
        <details>
          <summary>
            Паузы оригинала · {pauses.length} <small>· Длина реплики {seconds(durationMs)}</small>
          </summary>
          <div className="wf-actions">
            {pauses.map(({ startMs, endMs }) => (
              <span className="mono" key={startMs}>
                {seconds(startMs)} — {seconds(endMs)}
              </span>
            ))}
          </div>
        </details>
      )}
    </section>
  )
}
