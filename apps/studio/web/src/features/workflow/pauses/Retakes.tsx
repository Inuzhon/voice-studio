import { useState, useCallback, useMemo, useEffect, useRef, type ReactNode } from 'react'
import { Mic, Plus, RefreshCw } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api, isLocal } from '@/shared/api'
import { useTask } from '../shared/useTask'
import { useQuery } from '../shared/useQuery'
import type { PauseReport, PauseRow } from './report'

type Retake = Omit<PauseRow, 'pauses' | 'durationMs' | 'lossMs' | 'retake'> &
  Omit<NonNullable<PauseRow['retake']>, 'key'>
type Report = {
  run: string
  base: string
  rows: Retake[]
  prepared?: string | null
  spent?: number | null
  limit?: number
  near?: boolean
  frozen?: string | null
  blocked?: boolean
  counts?: { story: number; other: number }
  sourceBase?: string
  newSelection?: boolean
}

const scopes: Record<string, string> = {
  story: 'Сюжетные реплики',
  near: 'Соседние реплики',
  other: 'Каталог и полиция',
  all: 'Вся подборка',
}
const models: Record<string, string> = { qwen: 'Qwen 0.6B · CPU', eleven: 'ElevenLabs' }
const validKey = (key: string) => /^[a-z0-9_-]{1,48}$/.test(key)
const credits = (value: number) => value.toLocaleString('ru-RU')

function RunForm({
  report,
  name,
  base,
  onStart,
  working,
}: {
  report: Report
  name: string
  base: string
  onStart: (key: string) => void
  working: boolean
}) {
  const [scope, setScope] = useState(report.counts?.story === 0 ? 'other' : 'story')
  const [provider, setProvider] = useState('')
  const [cap, setCap] = useState('')
  const { busy, run } = useTask()
  const paid = provider === 'eleven'
  const { spent, limit = 0, prepared, counts } = report
  const quantity = (id: string) => {
    if (!counts) return undefined
    if (id === 'all') return counts.story + counts.other
    if (id === 'story' || id === 'other') return counts[id]
    return 0
  }
  const total = paid ? Number(cap) : 0
  const valid =
    !!provider &&
    quantity(scope) !== 0 &&
    (!paid || (spent != null && Number.isSafeInteger(total) && total > spent && total <= limit))
  const disabled = working || busy
  const submit = () =>
    run(async () => {
      if (!valid || disabled || !base || !prepared) return
      const details = paid
        ? 'В ElevenLabs будут отправлены тексты реплик. Общий лимит для подборки ' +
          credits(total) +
          ' кредитов, включая уже потраченные ' +
          credits(spent!) +
          '. Дополнительно до ' +
          credits(total - spent!) +
          ' кредитов.'
        : 'Локальная запись на процессоре, без облачных списаний.'
      if (
        !confirm(
          [
            name + ' · ' + scopes[scope] + ' · ' + models[provider],
            ...(counts
              ? [
                  'Из отчёта ' +
                    base +
                    ' отобрано реплик с русским текстом и ролью — ' +
                    quantity(scope) +
                    '.',
                ]
              : []),
            ...(report.frozen ? ['Используется сохранённая версия пакета из подборки.'] : []),
            details,
            'Перезаписать и выбрать лучшие варианты? Пакет в игре останется прежним.',
          ].join('\n\n'),
        )
      )
        return
      const state = useStudio.getState()
      const job = await api<string>('retakeRun', {
        key: name,
        base,
        prepared,
        scope,
        provider,
        cap: total,
        confirm: true,
      })
      onStart(job)
      setCap('')
      await state.poll()
    })
  return (
    <div className="wf-card">
      <div className="retake-parameters">
        <label className="wf-field">
          Объём перезаписи
          <select value={scope} disabled={disabled} onChange={(e) => setScope(e.target.value)}>
            {Object.entries(scopes).map(([id, title]) => (
              <option
                key={id}
                value={id}
                disabled={(id === 'near' && !report.near) || quantity(id) === 0}
              >
                {title}
                {counts && id !== 'near' ? ' · ' + quantity(id) : ''}
              </option>
            ))}
          </select>
        </label>
        <label className="wf-field">
          Провайдер
          <select
            value={provider}
            disabled={disabled}
            onChange={(e) => {
              setProvider(e.target.value)
              setCap('')
            }}
          >
            <option value="">Выбери модель</option>
            {Object.entries(models).map(([id, title]) => (
              <option key={id} value={id}>
                {title}
              </option>
            ))}
          </select>
        </label>
        {paid && (
          <label className="wf-field">
            Общий лимит кредитов
            <input
              type="number"
              step={1}
              min={(spent ?? 0) + 1}
              max={limit}
              value={cap}
              disabled={disabled || spent == null || spent >= limit}
              placeholder={'До ' + credits(limit)}
              onChange={(e) => setCap(e.target.value)}
            />
          </label>
        )}
        <button className="btn primary" disabled={!valid || disabled} onClick={submit}>
          <Mic size={15} /> Перезаписать и выбрать
        </button>
      </div>
      {paid &&
        (spent == null ? (
          <p role="alert">
            Расход не подтверждён. Проверь квитанции ElevenLabs. Локальная запись доступна.
          </p>
        ) : (
          <p className="warn">
            Уже списано {credits(spent)} кредитов.{' '}
            {spent >= limit
              ? 'Лимит подборки исчерпан.'
              : valid
                ? 'Дополнительно можно потратить до ' + credits(total - spent) + '.'
                : 'Укажи общий лимит от ' + credits(spent + 1) + ' до ' + credits(limit) + '.'}
          </p>
        ))}
      <small>
        Два раунда записи. Во втором участвуют только реплики, которые не прошли проверку в первом.
        Фильтры внизу меняют только список результатов. Подключённый пакет останется без изменений.
      </small>
    </div>
  )
}

export function Retakes({
  pauses,
  render,
}: {
  pauses: PauseReport
  render: (data: PauseReport) => ReactNode
}) {
  const [name, setName] = useState('retake-01')
  const [draft, setDraft] = useState(name)
  const [submitted, setSubmitted] = useState('')
  const [failure, setFailure] = useState('')
  const owner = useStudio((s) => isLocal && s.info?.team.me.role === 'owner')
  const setDialog = useStudio((s) => s.setDialog)
  const job = useStudio((s) =>
    s.jobs.find(
      (j) =>
        j.key === submitted ||
        (j.title.startsWith('Перезапись · ') && ['waiting', 'running'].includes(j.state)),
    ),
  )
  const { data, error, reload } = useQuery(
    useCallback(() => api<Report>('retakes', { key: name }), [name]),
  )
  const changed = name !== draft
  const working = !!submitted || !!job
  const active = useRef(false)
  useEffect(() => {
    if (job?.state === 'waiting' || job?.state === 'running') {
      active.current = true
      setFailure('')
    } else if (active.current || (job && job.key === submitted)) {
      active.current = false
      setSubmitted('')
      if (job?.state === 'failed') setFailure(job.message || 'Запись завершилась с ошибкой')
      reload()
    }
  }, [job, reload, submitted])
  const source = data?.sourceBase || data?.base
  const stale =
    !!data?.blocked ||
    (!data?.frozen && (pauses.stale || !pauses.run || !!(source && source !== pauses.run)))
  const output = useMemo<PauseReport | undefined>(() => {
    if (!data?.rows.length) return
    const originals = new Map(pauses.rows.map((r) => [r.id, r]))
    const rows = data.rows.map((r) => {
      const before = data.base === pauses.run ? originals.get(r.id) : undefined
      return {
        ...r,
        text: r.text || r.originalText,
        kind: r.neighbour ? 'near' : r.kind,
        pauses: before?.pauses ?? [],
        lossMs: before?.lossMs ?? 0,
        durationMs: before?.durationMs ?? 0,
        retake: { ...r, key: name },
      }
    })
    return { version: 1, run: data.run, revision: '', scanned: rows.length, stale, rows }
  }, [data, pauses, name, stale])
  return (
    <div className="wf-list">
      <div className="wf-between">
        <form
          className="wf-actions retake-selection"
          onSubmit={(e) => {
            e.preventDefault()
            if (!validKey(draft)) return
            if (changed) setName(draft)
            else reload()
          }}
        >
          <label htmlFor="retake-key">Подборка</label>
          <input
            className="mono"
            id="retake-key"
            maxLength={48}
            autoComplete="off"
            spellCheck={false}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
          />
          <button type="submit" className="btn" disabled={!validKey(draft)}>
            <RefreshCw size={14} />
            {changed ? 'Открыть' : 'Обновить'}
          </button>
          {owner && !!pauses.run && !pauses.stale && (
            <button
              type="button"
              className="btn"
              disabled={working}
              onClick={() => {
                const next = 'retake-' + Date.now().toString(36)
                setDraft(next)
                setName(next)
              }}
            >
              <Plus size={14} /> Новая подборка
            </button>
          )}
        </form>
        {output && !changed && (
          <span>
            Всего {output.rows.length} ·{' '}
            <b className="good">Готово {output.rows.filter((r) => r.status === 'ready').length}</b>
          </span>
        )}
      </div>
      {!validKey(draft) && (
        <small>
          Имя от 1 до 48 знаков. Подойдут строчные латинские буквы, цифры, дефис и подчёркивание.
        </small>
      )}
      {working && (
        <div className="wf-between">
          <span role="status">{job?.message || 'Перезапись в очереди'}</span>
          <button className="btn" onClick={() => setDialog('jobs')}>
            Открыть очередь
          </button>
        </div>
      )}
      {failure && <p role="alert">{failure}</p>}
      {!changed && error && <p role="alert">{error}</p>}
      {!changed && !data && !error && <p role="status">Загружаем подборку…</p>}
      {!changed && data && (
        <>
          {data.frozen && (
            <p className="warn">
              Перезапись использует сохранённый пакет подборки. Поздние изменения в игре в него не
              попадут.
            </p>
          )}
          {stale && (
            <p className="warn">
              {data.blocked
                ? 'Не удалось сверить подборку с исходным пакетом.'
                : 'Подборка и отчёт по паузам должны относиться к текущему пакету.'}{' '}
              {!pauses.run || pauses.stale
                ? 'Сначала обнови проверку пауз.'
                : 'Для текущего отчёта открой новую подборку.'}
            </p>
          )}
          {owner && !stale && data.counts && (
            <p>
              {data.newSelection && <strong>Новая подборка появится после подтверждения. </strong>}
              Из отчёта по паузам возьмём только реплики, которым нужна правка и для которых есть
              русский текст и роль. Многоголосые сцены пропустим.
            </p>
          )}
          {owner &&
            !stale &&
            (data.prepared ? (
              <RunForm
                key={name + data.prepared}
                report={data}
                name={name}
                base={data.frozen || pauses.run}
                working={working}
                onStart={(id) => {
                  setSubmitted(id)
                  setFailure('')
                }}
              />
            ) : (
              <p>Для перезаписи нет подходящих реплик.</p>
            ))}
          {output ? (
            render(output)
          ) : (
            <p className="muted">Проверенных дублей в этой подборке пока нет.</p>
          )}
        </>
      )}
    </div>
  )
}
