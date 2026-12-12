import { useState } from 'react'
import { Play, Square, X } from 'lucide-react'
import { api } from '@/shared/api'
import { Modal } from '@/shared/ui'
import { useStudio } from '@/app/store'
import { useSample, useTask, errorText } from '../hooks'
import { useGeneration } from '../store'
import { profileTitle, sourceId, type Profile, type Source, type Sample } from './types'
import { SamplePicker } from './SamplePicker'

const empty: Profile = {
  id: '',
  name: '',
  state: '',
  emotion: '',
  revision: 0,
  chosen: 0,
  pinned: null,
  loo: [],
  samples: [],
  calibration: null,
  nearest: [],
}
export function ProfilesDialog({ close }: { close: () => void }) {
  const { reference, profiles, setReference, fetchLibrary } = useGeneration()
  const owner = useStudio((s) => s.info?.team.me.role === 'owner')
  const row = useStudio((s) => s.row)
  const take = useStudio((s) => s.take)
  const actor = useStudio((s) => s.draft.actor)
  const [p, setP] = useState(
    () =>
      profiles.find((v) => 'profile:' + v.id === reference) ?? profiles[0] ?? { ...empty, name: actor },
  )
  const [dirty, setDirty] = useState(false)
  const [result, setResult] = useState('')
  const { busy, run } = useTask()
  const { playing, play, stop } = useSample()
  const listen = (s: Source) =>
    play(sourceId(s), () =>
      api<Blob>('audio', { id: s.id || '', take: s.take || '', voice: s.voice || undefined }),
    )
  const discard = () => !busy && (!dirty || confirm('Отменить несохранённые изменения профиля?'))
  const update = (patch: Partial<Profile>) => {
    setDirty(true)
    setResult('')
    setP((prev) => ({ ...prev, ...patch }))
  }
  const remove = (i: number) =>
    update({
      samples: p.samples.filter((_, k) => i !== k),
      pinned: p.pinned === null || p.pinned === i ? null : p.pinned > i ? p.pinned - 1 : p.pinned,
    })
  const add = async (sources: Source[]) => {
    const list = [...p.samples]
    const errors: string[] = []
    for (const [i, source] of sources.entries()) {
      setResult('Подготовка ' + (i + 1) + ' / ' + sources.length)
      try {
        const s = await api<Sample>('profiles', { action: 'prepare', source })
        if (list.some((x) => x.hash === s.hash)) errors.push('Повторяющийся образец')
        else list.push(s)
      } catch (e) {
        errors.push(errorText(e))
      }
    }
    if (list.length !== p.samples.length) update({ samples: list })
    setResult(errors.length ? 'Пропущено ' + errors.length + ' · ' + errors[0] : '')
  }
  const save = async () => {
    setResult('Пересчитываем профиль…')
    const data = await api<Profile>('profiles', {
      action: 'save',
      id: p.id,
      name: p.name,
      state: p.state,
      emotion: p.emotion,
      pinned: p.pinned,
      sources: p.samples.map((s) => s.source),
    })
    setP(data)
    setDirty(false)
    setResult('Сохранена версия ' + data.revision)
    if (reference === 'profile:' + p.id) setReference('profile:' + data.id)
    await fetchLibrary()
  }
  function apply(series = false) {
    setReference('profile:' + p.id)
    if (series) useStudio.getState().setDialog('batch')
    else close()
  }
  async function compare() {
    const m = await api<{ percent: number; calibrated?: number; warning?: string }>('profiles', {
      action: 'compare',
      id: p.id,
      source: { id: row?.id, take: take?.id },
    })
    setResult(
      'Тембр · ' +
        m.percent +
        '%' +
        (m.calibrated != null ? ' · с калибровкой ' + m.calibrated + '%' : '') +
        ' ' +
        (m.warning || ''),
    )
  }
  return (
    <Modal
      title="Профили персонажей"
      wide
      onClose={() => {
        if (discard()) close()
      }}
    >
      <fieldset className="gen gen-bare gen-stack" disabled={busy}>
        <select
          aria-label="Профиль"
          value={p.id}
          onChange={(e) => {
            if (!discard()) return
            stop()
            setDirty(false)
            setResult('')
            setP(profiles.find((v) => v.id === e.target.value) ?? { ...empty, name: actor })
          }}
        >
          {owner && <option value="">Новый профиль</option>}
          {profiles.map((v) => (
            <option key={v.id} value={v.id}>
              {profileTitle(v)} · {v.samples.length}
            </option>
          ))}
        </select>
        <div className={owner ? 'gen-grid' : 'gen-stack'}>
          <section className="gen-stack">
            <label>
              Имя
              <input
                disabled={!owner}
                maxLength={72}
                value={p.name}
                onChange={(e) => update({ name: e.target.value })}
              />
            </label>
            <div className="gen-grid">
              {(['state', 'emotion'] as const).map((k) => (
                <label key={k}>
                  {k === 'state' ? 'Состояние' : 'Эмоция'}
                  <input
                    disabled={!owner}
                    maxLength={48}
                    value={p[k]}
                    onChange={(e) => update({ [k]: e.target.value })}
                  />
                </label>
              ))}
            </div>
            <b>Образцы · {p.samples.length} / 24</b>
            {owner && (
              <label className="gen-check">
                <input
                  type="radio"
                  name="pinned"
                  checked={p.pinned === null}
                  onChange={() => update({ pinned: null })}
                />
                Выбирать образец для синтеза автоматически
              </label>
            )}
            <div className="gen-list">
              {p.samples.map((s, i) => (
                <div className="gen-line" key={s.hash}>
                  <button
                    className="btn icon"
                    onClick={() => listen(s.source)}
                    aria-label="Воспроизвести"
                  >
                    {playing === sourceId(s.source) ? <Square size={13} /> : <Play size={13} />}
                  </button>
                  <label className="gen-check gen-grow">
                    <input
                      type="radio"
                      name="pinned"
                      disabled={!owner}
                      checked={p.pinned === i}
                      onChange={() => update({ pinned: i })}
                    />
                    <span>
                      {s.label} · {(s.ms / 1000).toFixed(1)} с{' '}
                      {!dirty && p.loo[i] != null ? p.loo[i] + '%' : ''}{' '}
                      {!dirty && i === p.chosen ? ' · выбран' : ''}
                    </span>
                  </label>
                  {owner && (
                    <button className="btn icon" aria-label="Убрать образец" onClick={() => remove(i)}>
                      <X size={14} />
                    </button>
                  )}
                </div>
              ))}
            </div>
            {!dirty && p.calibration && (
              <small>
                Сходство внутри профиля · {p.calibration.median}% ({p.calibration.low}–
                {p.calibration.high}%). {p.calibration.warning}
                {p.nearest.length
                  ? ' Ближайшие · ' + p.nearest.map(([n, v]) => n + ' ' + v + '%').join(', ')
                  : ''}
              </small>
            )}
            {owner && (
              <button
                className="btn"
                disabled={!dirty || p.samples.length < 2 || !p.name.trim()}
                onClick={() =>
                  run(async () => {
                    try {
                      await save()
                    } catch (e) {
                      setResult('')
                      throw e
                    }
                  })
                }
              >
                Сохранить профиль
              </button>
            )}
          </section>
          {owner && (
            <SamplePicker
              selected={p.samples}
              playing={playing}
              listen={listen}
              add={(sources) => run(() => add(sources))}
            />
          )}
        </div>
        {result && <small role="status">{result}</small>}
        <div className="gen-inline">
          <button className="btn primary" disabled={!p.id || dirty} onClick={() => apply()}>
            Выбрать профиль
          </button>
          <button className="btn" disabled={!p.id || dirty || !take} onClick={() => run(compare)}>
            Сравнить с дублем
          </button>
          {owner && (
            <button className="btn" disabled={!p.id || dirty} onClick={() => apply(true)}>
              Для серии
            </button>
          )}
        </div>
      </fieldset>
    </Modal>
  )
}
