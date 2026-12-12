import { useCallback, useEffect, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { notice, report, useStudio } from '@/app/store'
import { api } from '@/shared/api'
import type { ListItem, Roster, Speaker } from '@/shared/types'
import { clean, defaults } from '@/features/catalog/query'
import { useSample } from '@/features/generation/hooks'
import { useQuery } from './shared/useQuery'
import { goToLine, useTask } from './shared/useTask'

type Role = { lead: boolean; slug: string; eleven: boolean; missions: Record<string, [number, number]> }
type Catalog = {
  voices: Roster
  speaker: Speaker | null
  reference: boolean
  analyzed: number
  cast: Record<string, Role>
}
const tier = (role?: Role) => (role?.lead ? 'Главные' : role?.slug ? 'Сюжетные' : 'Остальные')
const describe = (s?: Speaker | null) => {
  if (!s) return 'Голос ещё не определён'
  if (s.source === 'assigned') return 'Назначено вручную · ' + s.name
  if (s.source === 'profile') return 'Из профиля · ' + s.name
  if (s.source === 'uncertain')
    return (s.active_ms ?? 0) < 1000 ? 'Меньше секунды речи' : 'Нет уверенного совпадения'
  return (
    '≈ ' +
    s.name +
    ' · сходство ' +
    s.percent +
    '%' +
    (s.margin == null ? '' : ' · отрыв ' + s.margin + ' п. п.')
  )
}

export function Gallery() {
  const row = useStudio((s) => s.row)
  const id = row?.id || ''
  const actor = useStudio((s) => s.draft.actor.trim())
  const edit = useStudio((s) => s.info?.team.me.role !== 'reviewer' && !s.entry?.conflict)
  const rows = useStudio((s) => s.rows)
  const groups = useStudio((s) => s.info?.story.groups)
  const [mission, setMission] = useState('')
  const [job, setJob] = useState('')
  const task = useStudio((s) => s.jobs.find((j) => j.key === job))
  const [name, pick] = useState('')
  const [input, type] = useState('')
  const [kind, filter] = useState('')
  const [offset, move] = useState(0)
  const [revision, refresh] = useState(0)
  const { busy, run } = useTask()
  const { play, playing, stop } = useSample()
  const phase = task?.state
  const pending = !!job && (!phase || phase === 'waiting' || phase === 'running')
  useEffect(() => {
    // A cached result can finish before the first queue poll observes a running job.
    if (phase !== 'done' && phase !== 'cancelled') return
    const state = useStudio.getState()
    if (!state.loading) void state.search({}, state.offset).catch(report)
  }, [phase, job])
  const snapshot = useQuery(
    useCallback(async () => {
      await useStudio.getState().save()
      return api<Catalog>('gallery', { id })
    }, [id, revision, phase]),
  )
  const data = snapshot.data
  const names = Object.keys(data?.voices ?? {})
  const chosen = name || data?.speaker?.name || actor || names[0] || ''
  const stats = data?.voices[chosen]
  const role = data?.cast?.[chosen]
  const missions = groups?.filter((g) => role?.missions[g.group]) ?? []
  const lines = useQuery(
    useCallback(
      () =>
        chosen
          ? api<{ rows: ListItem[]; count: number }>('list', {
              ...defaults,
              filter: 'all',
              hidden: true,
              voice: chosen,
              group: mission,
              voiceKind: kind,
              offset,
            })
          : Promise.resolve({ rows: [], count: 0 }),
      [chosen, kind, offset, revision, phase, mission],
    ),
  )
  const select = (value: string) => {
    stop()
    pick(value)
    setMission('')
    move(0)
    filter('')
    type('')
  }
  const update = async () => {
    await useStudio.getState().refresh()
    refresh((n) => n + 1)
  }
  const assign = (value: string) =>
    run(async () => {
      const state = useStudio.getState()
      if (!edit || !id || state.row?.id !== id) return
      if (
        actor &&
        value !== actor &&
        !window.confirm('Изменить назначение «' + actor + '»? Прежняя отметка эталона будет снята.')
      )
        return
      state.patchDraft({ actor: value })
      await state.save()
      if (useStudio.getState().entry?.conflict) throw Error('Сначала разреши конфликт правок')
      select(value)
      await update()
      notice(value ? 'Назначено · ' + value : 'Назначение снято')
    })
  const mark = () =>
    run(async () => {
      const state = useStudio.getState()
      await state.save()
      const current = useStudio.getState()
      if (!current.entry || current.row?.id !== id || current.entry.conflict) return
      await api('voiceReference', { id, base: current.entry.revision, enabled: !data?.reference })
      await update()
    })
  const scan = (ids: string[]) =>
    run(async () => {
      setJob(await api<string>('identify', { ids }))
      notice('Проверка голосов добавлена в очередь')
    })
  const listen = (line: string) => (
    <button
      className="btn"
      aria-label={'Слушать оригинал ' + line}
      onClick={() => play(line, () => api<Blob>('audio', { id: line, take: '' }))}
    >
      {playing === line ? <Square size={14} /> : <Play size={14} />}
    </button>
  )
  const available = rows.filter(
    ({ row: r }) => r.status === 'single' && r.samples >= 12000 && r.samples <= 1440000,
  )
  const single = row?.status === 'single'
  return (
    <div className="wf-list">
      {snapshot.error && <p role="alert">{snapshot.error}</p>}
      <div className="wf-grid">
        <section className="wf-card">
          <div className="wf-between">
            <strong>Текущий оригинал</strong>
            {single && listen(id)}
          </div>
          {row && <p>{clean(row.ru || row.en) || row.label}</p>}
          <strong className={data?.speaker?.source === 'guess' ? 'warn' : 'good'}>
            {describe(data?.speaker)}
          </strong>
          {data?.speaker?.reference && (
            <small>◆ Эталон голоса{!data.reference ? ' из профиля' : ''}</small>
          )}
          {edit && (
            <>
              <label className="wf-field">
                Персонаж для этой дорожки
                <input
                  placeholder="Новое имя или выбор справа"
                  value={input}
                  onChange={(e) => type(e.target.value)}
                  maxLength={100}
                />
              </label>
              <div className="wf-actions">
                <button
                  className="btn primary"
                  disabled={
                    !id ||
                    busy ||
                    !data ||
                    !(input.trim() || chosen) ||
                    actor === (input.trim() || chosen)
                  }
                  onClick={() => assign(input.trim() || chosen)}
                >
                  Назначить · {input.trim() || chosen || 'персонаж'}
                </button>
                {actor && (
                  <button className="btn" disabled={busy} onClick={() => assign('')}>
                    Снять назначение
                  </button>
                )}
              </div>
              {actor && (
                <button
                  className="btn"
                  disabled={busy || !data || !single || (!data.reference && !!data.speaker?.reference)}
                  onClick={mark}
                >
                  {data?.reference ? 'Убрать из эталонов' : 'Сделать эталоном · ' + actor}
                </button>
              )}
            </>
          )}
          <small>
            Для эталона нужна чистая речь одного персонажа без музыки и чужих голосов. Назначение само
            по себе не меняет слепок.
          </small>
        </section>
        <section className="wf-card">
          <strong>Распознавание · WeSpeaker</strong>
          <small>
            Локально проверено оригиналов · {data?.analyzed ?? 0}. Знак ≈ означает предположение.
            Сходство с голосом не является вероятностью.
          </small>
          {edit && (
            <div className="wf-actions">
              <button className="btn" disabled={!single || busy || pending} onClick={() => scan([id])}>
                Определить голос
              </button>
              <button
                className="btn"
                disabled={!available.length || busy || pending}
                onClick={() => scan(available.map((x) => x.row.id))}
              >
                Проверить страницу · {available.length}
              </button>
            </div>
          )}
          {task && <small role="status">{task.message || task.title}</small>}
          <label className="wf-field">
            Голоса в галерее · {names.length}
            <select value={chosen} onChange={(e) => select(e.target.value)}>
              {!stats && <option value={chosen}>{chosen || 'Назначь первого персонажа'}</option>}
              {['Главные', 'Сюжетные', 'Остальные'].map((title) => {
                const list = names.filter((n) => tier(data?.cast?.[n]) === title)
                return list.length ? (
                  <optgroup key={title} label={title}>
                    {list.map((n) => (
                      <option key={n}>{n}</option>
                    ))}
                  </optgroup>
                ) : null
              })}
            </select>
          </label>
          {stats && (
            <small>
              Вручную · {stats.assigned}　Эталоны · {stats.examples}　Вероятные · {stats.guessed}
            </small>
          )}
          {role?.slug && (
            <small>
              {role.lead ? 'Главная роль' : 'Сюжетная роль'} · {role.slug} ·{' '}
              {role.eleven ? 'Есть квитанция ElevenLabs' : 'Локальный профиль'}
            </small>
          )}
          {(missions.length > 0 || mission) && (
            <label className="wf-field">
              Миссии персонажа · {missions.length}
              <select
                value={mission}
                onChange={(e) => {
                  setMission(e.target.value)
                  move(0)
                  filter('')
                }}
              >
                <option value="">Все фразы, включая внесюжетные</option>
                {missions.map((g) => {
                  const [known, guessed] = role!.missions[g.group]
                  return (
                    <option key={g.group} value={g.group}>
                      {g.inferred ? '≈ ' : ''}Гл. {g.chapter} · №{g.number} · {g.group} · {known}{' '}
                      привязано{guessed ? ' / ≈ ' + guessed : ''}
                    </option>
                  )
                })}
              </select>
            </label>
          )}
          <div className="wf-actions">
            {Object.entries({
              '': 'Все фразы',
              reference: 'Эталоны',
              assigned: 'Назначенные',
              guess: 'Вероятные',
            }).map(([k, title]) => (
              <button
                className="btn"
                key={k}
                aria-pressed={kind === k}
                onClick={() => {
                  filter(k)
                  move(0)
                }}
              >
                {title}
              </button>
            ))}
          </div>
        </section>
      </div>
      {lines.error && <p role="alert">{lines.error}</p>}
      {chosen && (
        <div className="wf-between">
          <strong>
            {chosen} · Всего фраз {lines.data?.count ?? '…'}
          </strong>
          <div className="wf-actions">
            {offset > 0 && (
              <button className="btn" onClick={() => move(offset - 70)}>
                Назад
              </button>
            )}
            {(lines.data?.count ?? 0) > offset + 70 && (
              <button className="btn" onClick={() => move(offset + 70)}>
                Дальше
              </button>
            )}
            <button
              className="btn"
              onClick={() =>
                run(async () => {
                  const state = useStudio.getState()
                  await state.search(
                    { ...defaults, voice: chosen, voiceKind: kind, group: mission },
                    0,
                    '',
                    'first',
                  )
                  state.setDialog(null)
                })
              }
            >
              В каталог
            </button>
          </div>
        </div>
      )}
      <div className="wf-misses">
        {lines.data?.rows.map(({ row: r, speaker, hidden }) => (
          <div className="wf-between" key={r.id}>
            {r.status === 'single' && listen(r.id)}
            <button
              className="wf-card"
              style={{ flex: 1 }}
              disabled={busy}
              onClick={() => run(() => goToLine(r.id))}
            >
              <small>
                {speaker?.reference ? '◆ ' : ''}
                {describe(speaker)} · {r.label || r.wave}
                {r.story &&
                  ' · ' +
                    (r.story.inferred ? '≈ ' : '') +
                    'Гл. ' +
                    r.story.chapter +
                    ' · №' +
                    r.story.number}
                {hidden ? ' · Скрыта' : ''}
              </small>
              {clean(r.ru || r.en) || 'Без текста'}
            </button>
          </div>
        ))}
      </div>
    </div>
  )
}
