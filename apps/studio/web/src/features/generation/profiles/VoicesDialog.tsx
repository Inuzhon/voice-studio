import { useState } from 'react'
import { Play, Square } from 'lucide-react'
import { useStudio } from '@/app/store'
import { Modal } from '@/shared/ui'
import { api } from '@/shared/api'
import { useGeneration } from '../store'
import { useSample, useTask } from '../hooks'
import type { Voice } from '../catalog'

export function VoicesDialog({ close }: { close: () => void }) {
  const row = useStudio((s) => s.row)
  const take = useStudio((s) => s.take)
  const owner = useStudio((s) => s.info?.team.me.role === 'owner')
  const [name, setName] = useState(useStudio((s) => s.draft.actor))
  const { samples, setReference, fetchLibrary } = useGeneration()
  const { playing, play } = useSample()
  const { busy, run } = useTask()
  const choose = (id: string) => {
    setReference(id)
    close()
  }
  async function save(takeId: string) {
    const sample = await api<Voice>('voice', { id: row?.id, take: takeId, name: name.trim() })
    await fetchLibrary()
    choose(sample.id)
  }
  return (
    <Modal
      title="Библиотека голосов"
      onClose={() => {
        if (!busy) close()
      }}
    >
      <div className="gen gen-stack">
        <small>
          Выбери чистый образец длительностью 1–30 секунд. Используй записи, на которые у тебя есть
          разрешение.
        </small>
        <div className="gen-list">
          {samples.map((v) => (
            <div className="gen-line" key={v.id}>
              <button
                className="btn icon"
                disabled={busy}
                aria-label={'Слушать ' + v.name}
                onClick={() =>
                  play(v.id, () => api<Blob>('audio', { id: row?.id ?? '', voice: v.id, take: '' }))
                }
              >
                {playing === v.id ? <Square size={13} /> : <Play size={13} />}
              </button>
              <span className="gen-grow">
                {v.name}
                <small>{v.wave}</small>
              </span>
              <button className="btn" disabled={busy} onClick={() => choose(v.id)}>
                Выбрать
              </button>
            </div>
          ))}
          {!samples.length && <small>Пока нет сохранённых голосов.</small>}
        </div>
        {owner && (
          <section className="gen-card">
            <label>
              Имя образца
              <input maxLength={72} value={name} onChange={(e) => setName(e.target.value)} />
            </label>
            <div className="gen-grid">
              <button
                disabled={busy || !name.trim() || row?.status !== 'single'}
                className="btn"
                onClick={() => run(() => save(''))}
              >
                Из оригинала
              </button>
              <button
                disabled={busy || !name.trim() || !take}
                className="btn"
                onClick={() => take && run(() => save(take.id))}
              >
                Из дубля
              </button>
            </div>
            <small>Свой WAV сначала импортируй как дубль.</small>
          </section>
        )}
      </div>
    </Modal>
  )
}
