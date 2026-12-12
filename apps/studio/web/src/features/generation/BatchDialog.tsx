import { useState } from 'react'
import { api } from '@/shared/api'
import { useStudio } from '@/app/store'
import { Modal } from '@/shared/ui'
import { acceptsDirection } from './catalog'
import { asDraft, readyToRecord, submit } from './record'
import { useGeneration } from './store'
import { useTask } from './hooks'
import { ChapterBatch } from './ChapterBatch'
import { localName } from './local'

const toggle = (current: string[], id: string) =>
  current.includes(id) ? current.filter((x) => x !== id) : [...current, id]
export function BatchDialog({ close }: { close: () => void }) {
  const info = useStudio((s) => s.info)
  const rows = useStudio((s) => s.rows)
  const active = useStudio((s) => s.row)
  const draft = useStudio((s) => s.draft)
  const { reference, engine, cloud } = useGeneration()
  const { busy, run } = useTask()
  const [picked, setPicked] = useState<string[]>(active ? [active.id] : [])
  const [engines, setEngines] = useState<string[]>([cloud?.provider ?? engine])
  const [cast, setCast] = useState(false)
  const [byChapter, setByChapter] = useState(false)
  const [rounds, setRounds] = useState(3)
  const [target, setTarget] = useState(80)
  const [floor, setFloor] = useState(35)
  const [mood, setMood] = useState(true)
  const [progress, setProgress] = useState('')
  const remote = cloud && engines.includes(cloud.provider) ? cloud : null
  const casting = !remote && cast
  const canPlan =
    casting &&
    info?.team.me.role === 'owner' &&
    engines.length > 0 &&
    engines.every((id) => Object.hasOwn(info.models, id))
  const chapterMode = canPlan && byChapter
  const options = {
    ...info?.models,
    ...(cloud
      ? {
          [cloud.provider]:
            info?.providers?.[cloud.provider] && cloud.voice.trim() ? 'OK' : 'Нет голоса или ключа',
        }
      : {}),
  }
  const items = rows
    .map((item) => ({
      id: item.row.id,
      draft: item.row.id === active?.id ? draft : asDraft(item),
      item,
    }))
    .filter((x) => x.item.row.status === 'single' && x.draft.text.trim())
  const lines = items.filter((x) => picked.includes(x.id)).map(({ id, draft }) => ({ id, draft }))
  const count = lines.length * (casting ? 1 : engines.length)
  const locked =
    busy ||
    !count ||
    count > 100 ||
    (casting && engines.length > 3) ||
    !engines.length ||
    engines.some((e) => !options[e]?.startsWith('OK'))
  async function enqueue() {
    if (!active) return
    const { settings } = await readyToRecord(active.id)
    const tags = new Map<string, string>()
    if (mood && acceptsDirection(remote)) {
      for (const [i, x] of lines.entries()) {
        setProgress('Подача · ' + (i + 1) + ' / ' + lines.length)
        tags.set(x.id, (await api<{ tag: string }>('emotion', { id: x.id })).tag)
      }
    }
    setProgress('')
    const scheduled = await submit(
      {
        lines,
        engines,
        cloud: remote,
        settings,
        reference,
        tags,
        casting: casting ? { rounds, target, voice_min: floor } : null,
      },
      (n) => setProgress('Заданий · ' + n + ' / ' + count),
    )
    if (scheduled) close()
  }
  return (
    <Modal
      title="Серия и подбор дублей"
      onClose={() => {
        if (!busy) close()
      }}
    >
      <fieldset disabled={busy} className="gen gen-bare gen-stack">
        <div className="gen-chips">
          {Object.entries(options).map(([m, status]) => (
            <button
              key={m}
              disabled={
                (!status.startsWith('OK') || (casting && engines.length >= 3)) && !engines.includes(m)
              }
              title={status}
              aria-pressed={engines.includes(m)}
              onClick={() => setEngines((current) => toggle(current, m))}
            >
              {localName(m)}
            </button>
          ))}
        </div>
        {casting && engines.length > 3 && (
          <small className="warn">Для подбора оставь до трёх моделей.</small>
        )}
        {remote ? (
          <section className="gen-card">
            <b>
              {remote.provider} · {remote.model} · {remote.voice}
            </b>
            <small>Один платный запрос на строку. Выбери реплики одного персонажа.</small>
            {acceptsDirection(remote) && (
              <label className="gen-check">
                <input type="checkbox" checked={mood} onChange={(e) => setMood(e.target.checked)} />
                Определить подачу каждой реплики до оплаты
              </label>
            )}
          </section>
        ) : (
          <label className="gen-check">
            <input type="checkbox" checked={cast} onChange={(e) => setCast(e.target.checked)} />
            Повторять слабые пробы и выбирать лучший дубль
          </label>
        )}
        {casting && (
          <section className="gen-card">
            <div className="gen-grid">
              <label>
                Макс. кругов
                <input
                  type="number"
                  min={1}
                  max={6}
                  value={rounds}
                  onChange={(e) => setRounds(+e.target.value)}
                />
              </label>
              <label>
                Балл из 100
                <input
                  type="number"
                  min={0}
                  max={100}
                  value={target}
                  onChange={(e) => setTarget(+e.target.value)}
                />
              </label>
              <label>
                Тембр от, %
                <input
                  type="number"
                  min={0}
                  max={100}
                  value={floor}
                  onChange={(e) => setFloor(+e.target.value)}
                />
              </label>
            </div>
            <small>
              GigaAM проверит слова. Ноль баллов запускает все круги.
              {!chapterMode && ' До ' + engines.length * lines.length * rounds + ' дублей.'}
            </small>
          </section>
        )}
        {canPlan && (
          <div className="gen-chips" role="group" aria-label="Выбор реплик">
            <button aria-pressed={!byChapter} onClick={() => setByChapter(false)}>
              Вручную
            </button>
            <button aria-pressed={byChapter} onClick={() => setByChapter(true)}>
              По главе
            </button>
          </div>
        )}
        {chapterMode ? (
          <ChapterBatch
            casting={{ engines, rounds, target, voice_min: floor }}
            busy={busy}
            run={run}
            close={close}
          />
        ) : (
          <>
            <div className="gen-between">
              <b>
                Реплики · {lines.length} / {items.length}
              </b>
              <div className="gen-chips">
                <button onClick={() => setPicked(items.map((x) => x.id))}>Все</button>
                <button onClick={() => setPicked(items.filter((x) => !x.item.takes).map((x) => x.id))}>
                  Без дублей
                </button>
                <button onClick={() => setPicked([])}>Снять</button>
              </div>
            </div>
            <div className="gen-list">
              {items.map((x) => (
                <label key={x.id} className="gen-check gen-line">
                  <input
                    type="checkbox"
                    checked={picked.includes(x.id)}
                    onChange={() => setPicked((current) => toggle(current, x.id))}
                  />
                  <span className="gen-grow">
                    <small>
                      {x.item.row.wave} · {x.draft.actor || x.item.row.hint}
                    </small>
                    {x.draft.text}
                  </span>
                </label>
              ))}
            </div>
            {count > 100 && <small className="warn">За один раз можно добавить до 100 заданий.</small>}
            <button
              className="btn primary"
              disabled={locked || !active}
              onClick={() =>
                run(async () => {
                  try {
                    await enqueue()
                  } finally {
                    setProgress('')
                  }
                })
              }
            >
              {busy ? progress || 'Подготовка…' : 'В очередь · ' + count}
            </button>
          </>
        )}
      </fieldset>
    </Modal>
  )
}
