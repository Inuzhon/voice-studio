import { useEffect, useMemo, useState } from 'react'
import { ListPlus, ScanText, Square, X } from 'lucide-react'
import { notice, useStudio } from '@/app/store'
import { api } from '@/shared/api'
import { useTask } from '../shared/useTask'
import type { MissLog } from './types'

type Action = 'recognize' | 'pick'
type Options = Record<Action, boolean>
const limit = 1000

// Keep IDs and available actions, not positions. Reranking, search and paging
// can all change the rows under an open selection.
export function useMissSelection(log?: MissLog) {
  const [marked, setMarked] = useState(new Map<string, Options>())
  const [jobKey, setJobKey] = useState('')
  const page = useMemo(() => {
    const resolved = new Set(log?.resolved)
    const options = new Map<string, Options>()
    for (const item of log?.items ?? []) {
      options.set(item.id, {
        recognize: item.recognition === 'available',
        pick: !resolved.has(item.id) && !item.inLive && !item.pickedBy,
      })
    }
    return options
  }, [log])
  useEffect(() => {
    setMarked((previous) => {
      if (!previous.size || !log) return previous
      const next = new Map(previous)
      for (const [id, options] of Object.entries(log.selection ?? {})) {
        if (!options) next.delete(id)
        else if (next.has(id)) next.set(id, options)
      }
      for (const [id, options] of page) if (next.has(id)) next.set(id, options)
      return next
    })
  }, [log, page])
  const eligible = Array.from(page.keys()).filter((id) => {
    const options = page.get(id)!
    return marked.has(id) || options.pick || options.recognize
  })
  const count = eligible.filter((id) => marked.has(id)).length
  function toggle(ids: string[], checked: boolean) {
    const next = new Map(marked)
    for (const id of ids) {
      if (checked && page.has(id)) next.set(id, page.get(id)!)
      else next.delete(id)
    }
    if (next.size > limit) return notice('Можно выбрать до 1 000 реплик за раз', true)
    setMarked(next)
  }
  const targets = (action: Action) =>
    Array.from(marked)
      .filter(([, options]) => options[action])
      .map(([id]) => id)
  async function submit(action: Action) {
    const ids = targets(action)
    if (!ids.length) return
    const speech = action === 'recognize'
    const result = await api<{ accepted: string[]; job?: string }>(
      speech ? 'originalSpeech' : 'missPick',
      speech ? { ids } : { ids, picked: true },
    )
    if (result.job) setJobKey(result.job)
    // Keep the checkmarks for the second action, including on other pages.
    setMarked((previous) => {
      const next = new Map(previous)
      for (const id of ids) {
        const options = next.get(id)
        if (options) next.set(id, { ...options, [action]: false })
      }
      return next
    })
    const added = result.accepted.length
    const skipped = ids.length - added
    notice(
      (speech ? 'В очереди GigaAM' : 'Добавлено в озвучку') +
        ' · ' +
        added +
        (skipped ? ' · пропущено ' + skipped : ''),
    )
  }
  return {
    jobKey,
    marked,
    eligible,
    count,
    toggle,
    submit,
    clear: () => setMarked(new Map()),
    speech: targets('recognize').length,
    picks: targets('pick').length,
  }
}

type Selection = ReturnType<typeof useMissSelection>

export function BatchProgress({ jobKey }: { jobKey: string }) {
  const job = useStudio((s) => s.jobs.find((j) => j.key === jobKey))
  const owner = useStudio((s) => s.info?.team.me.role === 'owner')
  const { busy, run } = useTask()
  if (!job || !['waiting', 'running'].includes(job.state)) return null
  const waiting = job.state === 'waiting'
  return (
    <div className="wf-between">
      <small role="status">{waiting ? job.title + ' · в очереди' : job.message || job.title}</small>
      {owner && (
        <button
          className="btn"
          disabled={busy || job.stop_requested}
          onClick={() =>
            run(async () => {
              await api('cancel', { job: jobKey })
              await useStudio.getState().poll()
            })
          }
        >
          <Square size={13} />
          {job.stop_requested ? 'Останавливаем…' : waiting ? 'Отменить' : 'Остановить после реплики'}
        </button>
      )}
    </div>
  )
}

export function PageCheck({ selection: s, disabled }: { selection: Selection; disabled: boolean }) {
  return (
    <label className="wf-check">
      <input
        type="checkbox"
        ref={(el) => {
          if (el) el.indeterminate = s.count > 0 && s.count < s.eligible.length
        }}
        checked={s.count > 0 && s.count === s.eligible.length}
        disabled={disabled || !s.eligible.length}
        onChange={(e) => s.toggle(s.eligible, e.target.checked)}
      />
      Выбрать страницу
    </label>
  )
}

export function BatchBar({
  selection: s,
  busy,
  ready,
  submit,
}: {
  selection: Selection
  busy: boolean
  ready: boolean
  submit: (action: Action) => void
}) {
  if (!s.marked.size) return null
  return (
    <section className="miss-batch wf-between" aria-label="Действия с выбранными репликами">
      <div className="wf-actions">
        <strong>Отмечено · {s.marked.size}</strong>
        <button
          className="icon"
          aria-label="Снять все отметки"
          title="Снять все отметки"
          disabled={busy}
          onClick={s.clear}
        >
          <X size={15} />
        </button>
      </div>
      <div className="wf-actions">
        <button
          className="btn"
          disabled={busy || !ready || !s.speech}
          title={
            !ready
              ? 'Установи GigaAM в разделе моделей'
              : 'Распознать оригиналы без текста через GigaAM'
          }
          onClick={() => submit('recognize')}
        >
          <ScanText size={15} /> Распознать · {s.speech}
        </button>
        <button
          className="btn primary"
          disabled={busy || !s.picks}
          title="Добавить в общую очередь без запуска генерации"
          onClick={() => submit('pick')}
        >
          <ListPlus size={16} /> В озвучку · {s.picks}
        </button>
      </div>
      {s.marked.size > s.count && <small>Вне этой страницы · {s.marked.size - s.count}</small>}
      {!ready && s.speech > 0 && <small>Для распознавания установи GigaAM в разделе моделей.</small>}
    </section>
  )
}
