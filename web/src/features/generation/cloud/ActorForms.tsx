import { useEffect, useState } from 'react'
import { api } from '@/shared/api'
import { useTask } from '../hooks'
import type { Actor, Created } from './types'

const descriptions = {
  Люсия:
    'Native Russian, female, late twenties. Warm lower register, slightly husky edges, clear diction. Intimate, streetwise and quick-witted. Natural conversational rhythm, subtle shifts from teasing to serious. Clean studio recording.',
  Джейсон:
    'Native Russian, male, early thirties. Low warm baritone with a little grain. Calm, understated, dry humor, relaxed pauses. Close conversational delivery, no announcer projection. Clean studio recording.',
}

interface CreateProps {
  name: string
  created: (response: Created) => void
  design: (actors: Actor[]) => void
  tab: 'design' | 'clone'
  locked: boolean
  lock: (state: boolean) => void
}

export function ActorForms({ name, created, design, tab, locked, lock }: CreateProps) {
  const [consent, setConsent] = useState(false)
  const [file, setFile] = useState<File | null>(null)
  const [url, setUrl] = useState('')
  const [description, setDescription] = useState('')
  const [text, setText] = useState(
    'Слушай, у меня есть идея. Давай сегодня уедем к морю, отключим телефоны и хотя бы на один вечер забудем обо всём. Ну что, рискнём?',
  )
  const { run } = useTask()
  useEffect(() => {
    setConsent(false)
    setFile(null)
  }, [tab])
  useEffect(() => {
    if (!file) {
      setUrl('')
      return
    }
    const u = URL.createObjectURL(file)
    setUrl(u)
    return () => URL.revokeObjectURL(u)
  }, [file])
  async function createPreview() {
    const body = { description: description.trim(), text: text.trim() }
    if (
      !confirm(
        'Передать в ElevenLabs описание и текст для платной пробы? Предыдущие варианты будут заменены.\n\n' +
          body.description +
          '\n\n' +
          body.text,
      )
    )
      return
    lock(true)
    try {
      const data = await api<{ previews: { id: string; audio: string }[] }>('actors', {
        action: 'design',
        ...body,
        confirmed: true,
      })
      design(
        data.previews.map((v, i) => ({
          id: v.id,
          name: 'Проба ' + (i + 1),
          description: body.description,
          demo: true,
          blob: new Blob([Uint8Array.from(atob(v.audio), (c) => c.charCodeAt(0))], {
            type: 'audio/mpeg',
          }),
        })),
      )
    } finally {
      lock(false)
    }
  }
  async function clone() {
    if (!consent || !file || !name.trim()) return
    if (
      !confirm(
        'Отправить WAV «' +
          file.name +
          '» и имя «' +
          name +
          '» в ElevenLabs для клонирования? Голос займёт место в аккаунте. Возможна дополнительная проверка диктора.',
      )
    )
      return
    lock(true)
    try {
      const response = await api<Created>(
        'actors',
        { action: 'clone', name: name.trim(), confirmed: true, consent: true },
        file,
      )
      setConsent(false)
      created(response)
    } finally {
      lock(false)
    }
  }
  return tab === 'design' ? (
    <section className="gen-card">
      <div className="gen-chips">
        <small>Описание для роли</small>
        {Object.entries(descriptions).map(([role, prompt]) => (
          <button key={role} disabled={locked} onClick={() => setDescription(prompt)}>
            {role}
          </button>
        ))}
      </div>
      <label>
        Описание голоса
        <textarea
          value={description}
          onChange={(e) => setDescription(e.target.value)}
          maxLength={1000}
          placeholder="От 20 символов. Возраст, тембр, манера речи…"
        />
      </label>
      <label>
        Текст пробы
        <textarea
          rows={3}
          value={text}
          onChange={(e) => setText(e.target.value)}
          maxLength={1000}
          placeholder="Не меньше 100 символов"
        />
      </label>
      <button
        className="btn"
        disabled={locked || [...description.trim()].length < 20 || [...text.trim()].length < 100}
        onClick={() => run(createPreview)}
      >
        Создать платные пробы
      </button>
      <small>Прослушай пробы и сохрани подходящую перед закрытием окна.</small>
    </section>
  ) : (
    <section className="gen-card">
      <label>
        Запись диктора
        <input
          type="file"
          disabled={locked}
          accept=".wav,audio/wav"
          onChange={(e) => {
            setConsent(false)
            setFile(e.target.files?.[0] ?? null)
          }}
        />
      </label>
      <small>PCM16 WAV · 16–48 кГц · 10–180 секунд · до 36 МиБ</small>
      {file && file.size > 36 * 1024 ** 2 ? (
        <small className="warn">Файл слишком большой</small>
      ) : (
        url && <audio controls src={url} />
      )}
      <label className="gen-check">
        <input
          type="checkbox"
          disabled={locked}
          checked={consent}
          onChange={(e) => setConsent(e.target.checked)}
        />
        У меня есть права на запись и согласие диктора на загрузку и клонирование в ElevenLabs.
      </label>
      <button
        className="btn primary"
        disabled={locked || !consent || !file || !name.trim() || file.size > 36 * 1024 ** 2}
        onClick={() => run(clone)}
      >
        Создать клон в ElevenLabs
      </button>
    </section>
  )
}
