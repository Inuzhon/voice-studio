import { memo, useEffect, useRef, useState } from 'react'
import {
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  Search,
  SlidersHorizontal,
  Star,
  Check,
  AudioLines,
  X,
  Clapperboard,
  Gamepad2,
  EyeOff,
} from 'lucide-react'
import { useStudio, report } from '@/app/store'
import { clean, defaults } from './query'
import type { Filters } from '@/app/state'
import type { ListItem } from '@/shared/types'
import './library.css'

const filters = {
  single: 'Со звуком',
  published: 'В игре',
  unpublished: 'Без подмены в игре',
  imported: 'Импортированная озвучка',
  star: 'Избранное',
  takes: 'Есть дубли',
  ready: 'Приняты',
  todo: 'В работе',
  ambiguous: 'Совпадения',
  missing: 'Без звука',
  all: 'Все строки',
  hidden: 'Скрытые',
  trash: 'Удалённые дубли',
}
const number = (n: number) => n.toLocaleString('ru-RU')
const excludesUndubbed = (value: string) =>
  ['takes', 'imported', 'published', 'ready', 'ambiguous', 'missing'].includes(value)

export function Library({ onSelect }: { onSelect: () => void }) {
  const rows = useStudio((s) => s.rows)
  const voices = useStudio((s) => s.voices)
  const f = useStudio((s) => s.filters)
  const offset = useStudio((s) => s.offset)
  const total = useStudio((s) => s.total)
  const row = useStudio((s) => s.row)
  const pendingId = useStudio((s) => s.pendingId)
  const info = useStudio((s) => s.info)
  const search = useStudio((s) => s.search)
  const loading = useStudio((s) => s.loading)
  const setDialog = useStudio((s) => s.setDialog)
  const [query, setQuery] = useState(f.query)
  const [more, setMore] = useState(!!(f.bank || f.group || f.direct))
  const list = useRef<HTMLDivElement>(null)
  useEffect(() => {
    setQuery(f.query)
  }, [f.query])
  useEffect(() => {
    if (query === f.query) return
    const handle = setTimeout(() => {
      if (query !== useStudio.getState().filters.query) search({ query }).catch(report)
    }, 230)
    return () => clearTimeout(handle)
  }, [query, search, f.query])
  useEffect(() => {
    list.current?.scrollTo(0, 0)
  }, [
    f.bank,
    f.police,
    f.chapter,
    f.direct,
    f.filter,
    f.group,
    f.order,
    f.query,
    f.voice,
    f.voiceKind,
    f.undubbed,
    offset,
  ])
  useEffect(() => {
    list.current?.querySelector('[aria-current=true]')?.scrollIntoView({ block: 'nearest' })
  }, [row?.id, offset, loading])
  if (!info) return null
  const change = (patch: Partial<Filters>) =>
    search({ ...patch, query: patch.query ?? query }, 0, '', 'first').catch(report)
  const groups = info.story.groups.filter(
    (m) =>
      (!f.chapter || f.chapter === 'mapped' || String(m.chapter) === f.chapter) &&
      (!f.direct || !m.inferred),
  )
  const pub = info.published
  return (
    <aside className="library">
      <div className="lib-controls stack">
        <div className="row">
          <h2>Реплики</h2>
          <span className="muted mono">{number(total)}</span>
          <button className="quiet push" onClick={() => change({ ...defaults, chapter: '1' })}>
            <ChevronsLeft size={15} />С начала
          </button>
        </div>
        <div className="row">
          <label className="lib-search">
            <Search size={16} />
            <input
              id="catalog-search"
              aria-label="Поиск реплик"
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Текст, сцена, персонаж"
            />
            {query ? (
              <button className="icon" aria-label="Сбросить поиск" onClick={() => setQuery('')}>
                <X size={14} />
              </button>
            ) : (
              <kbd>/</kbd>
            )}
          </label>
          <button
            className="icon"
            aria-label="Фильтры"
            aria-pressed={more}
            onClick={() => setMore(!more)}
          >
            <SlidersHorizontal size={16} />
          </button>
        </div>
        <div className="lib-pair">
          <select
            aria-label="Глава"
            value={f.chapter}
            onChange={(e) =>
              change({
                chapter: e.target.value,
                group: '',
                direct: e.target.value !== 'unknown' && f.direct,
              })
            }
          >
            <option value="">Все главы</option>
            {[1, 2, 3, 4, 5].map((n) => (
              <option key={n} value={n}>
                Глава {n}
              </option>
            ))}
            <option value="mapped">С главой</option>
            <option value="unknown">Без главы</option>
          </select>
          <select
            aria-label="Статус реплики"
            value={f.filter}
            onChange={(e) =>
              change({
                filter: e.target.value,
                undubbed: f.undubbed && !excludesUndubbed(e.target.value),
              })
            }
          >
            {Object.entries(filters)
              .filter(
                ([id]) =>
                  (id !== 'trash' || info.team.me.role === 'owner') && (id !== 'published' || pub),
              )
              .map(([id, name]) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
          </select>
        </div>
        <select
          aria-label="Полицейские переговоры"
          value={f.police}
          onChange={(e) => change({ police: e.target.value })}
        >
          <option value="">Все реплики · без фильтра полиции</option>
          <option value="all">Полиция · все подборки</option>
          <option value="chase">Полиция · открытый мир</option>
          <option value="radio">Полиция · радио и диспетчер</option>
          <option value="patrol">Полиция · разговоры патрулей</option>
          <option value="command">Полиция · команды и задержания</option>
          <option value="review">Полиция · проверить говорящего</option>
        </select>
        <select
          aria-label="Миссия"
          disabled={!groups.length}
          value={f.group}
          onChange={(e) => change({ group: e.target.value })}
        >
          <option value="">Все миссии</option>
          {groups.map((g) => (
            <option key={g.group} value={g.group}>
              {g.inferred ? '≈ ' : ''}
              {g.number} · {g.group === 'INT_PROLO' ? 'Пролог' : g.group} · {number(g.single)}
            </option>
          ))}
        </select>
        <div className="lib-pair">
          <select
            aria-label="Голос персонажа"
            value={f.voice}
            onChange={(e) => change({ voice: e.target.value, voiceKind: '' })}
          >
            <option value="">Все голоса</option>
            {Object.keys(voices).map((name) => (
              <option key={name}>{name}</option>
            ))}
            {f.voice && !Object.hasOwn(voices, f.voice) && <option>{f.voice}</option>}
          </select>
          <button className="btn" onClick={() => setDialog('gallery')}>
            Галерея голосов
          </button>
        </div>
        <label className="row" title="Одиночные реплики без записанных дублей и подмены в игре">
          <input
            type="checkbox"
            checked={f.undubbed}
            onChange={(e) =>
              change({
                undubbed: e.target.checked,
                filter: e.target.checked && excludesUndubbed(f.filter) ? 'single' : f.filter,
              })
            }
          />
          Только без дубляжа
        </label>
        {(more || f.voiceKind || f.voice) && (
          <select
            aria-label="Источник привязки голоса"
            value={f.voiceKind}
            onChange={(e) =>
              change({
                voiceKind: e.target.value,
                ...(['unknown', 'unseen', 'uncertain'].includes(e.target.value) ? { voice: '' } : {}),
              })
            }
          >
            <option value="">Все привязки</option>
            <option value="assigned">Назначено вручную</option>
            <option value="reference">Эталонные фразы</option>
            <option value="guess">Предположения модели</option>
            <option value="unknown">Без персонажа</option>
            <option value="uncertain">Нет уверенного совпадения</option>
            <option value="unseen">Ещё не проверены</option>
          </select>
        )}
        {more && (
          <>
            <select
              aria-label="Звуковой банк"
              value={f.bank}
              onChange={(e) => change({ bank: e.target.value })}
            >
              <option value="">Все банки</option>
              {info.banks.map((b) => (
                <option key={b} value={b}>
                  {b.replace('audio/sfx/story000.', '')}
                </option>
              ))}
            </select>
            <label className="row muted">
              <input
                type="checkbox"
                checked={f.direct}
                disabled={f.chapter === 'unknown'}
                onChange={(e) => change({ direct: e.target.checked, group: '' })}
              />
              Только точные привязки глав
            </label>
            <button className="btn" onClick={() => change(defaults)}>
              Сбросить фильтры
            </button>
          </>
        )}
        {pub && (
          <div className="lib-pair">
            <button
              className="btn"
              aria-pressed={f.filter === 'published'}
              onClick={() =>
                change({ ...defaults, filter: f.filter === 'published' ? 'single' : 'published' })
              }
            >
              <Gamepad2 size={15} />В игре · {pub.lines}
            </button>
            <button className="btn" disabled={!pub.scenes} onClick={() => setDialog('scenes')}>
              <Clapperboard size={15} />
              Сцены · {pub.scenes}
            </button>
          </div>
        )}
        {!!pub?.errors && <small className="warn">Не загрузилось дублей · {pub.errors}</small>}
        <div className="lib-sort row">
          <select
            aria-label="Порядок реплик"
            value={f.order}
            onChange={(e) => change({ order: e.target.value })}
          >
            <option value="story">По сюжету</option>
            <option value="heard">Как в игре</option>
            <option value="catalog">По каталогу</option>
          </select>
          <small className="muted push">
            {loading
              ? 'Загрузка…'
              : f.order === 'heard'
                ? number(info.story.heard) + ' услышано'
                : '≈ глава неточная'}
          </small>
        </div>
      </div>
      <div ref={list} className="lib-list" aria-busy={loading}>
        {rows.map((r, i) => (
          <LibraryRow
            key={r.row.id}
            item={r}
            index={offset + i + 1}
            selected={r.row.id === row?.id}
            pending={r.row.id === pendingId}
            onSelect={onSelect}
          />
        ))}
        {!rows.length && !loading && (
          <p className="empty">
            {f.order === 'heard'
              ? 'Пока нет распознанных реплик. Открой игру через Play-Voice.cmd.'
              : 'Нет реплик по этому запросу'}
          </p>
        )}
      </div>
      <div className="row lib-pager">
        <button
          className="icon"
          aria-label="Предыдущая страница"
          disabled={loading || offset === 0}
          onClick={() => search({}, Math.max(0, offset - 70), '', 'first').catch(report)}
        >
          <ChevronLeft size={16} />
        </button>
        <span>
          {total ? number(offset + 1) : 0}–{number(offset + rows.length)} из {number(total)}
        </span>
        <button
          className="icon"
          aria-label="Следующая страница"
          disabled={loading || offset + 70 >= total}
          onClick={() => search({}, offset + 70, '', 'first').catch(report)}
        >
          <ChevronRight size={16} />
        </button>
      </div>
    </aside>
  )
}

const LibraryRow = memo(function LibraryRow({
  item,
  index,
  selected,
  pending,
  onSelect,
}: {
  item: ListItem
  index: number
  selected: boolean
  pending: boolean
  onSelect: () => void
}) {
  const { row, draft, ready, published, takes, best, hidden } = item
  const select = useStudio((s) => s.select)
  const place = row.story
  return (
    <button
      className="lib-item"
      aria-current={selected}
      aria-busy={pending}
      title={row.label}
      onClick={() => select(row.id).then(onSelect).catch(report)}
    >
      <span className="lib-meta row">
        <span className="mono">{String(index).padStart(3, '0')}</span>
        <span className="lib-name">
          {draft?.actor ||
            (item.speaker?.name && (item.speaker.source === 'guess' ? '≈ ' : '') + item.speaker.name) ||
            row.hint ||
            (place
              ? (place.inferred ? '≈ ' : '') + 'Гл. ' + place.chapter + ' · ' + place.scene
              : row.wave)}
        </span>
        {draft?.star && <Star size={12} fill="currentColor" className="warn" />}
        {hidden && <EyeOff size={13} aria-label="Скрыта" />}
        {item.speaker?.reference && (
          <span className="good" title="Эталон голоса">
            ◆
          </span>
        )}
        {published && <Gamepad2 className="good" size={14} aria-label="В игре" />}
        {ready ? (
          <Check className="good" size={14} aria-label="Принят" />
        ) : (
          takes > 0 && <AudioLines size={13} aria-label="Есть дубли" />
        )}
        {best != null && <span className="good">{Math.round(best)}%</span>}
        <span className="mono">{row.samples ? (row.samples / 48000).toFixed(2) + ' с' : '—'}</span>
      </span>
      <span className="lib-text">
        {draft?.text || clean(row.ru) || clean(row.en) || row.label || row.wave}
      </span>
    </button>
  )
})
