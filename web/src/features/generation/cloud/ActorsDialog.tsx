import { useEffect, useRef, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { api } from '@/shared/api'
import { notice, useStudio } from '@/app/store'
import { Modal } from '@/shared/ui'
import { pinChoice, useGeneration } from '../store'
import { eleven } from '../catalog'
import { errorText, useSample, useTask } from '../hooks'
import { ActorForms } from './ActorForms'
import type { Actor, Created, Quota } from './types'

type Tab = 'library' | 'design' | 'clone'
const tabs: Record<Tab, string> = { library: 'Мои голоса', design: 'По описанию', clone: 'Из записи' }
export function ActorsDialog({ close }: { close: () => void }) {
  const { cloud, reference, selectCloud, updateActors } = useGeneration()
  const profile = reference.startsWith('profile:')
  const row = useStudio((s) => s.row)
  const [tab, setTab] = useState<Tab>('library')
  const [query, setQuery] = useState('')
  const [name, setName] = useState('')
  const [quota, setQuota] = useState<Quota | null>(null)
  const [library, setLibrary] = useState<Actor[]>([])
  const [designs, setDesigns] = useState<Actor[]>([])
  const [status, setStatus] = useState('')
  const [locked, setLocked] = useState(false)
  const [pin, setPin] = useState(false)
  const ranking = useRef(false)
  const { busy, run } = useTask()
  const { play, playing, stop } = useSample()
  const active = busy || locked
  const voices = (
    tab === 'design'
      ? designs
      : library.filter((a) => (a.name + ' ' + a.id).toLowerCase().includes(query.toLowerCase()))
  )
    .slice()
    .sort((a, b) => (b.score?.percent ?? -1) - (a.score?.percent ?? -1))
  const demo = (a: Actor) =>
    a.blob ? Promise.resolve(a.blob) : api<Blob>('elevenPreview', { voice: a.id })
  function choose(id: string, label: string) {
    updateActors([{ id, name: label }])
    selectCloud(eleven, cloud?.model, id)
    if (pin && profile && cloud) {
      try {
        pinChoice(reference, { ...cloud, voice: id })
        notice('Голос закреплён за профилем в этом браузере')
      } catch (e) {
        notice(errorText(e), true)
      }
    }
    close()
  }
  function created(response: Created) {
    if (response.verification)
      setStatus('Подтверди голос в ElevenLabs, затем обнови список. ID ' + response.id)
    else choose(response.id, name.trim())
  }
  async function load() {
    const data = await api<{ voices: Actor[]; more: boolean }>('actors', { action: 'list' })
    setLibrary(data.voices)
    updateActors(data.voices)
    setStatus(data.more ? 'Показаны первые 100 голосов' : 'Голосов · ' + data.voices.length)
  }
  useEffect(() => {
    void run(load)
    return () => {
      ranking.current = false
    }
  }, [])
  const saveDesign = async (a: Actor) => {
    if (
      !name.trim() ||
      !confirm('Сохранить «' + a.name + '» как «' + name + '»? Голос займёт место в ElevenLabs.')
    )
      return
    created(
      await api<Created>('actors', {
        action: 'create',
        generated: a.id,
        description: a.description,
        name: name.trim(),
        confirmed: true,
      }),
    )
  }
  async function rank() {
    ranking.current = true
    stop()
    const items = voices.filter((a) => a.demo && !a.score)
    const update = tab === 'library' ? setLibrary : setDesigns
    let done = 0,
      last = ''
    for (const [i, a] of items.entries()) {
      if (!ranking.current) break
      setStatus('Сравниваем ' + (i + 1) + ' / ' + items.length + ' · ' + a.name)
      try {
        const blob = await demo(a)
        if (!ranking.current) break
        const score = await api<Actor['score']>(
          'actors',
          { action: 'score', reference: profile ? reference : 'original', id: row?.id },
          blob,
        )
        update((prev) => prev.map((x) => (x.id === a.id ? { ...x, blob, score } : x)))
        done++
      } catch (e) {
        last = errorText(e)
      }
    }
    ranking.current = false
    setStatus('Оценено · ' + done + ' / ' + items.length + ' ' + last)
  }
  return (
    <Modal
      title="Кастинг ElevenLabs"
      onClose={() => {
        if (!active) close()
      }}
    >
      <div className="gen gen-stack">
        <div className="gen-between">
          <div className="gen-chips">
            {(Object.keys(tabs) as Tab[]).map((t) => (
              <button
                key={t}
                disabled={active}
                aria-pressed={tab === t}
                onClick={() => {
                  stop()
                  setStatus('')
                  setTab(t)
                }}
              >
                {tabs[t]}
              </button>
            ))}
          </div>
          <button
            className="btn"
            disabled={active}
            onClick={() => run(async () => setQuota(await api<Quota>('actors', { action: 'quota' })))}
          >
            Лимиты
          </button>
        </div>
        {quota && (
          <small>
            {quota.tier}{' '}
            {quota.limit != null && quota.used != null
              ? ' · кредитов ' + (quota.limit - quota.used)
              : ''}
            {quota.slots != null ? ' · лимит голосов ' + quota.slots : ''}
            {quota.instant != null ? ' · IVC ' + (quota.instant ? 'доступен' : 'недоступен') : ''}
          </small>
        )}
        {profile && (
          <label className="gen-check">
            <input
              type="checkbox"
              checked={pin}
              disabled={active}
              onChange={(e) => setPin(e.target.checked)}
            />
            Закрепить выбранный голос и модель за профилем в этом браузере
          </label>
        )}
        {tab === 'library' ? (
          <div className="gen-inline">
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Имя или ID голоса"
              aria-label="Поиск голоса"
            />
            <button className="btn" disabled={active} onClick={() => run(load)}>
              Обновить
            </button>
          </div>
        ) : (
          <>
            <label>
              Имя голоса
              <input
                value={name}
                disabled={active}
                onChange={(e) => setName(e.target.value)}
                maxLength={64}
              />
            </label>
            <ActorForms
              name={name}
              tab={tab}
              design={setDesigns}
              created={created}
              locked={active}
              lock={setLocked}
            />
          </>
        )}
        {tab !== 'clone' && (
          <>
            {ranking.current ? (
              <button
                className="btn"
                onClick={() => {
                  ranking.current = false
                  setStatus('Останавливаем…')
                }}
              >
                Остановить сравнение
              </button>
            ) : (
              <button
                className="btn"
                disabled={
                  active ||
                  !voices.some((a) => a.demo && !a.score) ||
                  (!profile && row?.status !== 'single')
                }
                onClick={() => run(rank)}
              >
                Сравнить демо с {profile ? 'профилем' : 'оригиналом'}
              </button>
            )}
            <div className="gen-list">
              {voices.map((a) => (
                <div key={a.id} className="gen-line">
                  <button
                    className="btn icon"
                    disabled={!a.demo}
                    aria-label={'Слушать ' + a.name}
                    onClick={() => play(a.id, () => demo(a))}
                  >
                    {playing === a.id ? <Square size={14} /> : <Play size={14} />}
                  </button>
                  <span className="gen-grow">
                    {a.name} {a.score && <b className="good">{a.score.percent}%</b>}
                    <small>{a.score?.warning || a.category}</small>
                  </span>
                  {tab === 'design' ? (
                    <button
                      className="btn"
                      disabled={!name.trim() || active}
                      onClick={() => run(() => saveDesign(a))}
                    >
                      Сохранить
                    </button>
                  ) : (
                    <button className="btn" disabled={active} onClick={() => choose(a.id, a.name)}>
                      Выбрать
                    </button>
                  )}
                </div>
              ))}
            </div>
          </>
        )}
        <small role="status">{status || (active ? 'Выполняем запрос…' : '')}</small>
      </div>
    </Modal>
  )
}
