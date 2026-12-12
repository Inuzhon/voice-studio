import { useEffect, useRef, useState } from 'react'
import { api, message } from '@/shared/api'
import { notice, useStudio } from '@/app/store'
import type { Part, Span, Words } from './recipe'
import { variantStyle, withContext } from './context'
import { useGeneration } from '@/features/generation/store'
import { isQwen, localName } from '@/features/generation/local'

interface Props {
  id: string
  base: string
  selection: Span
  source: string
  select: (s: string) => void
  prompt: string
  words: Words
  parts: Part[]
  setParts: (parts: Part[]) => void
}
export function Insert({ id, base, selection, source, select, parts, setParts, prompt, words }: Props) {
  const models = useStudio((s) => s.info?.models)
  const takes = useStudio((s) => s.entry?.takes)
  const [engine, setEngine] = useState(() => useGeneration.getState().engine)
  const [reference, setReference] = useState('base')
  const [text, setText] = useState(prompt)
  useEffect(() => setText(prompt), [prompt])
  const [style, setStyle] = useState('')
  const [pending, setPending] = useState<string[]>([])
  const [voices, setVoices] = useState<{ id: string; name: string }[]>([])
  const [context, setContext] = useState(false)
  const [count, setCount] = useState(1)
  const jobs = useStudio((s) => s.jobs)
  const [sending, setSending] = useState(false)
  useEffect(() => {
    api<{ id: string; name: string }[]>('voices')
      .then(setVoices)
      .catch((e) => notice(message(e), true))
  }, [])
  const file = useRef<HTMLInputElement>(null)
  useEffect(() => {
    const finished = jobs.filter(
      (j) => pending.includes(j.key) && ['done', 'cancelled', 'failed'].includes(j.state),
    )
    if (!finished.length) return
    setPending((old) => old.filter((k) => !finished.some((j) => j.key === k)))
    const key = finished.find((j) => j.state === 'done')?.key
    if (!key) {
      notice(finished[0].message, true)
      return
    }
    void api<Part[]>('parts', { id })
      .then((rows) => {
        setParts(rows)
        if (rows.some((p) => p.id === key)) select('part:' + key)
      })
      .catch((e) => notice(message(e), true))
  }, [id, pending, jobs, select, setParts])
  async function add(wav?: File) {
    if (wav && (!/\.wav$/i.test(wav.name) || wav.size > 63 * 1024 * 1024)) {
      notice('Выбери WAV до 63 МиБ', true)
      return
    }
    try {
      setSending(true)
      const request =
        !wav && context ? withContext(words, selection, text) : { text: text.trim() || wav?.name }
      for (let i = 0; i < (wav ? 1 : count); i++) {
        const fragment = {
          base,
          start: selection[0],
          end: selection[1],
          engine,
          reference: wav ? '' : reference,
          style: wav ? '' : engine === 'ZONOS3-Mini' ? variantStyle(style, i) : style,
          ...request,
        }
        const key = await api<string>(wav ? 'importPart' : 'fragment', { id, fragment }, wav)
        setPending((old) => [...old, key])
      }
      notice('Вставка добавлена в очередь')
    } catch (e) {
      notice(message(e), true)
    } finally {
      setSending(false)
    }
  }
  return (
    <section className="cut-insert">
      <select aria-label="Источник замены" value={source} onChange={(e) => select(e.target.value)}>
        <option value="">Выбери источник замены</option>
        {parts.map((p) => (
          <option key={p.id} value={'part:' + p.id}>
            {p.request.text} · {p.request.engine} · {p.seconds.toFixed(2)} с
          </option>
        ))}
        {takes?.map((t, i) => (
          <option key={t.id} value={'take:' + t.id}>
            Дубль {i + 1} · {t.source}
          </option>
        ))}
      </select>
      <details open={!!prompt}>
        <summary>
          Создать или загрузить вставку {pending.length ? '· В очереди ' + pending.length : ''}
        </summary>
        <div className="cut-bar">
          <select
            aria-label="Модель вставки"
            value={engine}
            onChange={(e) => setEngine(e.target.value)}
          >
            {Object.keys(models ?? {}).map((m) => (
              <option key={m} value={m}>
                {localName(m)}
              </option>
            ))}
          </select>
          <select
            aria-label="Голос вставки"
            value={reference}
            onChange={(e) => setReference(e.target.value)}
          >
            <option value="base">Голос дубля</option>
            <option value="original">Оригинал</option>
            <option value="">Автоматически</option>
            {voices.map((v) => (
              <option key={v.id} value={v.id}>
                {v.name}
              </option>
            ))}
          </select>
          <input
            aria-label="Текст вставки"
            value={text}
            placeholder="Текст вставки"
            maxLength={500}
            onChange={(e) => setText(e.target.value)}
          />
          {!isQwen(engine) && (
            <input
              aria-label="Подача вставки"
              value={style}
              maxLength={500}
              placeholder="Подача"
              onChange={(e) => setStyle(e.target.value)}
            />
          )}
          <label className="cut-check">
            <input type="checkbox" checked={context} onChange={(e) => setContext(e.target.checked)} />С
            соседними словами
          </label>
          <select
            aria-label="Количество вариантов"
            value={count}
            onChange={(e) => setCount(+e.target.value)}
          >
            {[1, 2, 3, 4].map((n) => (
              <option value={n} key={n}>
                {n} {n === 1 ? 'вариант' : 'варианта'}
              </option>
            ))}
          </select>
          <button
            className="btn"
            disabled={
              sending || !!pending.length || !text.trim() || !models?.[engine]?.startsWith('OK')
            }
            onClick={() => add()}
          >
            Синтезировать
          </button>
          <button
            className="btn"
            disabled={sending || !!pending.length}
            onClick={() => file.current?.click()}
          >
            Загрузить WAV
          </button>
          <input
            hidden
            ref={file}
            type="file"
            accept=".wav"
            onChange={(e) => {
              const f = e.target.files?.[0]
              if (f) void add(f)
              e.target.value = ''
            }}
          />
        </div>
      </details>
    </section>
  )
}
