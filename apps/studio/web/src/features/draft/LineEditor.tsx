import { useState } from 'react'
import {
  Star,
  Info,
  Layers,
  RotateCcw,
  MessageSquare,
  StickyNote,
  RefreshCw,
  Check,
  UserRound,
  Eye,
  EyeOff,
} from 'lucide-react'
import { report, useStudio } from '@/app/store'
import { clean, defaults } from '@/features/catalog/query'
import { Modal } from '@/shared/ui'
import './draft.css'

export function ClipTitle() {
  const row = useStudio((s) => s.row)
  const draft = useStudio((s) => s.draft)
  const patchDraft = useStudio((s) => s.patchDraft)
  const search = useStudio((s) => s.search)
  const info = useStudio((s) => s.info)
  const setDialog = useStudio((s) => s.setDialog)
  const entry = useStudio((s) => s.entry)
  const hide = useStudio((s) => s.hide)
  const [details, setDetails] = useState(false)
  if (!row) return null
  const s = row.story
  return (
    <div className="clip-title row">
      <div className="clip-id">
        <small>
          {s
            ? (s.inferred ? '≈ ' : '') +
              'Глава ' +
              s.chapter +
              '   /   ' +
              (s.group === 'INT_PROLO' ? 'Пролог' : s.group)
            : row.bank || 'Без привязки'}
        </small>
        <h1 title={row.label}>{s?.scene || row.label || row.wave}</h1>
      </div>
      <div className="row push clip-actions">
        <button
          className="icon"
          title="Избранное"
          aria-label="Избранное"
          aria-pressed={draft.star}
          disabled={info?.team.me.role === 'reviewer' || entry?.conflict}
          onClick={() => patchDraft({ star: !draft.star })}
        >
          <Star size={16} fill={draft.star ? 'currentColor' : 'none'} />
        </button>
        <button
          className="icon"
          aria-label="Реплики сцены"
          title="Показать реплики контейнера"
          onClick={() =>
            search({ ...defaults, query: row.selector, order: 'catalog' }, 0, row.id).catch(report)
          }
        >
          <Layers size={16} />
        </button>
        <button
          className="icon"
          aria-label={entry?.hidden ? 'Вернуть реплику в каталог' : 'Скрыть реплику из каталога'}
          title={entry?.hidden ? 'Вернуть реплику в каталог' : 'Скрыть реплику из каталога'}
          aria-pressed={!!entry?.hidden}
          disabled={info?.team.me.role === 'reviewer' || entry?.conflict}
          onClick={() => hide(!entry?.hidden).catch(report)}
        >
          {entry?.hidden ? <Eye size={16} /> : <EyeOff size={16} />}
        </button>
        <button
          className="icon"
          aria-label="Сведения о реплике"
          title="Сведения о реплике"
          onClick={() => setDetails(true)}
        >
          <Info size={16} />
        </button>
        <button className="btn" title="Обсуждение" onClick={() => setDialog('discussion')}>
          <MessageSquare size={15} />
          <span>Обсуждение</span>
        </button>
      </div>
      {details && (
        <Modal title="Карточка реплики" onClose={() => setDetails(false)}>
          <div className="stack">
            {Object.entries({
              Метка: row.label,
              Волна: row.wave,
              Говорящий: row.hint,
              Архив: row.archive,
              Банк: row.bank,
              Контейнер: row.container,
              Селектор: row.selector,
              Поток: row.stream,
              Отсчёты: row.samples,
              Статус: row.status,
              ID: row.id,
              EN: row.en,
              RU: row.ru,
            }).map(([label, v]) => (
              <div key={label}>
                <small className="muted">{label}</small>
                <div className="mono">{v || '—'}</div>
              </div>
            ))}
          </div>
        </Modal>
      )}
    </div>
  )
}

export function LineEditor() {
  const row = useStudio((s) => s.row)
  const draft = useStudio((s) => s.draft)
  const entry = useStudio((s) => s.entry)
  const info = useStudio((s) => s.info)
  const patchDraft = useStudio((s) => s.patchDraft)
  const dirty = useStudio((s) => s.dirty)
  const saving = useStudio((s) => s.saving)
  const remote = useStudio((s) => s.remote)
  const reload = useStudio((s) => s.reload)
  const setDialog = useStudio((s) => s.setDialog)
  const [notes, setNotes] = useState(false)
  if (!row || !entry) return null
  const locked = info?.team.me.role === 'reviewer' || entry.conflict
  const last = entry.history.at(-1)
  return (
    <section className="draft-card">
      <div className="origin">
        <span className="lang">EN</span>
        <p>{clean(row.en) || 'Нет текста оригинала'}</p>
      </div>
      <div className="translation">
        <span className="lang">RU</span>
        <textarea
          aria-label="Русский текст"
          rows={2}
          placeholder="Введи перевод реплики…"
          value={draft.text}
          readOnly={locked}
          onChange={(e) => patchDraft({ text: e.target.value })}
        />
        <button
          className="icon"
          aria-label="Вернуть текст субтитров"
          title="Вернуть текст субтитров"
          disabled={locked || draft.text === clean(row.ru)}
          onClick={() => patchDraft({ text: clean(row.ru) })}
        >
          <RotateCcw size={14} />
        </button>
      </div>
      <div className="row draft-meta">
        <label className="row actor">
          <UserRound size={14} />
          <input
            aria-label="Персонаж"
            placeholder={row.hint || 'Персонаж'}
            value={draft.actor}
            readOnly={locked}
            onChange={(e) => patchDraft({ actor: e.target.value })}
          />
        </label>
        <button className="quiet" aria-pressed={notes} onClick={() => setNotes(!notes)}>
          <StickyNote size={14} />
          Заметки{draft.notes ? ' •' : ''}
        </button>
        <span className="push muted draft-length">{draft.text.length} зн.</span>
        <span
          className="row draft-saved"
          role="status"
          title={
            last
              ? last.author.name + ' · ' + new Date(last.time * 1000).toLocaleString('ru-RU')
              : undefined
          }
        >
          {locked && !entry.conflict ? (
            'Только чтение'
          ) : entry.conflict ? (
            'Предложено'
          ) : saving ? (
            'Сохранение…'
          ) : dirty ? (
            'Есть правки'
          ) : (
            <>
              <Check size={14} />
              {last?.author.name || 'Сохранено'}
            </>
          )}
        </span>
      </div>
      {notes && (
        <textarea
          className="draft-notes"
          aria-label="Заметки"
          placeholder="Режиссёрские заметки"
          value={draft.notes}
          readOnly={locked}
          onChange={(e) => patchDraft({ notes: e.target.value })}
        />
      )}
      {(remote || entry.conflict) && (
        <div className="row change-warning">
          <span>
            {entry.conflict
              ? 'Твоя версия сохранена в обсуждении.'
              : remote?.author.name + ' обновил(а) реплику.'}
          </span>
          <button className="quiet push" onClick={() => setDialog('discussion')}>
            Обсудить
          </button>
          <button className="btn" onClick={() => reload().catch(report)}>
            <RefreshCw size={13} />
            Обновить
          </button>
        </div>
      )}
    </section>
  )
}
