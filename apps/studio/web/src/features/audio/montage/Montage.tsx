import { useEffect, useMemo, useState } from 'react'
import { Pause, Undo2, Redo2, Repeat } from 'lucide-react'
import { api, message } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import { Modal } from '@/shared/ui'
import type { Line, Take } from '@/shared/types'
import { useClip, type Clip } from '../useClip'
import { match, selectionForWords } from './context'
import { voiceCorrections } from './corrections'
import { Controls, names } from './Controls'
import { Insert } from './Insert'
import { Selection } from './Selection'
import { useMontage, type Snapshot } from './useMontage'
import { makeStep, revisedWords, defaults, type Part, type Mode, type Span } from './recipe'
import './montage.css'

type Props = { line: Line; take: Take; base: Clip; close: () => void }
export function Montage(props: Props) {
  const { line, take, base, close } = props
  const [snapshot, reopen] = useState<Snapshot>()
  const original = useStudio((s) => s.entry?.takes.find((t) => t.id === snapshot?.recipe.base))
  const audio = useClip(line.id, original?.id)
  if (!snapshot)
    return (
      <Session {...props} openHistory={() => reopen({ ...take.montage, clip: base } as Snapshot)} />
    )
  if (!original || !audio.clip)
    return (
      <Modal title="История монтажа" onClose={close}>
        <p>{!original ? 'Исходный дубль удалён' : audio.error || 'Загружаем исходный дубль…'}</p>
        <button className="btn" onClick={() => reopen(undefined)}>
          Вернуться
        </button>
      </Modal>
    )
  return (
    <Session
      key={original.id}
      line={line}
      take={original}
      base={audio.clip}
      close={close}
      snapshot={snapshot}
      textOverride={take.draft.text}
    />
  )
}
function Session({
  line,
  take,
  base,
  close,
  snapshot,
  openHistory,
  textOverride,
}: Props & { snapshot?: Snapshot; openHistory?: () => void; textOverride?: string }) {
  const { id } = line
  const mx = useMontage(id, take.id, base, textOverride ?? take.draft.text, close, snapshot)
  const { state, view, apply, listen, edit } = mx
  const { steps, index, selection, text } = state
  const [source, select] = useState('')
  const [mode, setMode] = useState<Mode>('adjust')
  const [options, setOptions] = useState(defaults)
  const [parts, setParts] = useState<Part[]>([])
  const [portion, setPortion] = useState<Span>([0, 0])
  const [prompt, setPrompt] = useState('')
  const takes = useStudio((s) => s.entry?.takes)
  const donor = useClip(id, source || undefined)
  const clip = donor.clip
  const latest = view.reports.at(-1)
  useEffect(() => {
    api<Part[]>('parts', { id })
      .then(setParts)
      .catch((e) => notice(message(e), true))
  }, [id])
  const transcript = (key: string) =>
    key.startsWith('part:')
      ? parts.find((p) => 'part:' + p.id === key)?.transcript
      : takes?.find((t) => 'take:' + t.id === key)?.transcript
  const words = useMemo(
    () =>
      revisedWords(
        take.transcript?.words ?? [],
        steps,
        view.reports,
        (k) => transcript(k)?.words ?? [],
      ),
    [take, steps, view.reports, parts, takes],
  )
  const part = parts.find((p) => 'part:' + p.id === source)
  const donorTranscript = transcript(source)
  useEffect(() => {
    if (!clip) return
    const sourceWords = donorTranscript?.words ?? []
    const range = part
      ? (donorTranscript?.exact && part.request.context) || null
      : match(words, selection, sourceWords)
    setPortion(selectionForWords(sourceWords, range, clip.pcm.length))
  }, [clip, selection])
  const corrections = useMemo(() => voiceCorrections(words, text), [words, text])
  function add(previewOnly = false) {
    try {
      const step = makeStep(mode, selection, options, source, portion, prompt)
      void apply({ ...state, index: index + 1, steps: [...steps.slice(0, index), step] }, previewOnly)
    } catch (e) {
      notice(message(e), true)
    }
  }
  const around: Span = [
    Math.max(0, selection[0] - 12000),
    Math.min(base.pcm.length, selection[1] + 12000),
  ]
  useEffect(() => {
    function keys(e: KeyboardEvent) {
      if (
        mx.busy ||
        e.defaultPrevented ||
        e.altKey ||
        (e.target instanceof Element &&
          e.target.closest('input,textarea,select,[contenteditable=true]'))
      )
        return
      if (e.ctrlKey || e.metaKey) {
        if (e.code !== 'KeyZ' && e.code !== 'KeyY') return
        const n = index + (e.code === 'KeyY' || e.shiftKey ? 1 : -1)
        if (n >= 0 && n <= steps.length) void apply({ ...state, index: n })
      } else if (e.code === 'Space' && !(e.target instanceof HTMLButtonElement)) mx.toggle()
      else if (e.code === 'KeyA') listen(base, around)
      else if (e.code === 'KeyB') listen(view.clip, around)
      else if (mode === 'move' && ['ArrowLeft', 'ArrowRight'].includes(e.key))
        setOptions({
          ...options,
          offset: options.offset + (e.shiftKey ? 10 : 1) * (e.key === 'ArrowRight' ? 1 : -1),
        })
      else return
      e.preventDefault()
    }
    document.addEventListener('keydown', keys)
    return () => document.removeEventListener('keydown', keys)
  })
  return (
    <Modal title="Монтаж дубля" wide onClose={close}>
      <fieldset className="cut-editor" disabled={mx.busy}>
        <div className="cut-bar">
          <button
            className="btn"
            title="Оригинал с контекстом · A"
            onClick={() => listen(base, around)}
          >
            До
          </button>
          <button
            className="btn"
            title="Результат с контекстом · B"
            onClick={() => listen(view.clip, around)}
          >
            После
          </button>
          <button
            className={mx.loop ? 'btn primary' : 'btn'}
            aria-label="Повтор выделения"
            aria-pressed={mx.loop}
            onClick={mx.toggleLoop}
          >
            <Repeat size={14} />
          </button>
          <button className="btn" onClick={() => listen(view.clip)}>
            Вся реплика
          </button>
          <button className="btn" aria-label="Остановить" onClick={mx.stop}>
            <Pause size={14} />
          </button>
          <div className="audio-spacer" />
          {take.montage && openHistory && (
            <button
              className="btn"
              onClick={() => {
                if (!index || confirm('Заменить текущие правки историей дубля?')) openHistory()
              }}
            >
              История дубля
            </button>
          )}
          {mx.offer && (
            <button className="btn" onClick={() => mx.offer && apply(mx.offer)}>
              Восстановить черновик · {mx.offer.index}
            </button>
          )}
          <button
            className="btn"
            aria-label="Отменить правку"
            disabled={!index}
            onClick={() => apply({ ...state, index: index - 1 })}
          >
            <Undo2 size={15} />
          </button>
          <b>
            {index} / {steps.length}
          </b>
          <button
            className="btn"
            aria-label="Повторить правку"
            disabled={index >= steps.length}
            onClick={() => apply({ ...state, index: index + 1 })}
          >
            <Redo2 size={15} />
          </button>
        </div>
        <Selection
          title="Дубль"
          clip={view.clip}
          span={selection}
          onChange={(s) => edit({ selection: s })}
          words={words}
          listen={listen}
        />
        <div className="cut-bar">
          <input
            style={{ flex: 1 }}
            aria-label="Итоговый текст"
            placeholder="Итоговый текст"
            value={text}
            onChange={(e) => edit({ text: e.target.value })}
          />
          {!!words.length && (
            <button className="btn" onClick={() => edit({ text: words.map((w) => w.text).join(' ') })}>
              Из распознавания
            </button>
          )}
        </div>
        {corrections.length > 0 && (
          <div className="take-words">
            Проверь слова
            {corrections.map((c, i) => (
              <button
                key={i}
                onClick={() => {
                  edit({ selection: selectionForWords(words, [c.start, c.end], base.pcm.length) })
                  setMode(c.after ? 'replace' : 'mute')
                  setPrompt(c.after)
                }}
              >
                {c.before} → {c.after || 'тишина'}
              </button>
            ))}
          </div>
        )}
        <Controls mode={mode} setMode={setMode} options={options} setOptions={setOptions} />
        {mode === 'replace' && (
          <>
            <Insert
              id={id}
              base={take.id}
              selection={selection}
              parts={parts}
              setParts={setParts}
              source={source}
              select={select}
              prompt={prompt}
              words={words}
            />
            {part?.request.context && !donorTranscript?.exact && (
              <small className="warn">Проверь слова на слух и выдели вставку без контекста.</small>
            )}
            {donor.error && (
              <button className="btn" onClick={donor.retry}>
                Повторить · {donor.error}
              </button>
            )}
            {clip && (
              <Selection
                key={source}
                title="Вставка"
                clip={clip}
                span={portion}
                words={donorTranscript?.words ?? []}
                onChange={setPortion}
                listen={listen}
              />
            )}
          </>
        )}
        <div className="cut-bar">
          <button
            className="btn"
            disabled={index >= 64 || (mode === 'replace' && !clip)}
            onClick={() => add(true)}
          >
            Проба
          </button>
          <button
            className="btn primary"
            disabled={index >= 64 || (mode === 'replace' && !clip)}
            onClick={() => add()}
          >
            Применить и послушать
          </button>
          <span className="muted">
            {mx.busy ? 'Обработка…' : mx.status || 'Выдели фрагмент на дорожке или нажми на слово'}
          </span>
        </div>
        {latest && (
          <div className="muted">
            Последняя правка · {latest.tempo.toFixed(2)}× · {latest.pitch.toFixed(1)} пт ·{' '}
            {latest.gain.toFixed(1)} дБ <span className="warn">{latest.warnings.join(' ')}</span>
          </div>
        )}
        <div className="take-words">
          {steps.map((s, i) => (
            <button
              key={i}
              aria-pressed={i < index}
              onClick={() => apply({ ...state, index: i + 1, selection: [s.edit.start, s.edit.end] })}
            >
              {i + 1} · {names[s.edit.mode]}
            </button>
          ))}
        </div>
        <div className="cut-bar">
          <button className="btn" onClick={mx.save}>
            Сохранить черновик
          </button>
          <button
            className="btn primary"
            disabled={!index || !view.digest || !text.trim()}
            onClick={mx.publish}
          >
            Записать новый дубль
          </button>
        </div>
      </fieldset>
    </Modal>
  )
}
