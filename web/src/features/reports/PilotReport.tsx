import { useState } from 'react'
import { acting, moods } from '@/features/generation/catalog'
import { Jump, useReport, useReportAudio } from './shared'
interface Pilot {
  id: string
  role: string
  label: string
  text: string
  active: boolean
  adapted: boolean
  mood: [string, number]
  output: [string, number] | null
  tag: string
  profile: number | null
}
export function PilotReport() {
  const { data, status } = useReport<Pilot>('pilot')
  const { player, control } = useReportAudio()
  const [role, setRole] = useState('')
  const [query, setQuery] = useState('')
  const [active, setActive] = useState(false)
  const roles: Record<string, string> = { lucia: 'Люсия', jason: 'Джейсон' }
  const rows = data.filter(
    (x) =>
      (!role || role === (roles[x.role] ? x.role : 'other')) &&
      (!active || x.active) &&
      (x.text + ' ' + x.label + ' ' + x.role).toLowerCase().includes(query.trim().toLowerCase()),
  )
  if (status) return <p>{status}</p>
  return (
    <div className="report">
      <div className="report-row report-filter">
        <select aria-label="Персонаж" value={role} onChange={(e) => setRole(e.target.value)}>
          <option value="">Все голоса</option>
          <option value="lucia">Люсия</option>
          <option value="jason">Джейсон</option>
          <option value="other">Второй план</option>
        </select>
        <input
          type="search"
          aria-label="Найти реплику"
          placeholder="Текст или метка…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <label>
          <input type="checkbox" checked={active} onChange={(e) => setActive(e.target.checked)} /> В
          игре
        </label>
      </div>
      <small>
        Найдено {rows.length} · В игре {data.filter((x) => x.active).length} из {data.length}. Оценки
        emotion2vec+ сравнивай на слух.
      </small>
      {!rows.length && <p>Совпадений нет.</p>}
      {rows.map((x) => (
        <article key={x.id}>
          <small>
            {roles[x.role] || x.role} · {x.label}
            {x.adapted ? ' · адаптация' : ''}
            {x.active ? '' : ' · отключено'}
          </small>
          <strong>{x.text}</strong>
          <span>
            {moods[x.mood[0]]} → {x.output ? moods[x.output[0]] : 'Дубль по субтитрам'} ·{' '}
            {acting[x.tag] || x.tag || 'Без подсказки'}{' '}
            {x.profile != null && ' · Тембр ' + x.profile + '%'}
          </span>
          <div className="report-row">
            {control('Оригинал', 'audio', { id: x.id, take: '' }, x.text)}
            {control('Дубль', 'pilotAudio', { id: x.id }, x.text)}
            <Jump id={x.id} />
          </div>
        </article>
      ))}
      {player}
    </div>
  )
}
