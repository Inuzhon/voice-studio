import { useState } from 'react'
import { useStudio } from '@/app/store'
import { api } from '@/shared/api'
import type { Change } from '@/shared/types'
import { changedFields, labels } from './diffs'
import { timestamp, useTask } from '../shared/useTask'

export interface Item {
  event: Change
  pending: boolean
  line: string
  wave: string | null
}
interface Props {
  item: Item
  reload: () => void
  openLine: (id: string) => Promise<void>
}

export function FeedItem({ item, reload, openLine }: Props) {
  const { event, pending, line, wave } = item
  const entry = useStudio((s) => s.entry)
  const current = useStudio((s) => s.row?.id === line)
  const canEdit = useStudio((s) => s.info?.team.me.role !== 'reviewer')
  const { run, busy } = useTask()
  const pendingHere = pending && canEdit && current && entry != null
  const fields = changedFields(event, pendingHere ? entry.draft : undefined)
  const conflict = pendingHere && event.kind === 'conflict'
  const [checked, setChecked] = useState<Record<string, boolean>>({})
  const selected = fields.filter((f) => checked[f.key] ?? f.unchanged).map((f) => f.key)
  const verdict = (kind: 'accept' | 'reject') =>
    run(async () => {
      if (!pendingHere) return
      await api('review', { id: line, kind, base: entry.revision, target: event.id, fields: selected })
      reload()
      await useStudio.getState().refresh()
    })
  const index =
    current && event.target
      ? (entry?.takes.findIndex((t) => t.id === event.target || t.series === event.target) ?? -1)
      : -1
  const preview = entry?.takes[index]
  return (
    <article className="wf-card">
      <div className="wf-between">
        <strong>{event.author.name}</strong>
        <small>{timestamp(event.time)}</small>
      </div>
      <div className="wf-between">
        <span className={pending ? 'warn' : 'muted'}>
          {labels[event.kind] ?? event.kind}
          {pending ? ' · на рассмотрении' : ''}
        </span>
        <button className="btn mono" disabled={busy} onClick={() => run(() => openLine(line))}>
          {wave || line}
        </button>
      </div>
      {event.note && <p>{event.note}</p>}
      {preview && (
        <button
          className="btn"
          onClick={() => {
            const studio = useStudio.getState()
            studio.setTake(preview.id)
            studio.setDialog(null)
          }}
        >
          К дублю {index + 1}
        </button>
      )}
      {event.kind === 'choose' && !event.target && <small>Выбор для пакета снят</small>}
      {fields.map((f) => (
        <div className="wf-diff" key={f.key}>
          <label className="wf-check">
            {conflict && (
              <input
                type="checkbox"
                checked={selected.includes(f.key)}
                onChange={(e) => setChecked({ ...checked, [f.key]: e.target.checked })}
                disabled={busy}
              />
            )}
            {f.label}
          </label>
          <del>{f.previous}</del>
          <ins>{f.next}</ins>
        </div>
      ))}
      {pendingHere && (
        <div className="wf-actions">
          <button
            className="btn primary"
            disabled={busy || (conflict && !selected.length)}
            onClick={() => verdict('accept')}
          >
            {conflict ? 'Применить отмеченное' : 'Принять текст'}
          </button>
          <button className="btn" disabled={busy} onClick={() => verdict('reject')}>
            Отклонить
          </button>
        </div>
      )}
    </article>
  )
}
