import { useEffect, useRef, useState } from 'react'
import { api } from '@/shared/api'
import { report } from '@/app/store'
import { Play } from 'lucide-react'

interface Clip {
  id: string
  bank: string
  text: string
  role: string
  start: number
  end: number
  tag: string
}
const banks: Record<string, string> = {
  intro: 'Угон и знакомство',
  cafe: 'Кафе',
  interview: 'Первая беседа',
  fail: 'Неудачное ограбление',
  back: 'Продолжение беседы',
  ext: 'Задержание и опека',
}
const roles: Record<string, string> = { lucia: 'Люсия', jason: 'Джейсон' }
const styles: Record<string, string> = {
  angry: 'злость',
  annoyed: 'раздражение',
  calm: 'спокойствие',
  confused: 'замешательство',
  curious: 'любопытство',
  excited: 'волнение',
  friendly: 'дружелюбие',
  frustrated: 'досада',
  happy: 'радость',
  hesitant: 'неуверенность',
  nervous: 'тревога',
  panicked: 'паника',
  rushed: 'торопливо',
  sad: 'грусть',
  sarcastic: 'сарказм',
  serious: 'серьёзно',
  shouts: 'крик',
  stern: 'строго',
  surprised: 'удивление',
  triumphant: 'ликование',
  urgent: 'настойчиво',
  whispers: 'шёпот',
}
const describe = (c: Clip) =>
  [roles[c.role] || c.role, styles[c.tag] || c.tag].filter(Boolean).join(' · ')
const normalize = (text: string) => text.toLowerCase().replaceAll('ё', 'е').trim()
const stamp = (ms: number) => new Date(ms).toISOString().slice(14, 22)
export function Scenes() {
  const [clips, setClips] = useState<Clip[]>([])
  const [bank, setBank] = useState('')
  const [q, setQuery] = useState('')
  const [playing, setPlaying] = useState<Clip>()
  const audio = useRef<HTMLAudioElement>(null)
  useEffect(() => {
    const order = Object.keys(banks)
    api<Clip[]>('sceneList')
      .then((items) =>
        setClips(
          items.sort((a, b) => order.indexOf(a.bank) - order.indexOf(b.bank) || a.start - b.start),
        ),
      )
      .catch(report)
  }, [])
  useEffect(() => {
    if (!playing) return
    let alive = true,
      url = ''
    const el = audio.current!
    api<Blob>('sceneAudio', { id: playing.id })
      .then((blob) => {
        if (alive) {
          el.src = url = URL.createObjectURL(blob)
          return el.play()
        }
      })
      .catch((e) => {
        if (alive) report(e)
      })
    return () => {
      alive = false
      el.pause()
      el.removeAttribute('src')
      if (url) URL.revokeObjectURL(url)
    }
  }, [playing])
  const query = normalize(q)
  const items = clips.filter(
    (x) =>
      (!bank || x.bank === bank) &&
      normalize([x.text, x.role, x.tag, describe(x)].join(' ')).includes(query),
  )
  return (
    <div className="stack">
      <div className="scene-tools stack">
        <div className="row">
          <select
            aria-label="Сцена"
            value={bank}
            onChange={(e) => {
              setPlaying(undefined)
              setBank(e.target.value)
            }}
          >
            <option value="">Все сцены</option>
            {Object.entries(banks).map(([id, name]) => (
              <option key={id} value={id}>
                {name} · {clips.filter((clip) => clip.bank === id).length}
              </option>
            ))}
          </select>
          <input
            placeholder="Текст, голос или подача"
            type="search"
            value={q}
            onChange={(e) => {
              setPlaying(undefined)
              setQuery(e.target.value)
            }}
          />
        </div>
        <audio controls ref={audio} />
        <small>
          {playing?.text || 'Выбери реплику для прослушивания'} · {items.length} фрагм.
        </small>
      </div>
      {items.map((c, i) => (
        <button
          key={c.id + i}
          className="scene-clip"
          aria-pressed={playing === c}
          onClick={() => (playing === c ? audio.current?.play().catch(report) : setPlaying(c))}
        >
          <Play size={16} />
          <div>
            <small>
              {banks[c.bank] || c.bank} · {stamp(c.start)}–{stamp(c.end)} · {describe(c)}
            </small>
            <div>{c.text}</div>
          </div>
        </button>
      ))}
    </div>
  )
}
