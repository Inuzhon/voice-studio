import { useState } from 'react'
import { notice, useStudio } from '@/app/store'
import {
  chapterRequest,
  confirmChapter,
  planChapter,
  type ChapterCasting,
  type ChapterPreview,
} from './chapter'
import { profileTitle } from './profiles/types'
import { useGeneration } from './store'

interface Props {
  casting: ChapterCasting
  busy: boolean
  run: (task: () => Promise<void>) => Promise<void>
  close: () => void
}

export function ChapterBatch({ casting, ...actions }: Props) {
  const active = useStudio((s) => s.row)
  const rows = useStudio((s) => s.rows)
  const settings = useStudio((s) => s.settings)
  const { reference, profiles, samples } = useGeneration()
  const [chapter, setChapter] = useState(1)
  const [limit, setLimit] = useState(10)
  const [actor, setActor] = useState('')
  const [inferred, setInferred] = useState(false)
  const [emotion, setEmotion] = useState(false)
  const [replaceImported, setReplaceImported] = useState(false)
  const [useVoice, setUseVoice] = useState(false)
  const profile = profiles.find((p) => 'profile:' + p.id === reference)
  const voice = profile ? profileTitle(profile) : samples.find((s) => s.id === reference)?.name
  const roles = new Set(
    rows.map(({ row, draft }) => draft?.actor?.trim() || row.hint.trim()).filter(Boolean),
  )
  const request = chapterRequest(
    {
      chapter,
      limit,
      actor,
      inferred,
      emotion,
      replaceImported,
      reference: useVoice ? reference : 'original',
    },
    casting,
    settings,
  )
  return (
    <>
      <section className="gen-card">
        <small>
          В порядке сюжета по всей главе. Студия пропускает опубликованные реплики и строки со своими
          дублями.
        </small>
        <div className="gen-grid">
          <label>
            Глава
            <select value={chapter} onChange={(e) => setChapter(+e.target.value)}>
              {[1, 2, 3, 4, 5].map((n) => (
                <option key={n} value={n}>
                  Глава {n}
                </option>
              ))}
            </select>
          </label>
          <label>
            Лимит реплик
            <input
              type="number"
              min={1}
              max={1000}
              value={limit || ''}
              onChange={(e) => setLimit(+e.target.value)}
            />
          </label>
        </div>
        <label>
          Роль · точное совпадение
          <input
            list="chapter-roles"
            placeholder="Все роли"
            value={actor}
            onChange={(e) => {
              setActor(e.target.value)
              setUseVoice(false)
            }}
          />
          <datalist id="chapter-roles">
            {[...roles].map((role) => (
              <option key={role} value={role} />
            ))}
          </datalist>
        </label>
        {actor.trim() && reference && reference !== 'original' ? (
          <label className="gen-check">
            <input type="checkbox" checked={useVoice} onChange={(e) => setUseVoice(e.target.checked)} />
            Использовать выбранный образец · {voice || reference}
          </label>
        ) : null}
        {request.reference === 'original' && (
          <small>Для каждой реплики берётся её оригинальный голос.</small>
        )}
        <label className="gen-check">
          <input type="checkbox" checked={inferred} onChange={(e) => setInferred(e.target.checked)} />
          Включить примерные привязки к главе
        </label>
        <label className="gen-check">
          <input
            type="checkbox"
            checked={replaceImported}
            onChange={(e) => setReplaceImported(e.target.checked)}
          />
          Перегенерировать импортированную озвучку
        </label>
        {replaceImported && (
          <small>
            В серию также попадут строки с выбранным импортом. Его заменит только лучший дубль,
            прошедший проверку. Остальные пробы сохранятся для прослушивания.
          </small>
        )}
        {casting.engines.includes('ZONOS3-Mini') && (
          <label className="gen-check">
            <input type="checkbox" checked={emotion} onChange={(e) => setEmotion(e.target.checked)} />
            Определить эмоции оригинала для ZONOS
          </label>
        )}
      </section>
      <Preview
        key={JSON.stringify([active?.id, request])}
        id={active?.id}
        request={request}
        {...actions}
      />
    </>
  )
}

function Preview({
  id,
  request,
  busy,
  run,
  close,
}: Omit<Props, 'casting'> & { id?: string; request: ReturnType<typeof chapterRequest> }) {
  const [plan, setPlan] = useState<ChapterPreview | null>(null)
  const models = useStudio((s) => s.info?.models)
  const {
    limit,
    casting: { engines, rounds, target, voice_min },
  } = request
  const valid =
    Number.isInteger(limit) &&
    limit >= 1 &&
    limit <= 1000 &&
    Number.isInteger(rounds) &&
    rounds >= 1 &&
    rounds <= 6 &&
    [target, voice_min].every((n) => n >= 0 && n <= 100) &&
    engines.every((e) => models?.[e]?.startsWith('OK'))
  async function enqueue() {
    if (!plan) return
    try {
      if (!(await confirmChapter(request, plan))) return
    } catch (e) {
      setPlan(null)
      throw e
    }
    notice('Глава добавлена в очередь · ' + plan.count)
    try {
      await useStudio.getState().refresh()
    } finally {
      close()
    }
  }
  return (
    <>
      <button
        className="btn"
        disabled={!id || !valid}
        onClick={() => id && run(async () => setPlan(await planChapter(id, request)))}
      >
        {busy && !plan ? 'Подготовка…' : plan ? 'Обновить план' : 'Предпросмотр главы'}
      </button>
      {plan && (
        <>
          <div className="gen-between" aria-live="polite">
            <b>Реплик · {plan.count}</b>
            <small>Максимум проб · {plan.variants}</small>
          </div>
          {plan.count ? (
            <>
              <div className="gen-list">
                {plan.preview.length < plan.count && (
                  <small>
                    Показаны первые {plan.preview.length} из {plan.count}
                  </small>
                )}
                {plan.preview.map((line, i) => (
                  <div className="gen-line" key={line.wave + i}>
                    <span className="gen-grow">
                      <small>
                        {line.wave} · {line.actor || 'Без роли'}
                      </small>
                      {line.text}
                    </span>
                  </div>
                ))}
              </div>
              <button
                className="btn primary"
                disabled={!valid || !plan.digest}
                onClick={() => run(enqueue)}
              >
                В очередь · {plan.count}
              </button>
            </>
          ) : (
            <small>Подходящих реплик нет. Проверь главу и название роли.</small>
          )}
        </>
      )}
    </>
  )
}
