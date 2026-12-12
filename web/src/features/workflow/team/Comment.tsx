import { useState } from 'react'
import { Send } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api } from '@/shared/api'
import { useTask } from '../shared/useTask'

export function Comment({ id, reload }: { id: string; reload: () => void }) {
  const entry = useStudio((s) => s.entry)
  const take = useStudio((s) => s.take)
  const [kind, setKind] = useState('comment')
  const [text, setText] = useState<string>()
  const [note, setNote] = useState('')
  const { busy, run } = useTask()
  if (!entry) return null
  const proposed = text ?? entry.draft.text
  const suggestion = kind === 'suggest'
  const takeIndex = entry.takes.findIndex((t) => t.id === take?.id)
  const valid = suggestion
    ? proposed.trim() && proposed.trim() !== entry.draft.text
    : note.trim() && (kind !== 'take' || takeIndex >= 0)
  const submit = () =>
    run(async () => {
      if (!valid) return
      await api('review', {
        id,
        kind: suggestion ? 'suggest' : 'comment',
        note: note.trim(),
        target: kind === 'take' ? take?.id : '',
        text: suggestion ? proposed.trim() : '',
      })
      setText(undefined)
      setNote('')
      reload()
      await useStudio.getState().refresh()
    })
  return (
    <form
      className="wf-card"
      onSubmit={(e) => {
        e.preventDefault()
        void submit()
      }}
    >
      <p>{entry.draft.text}</p>
      <select
        aria-label="Тип сообщения"
        value={kind}
        disabled={busy}
        onChange={(e) => setKind(e.target.value)}
      >
        <option value="comment">Комментарий к реплике</option>
        {takeIndex >= 0 && <option value="take">Комментарий к дублю {takeIndex + 1}</option>}
        <option value="suggest">Предложить свой текст</option>
      </select>
      {suggestion && (
        <textarea
          value={proposed}
          aria-label="Предлагаемый текст"
          rows={3}
          disabled={busy}
          onChange={(e) => setText(e.target.value)}
          maxLength={1500}
        />
      )}
      <textarea
        rows={2}
        maxLength={1800}
        placeholder={suggestion ? 'Пояснение к предложению (необязательно)' : 'Что стоит изменить?'}
        aria-label="Комментарий"
        value={note}
        onChange={(e) => setNote(e.target.value)}
        disabled={busy}
      />
      <button className="btn primary" disabled={!valid || busy}>
        <Send size={14} />
        {suggestion ? 'Предложить текст' : 'Оставить комментарий'}
      </button>
    </form>
  )
}
