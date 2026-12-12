import { useRef, useState } from 'react'
import { AudioLines, Check, Download, Gamepad2, RotateCcw, Trash2, Upload } from 'lucide-react'
import { useStudio } from '@/app/store'
import { Modal } from '@/shared/ui'
import { created, similarity, TakeDetails } from './TakeDetails'
import { useTakeActions } from './useTakeActions'
import './takes.css'

export function Takes() {
  const role = useStudio((s) => s.info?.team.me.role)
  const recognition = useStudio((s) => s.info?.recognition)
  const entry = useStudio((s) => s.entry)
  const row = useStudio((s) => s.row)
  const take = useStudio((s) => s.take)
  const setTake = useStudio((s) => s.setTake)
  const actions = useTakeActions()
  const file = useRef<HTMLInputElement>(null)
  const [trash, setTrash] = useState(false)
  const owner = role === 'owner',
    edit = owner || role === 'editor'
  if (!entry || !row) return null
  const approved = take && entry.selected === take.id
  const allowed = edit && row.status === 'single' && !actions.busy
  const recycled = entry.trash ?? []
  return (
    <section
      className="audio-takes"
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => {
        e.preventDefault()
        const media = e.dataTransfer.files[0]
        if (allowed && media) void actions.upload(media)
      }}
    >
      <header className="audio-take-head">
        <h2>Дубли</h2>
        <span className="pill">{entry.takes.length}</span>
        <div className="audio-spacer" />
        {owner && (
          <button
            className="audio-icon"
            disabled={!recycled.length}
            title={'Корзина · ' + recycled.length}
            aria-label="Открыть корзину"
            onClick={() => setTrash(true)}
          >
            <RotateCcw size={15} />
          </button>
        )}
        {edit && (
          <button className="btn" disabled={!allowed} onClick={() => file.current?.click()}>
            <Upload size={14} />
            Импорт WAV
          </button>
        )}
        <input
          ref={file}
          type="file"
          accept=".wav,audio/wav"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0]
            if (f) void actions.upload(f)
            e.target.value = ''
          }}
        />
      </header>
      {!entry.takes.length ? (
        <div className="audio-empty">
          <AudioLines size={22} strokeWidth={1.6} />
          <div>
            <b>Дублей пока нет</b>
            <div>
              {allowed
                ? 'Перетащи WAV сюда или создай запись в панели синтеза.'
                : 'У этой реплики пока нет вариантов записи.'}
            </div>
          </div>
        </div>
      ) : (
        <>
          <div className="audio-versions">
            <div className="audio-version-list">
              {entry.takes
                .map((t, i) => (
                  <button
                    key={t.id}
                    aria-pressed={t.id === take?.id}
                    onClick={() => setTake(t.id)}
                    title={t.source}
                  >
                    <span className="mono">{String(i + 1).padStart(2, '0')}</span>
                    <span>
                      {t.source}
                      <small>{created(t.created)}</small>
                    </span>
                    {t.similarity && <span className="mono">{similarity(t.similarity.cosine)}</span>}
                    {entry.published === t.id && (
                      <Gamepad2 className="good" size={15} aria-label="В игре" />
                    )}
                    {entry.selected === t.id && (
                      <Check className="good" size={14} aria-label="В пакете" />
                    )}
                  </button>
                ))
                .reverse()}
            </div>
            {take && <TakeDetails key={take.id} entry={entry} take={take} />}
          </div>
          {take && (
            <div className="audio-actions">
              {owner && (
                <button className="btn primary" disabled={actions.busy} onClick={actions.choose}>
                  <Check size={14} />
                  {approved ? 'Убрать из пакета' : 'Принять в пакет'}
                </button>
              )}
              {recognition && edit && !take.transcript && (
                <button className="btn" disabled={actions.busy} onClick={actions.recognize}>
                  GigaAM
                </button>
              )}
              <div className="audio-spacer" />
              <button
                className="audio-icon"
                disabled={actions.busy}
                title="Скачать исходный WAV дубля"
                aria-label="Скачать исходный WAV дубля"
                onClick={actions.raw}
              >
                <Download size={15} />
              </button>
              {owner && (
                <button
                  className="audio-icon destructive"
                  disabled={Boolean(approved) || actions.busy}
                  title={approved ? 'Сначала убери из пакета' : 'Переместить в корзину'}
                  aria-label="Удалить дубль"
                  onClick={() => actions.move(take.id, false)}
                >
                  <Trash2 size={15} />
                </button>
              )}
            </div>
          )}
        </>
      )}
      {trash && owner && (
        <Modal title="Корзина реплики" onClose={() => setTrash(false)}>
          {recycled.map((t) => (
            <div key={t.id} className="audio-deleted">
              <b>
                {t.source} · {created(t.created)}
              </b>
              <p>{t.text}</p>
              <button
                className="btn"
                disabled={actions.busy}
                onClick={async () => {
                  await actions.move(t.id, true)
                  if (useStudio.getState().entry?.takes.some((x) => x.id === t.id)) setTrash(false)
                }}
              >
                Восстановить
              </button>
            </div>
          ))}
        </Modal>
      )}
    </section>
  )
}
