import { useEffect, useState } from 'react'
import { Play, Square } from 'lucide-react'
import { api } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import { useGeneration } from '../store'
import { errorText } from '../hooks'
import { sourceId, type Sample, type Source } from './types'

interface Candidate {
  name: string
  source: Source
}
interface PageTake {
  id: string
  take: string
  name: string
  text: string
}
interface Props {
  selected: Sample[]
  playing: string
  listen: (s: Source) => void
  add: (sources: Source[]) => void
}
export function SamplePicker({ selected, playing, listen, add }: Props) {
  const [picked, setPicked] = useState<string[]>([])
  const [query, setQuery] = useState('')
  const [tab, setTab] = useState('line')
  const [takes, setTakes] = useState<PageTake[]>([])
  const row = useStudio((s) => s.row)
  const entry = useStudio((s) => s.entry)
  const rows = useStudio((s) => s.rows)
  const samples = useGeneration((s) => s.samples)
  useEffect(() => {
    if (tab !== 'page') return
    const ids = rows
      .filter((x) => x.takes)
      .map((x) => x.row.id)
      .slice(0, 100)
    let live = true
    api<PageTake[]>('profiles', { action: 'page', ids })
      .then((v) => {
        if (live) setTakes(v)
      })
      .catch((e) => {
        if (live) notice(errorText(e), true)
      })
    return () => {
      live = false
    }
  }, [tab, rows])
  const candidates: Candidate[] = []
  if (tab === 'line' && row?.status === 'single') {
    candidates.push({ name: 'Оригинал · ' + row.ru, source: { id: row.id } })
    entry?.takes.forEach((take, i) =>
      candidates.push({
        name: 'Дубль ' + (i + 1) + ' · ' + take.draft.text,
        source: { id: row.id, take: take.id },
      }),
    )
  }
  if (tab === 'page') {
    for (const { row: r } of rows)
      if (r.status === 'single') candidates.push({ name: r.wave + ' · ' + r.ru, source: { id: r.id } })
    for (const t of takes)
      candidates.push({ name: t.name + ' · ' + t.text, source: { id: t.id, take: t.take } })
  }
  if (tab === 'voices')
    for (const v of samples) candidates.push({ name: v.name, source: { voice: v.id } })
  const visible = candidates.filter((v) => v.name.toLowerCase().includes(query.toLowerCase()))
  const available = visible.filter(
    (v) => !selected.some((s) => sourceId(s.source) === sourceId(v.source)),
  )
  const chosen = available.filter((c) => picked.includes(sourceId(c.source)))
  const max = 24 - selected.length
  return (
    <section className="gen-stack">
      <strong>Добавить образцы</strong>
      <div className="gen-chips">
        {Object.entries({ line: 'Реплика', page: 'Страница', voices: 'Библиотека' }).map(
          ([v, label]) => (
            <button
              key={v}
              aria-pressed={tab === v}
              onClick={() => {
                setTab(v)
                setQuery('')
                setPicked([])
              }}
            >
              {label}
            </button>
          ),
        )}
      </div>
      <input
        aria-label="Найти запись"
        type="search"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Найти запись…"
      />
      <div className="gen-list">
        {visible.map(({ source, name }) => {
          const key = sourceId(source)
          const exists = selected.some((s) => sourceId(s.source) === key)
          return (
            <div key={key} className="gen-line">
              <label className="gen-check gen-grow">
                <input
                  type="checkbox"
                  checked={picked.includes(key) || exists}
                  disabled={exists}
                  onChange={(e) =>
                    setPicked(e.target.checked ? [...picked, key] : picked.filter((k) => k !== key))
                  }
                />
                {name}
              </label>
              <button className="btn icon" onClick={() => listen(source)} aria-label="Прослушать">
                {playing === key ? <Square size={13} /> : <Play size={13} />}
              </button>
            </div>
          )
        })}
        {!visible.length && <small>Нет подходящих записей</small>}
      </div>
      <div className="gen-grid">
        <button
          className="btn"
          onClick={() =>
            setPicked(chosen.length ? [] : available.slice(0, max).map((x) => sourceId(x.source)))
          }
        >
          {chosen.length ? 'Снять выбор' : 'Выбрать до ' + max}
        </button>
        <button
          className="btn primary"
          disabled={!chosen.length || chosen.length > max}
          onClick={() => {
            add(chosen.map((c) => c.source))
            setPicked([])
          }}
        >
          Добавить · {chosen.length}
        </button>
      </div>
    </section>
  )
}
