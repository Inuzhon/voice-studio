import { useState } from 'react'
import { Sparkles } from 'lucide-react'
import { api } from '@/shared/api'
import { acting, moods } from '../catalog'
import { useGeneration } from '../store'
import { useTask } from '../hooks'
import { useStudio } from '@/app/store'

interface Detection {
  label: string
  tag: string
  score: number
  short: boolean
}
export function Emotion({ id }: { id: string }) {
  const { busy, run } = useTask()
  const [data, setData] = useState<Detection | null>(null)
  const { emotion, setEmotion } = useGeneration()
  const detect = async () => {
    const result = await api<Detection>('emotion', { id })
    if (useStudio.getState().row?.id === id) {
      setData(result)
      setEmotion(id, result.tag)
    }
  }
  return (
    <div className="gen-stack">
      <div>
        <label htmlFor="gen-emotion">Эмоция</label>
        <span className="gen-inline">
          <select
            id="gen-emotion"
            value={emotion.id === id ? emotion.tag : ''}
            disabled={busy}
            onChange={(e) => setEmotion(id, e.target.value)}
          >
            <option value="">Без подсказки</option>
            {Object.entries(acting).map(([v, t]) => (
              <option key={v} value={v}>
                {t}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn"
            disabled={busy}
            title="Определить эмоцию оригинала"
            onClick={() => run(detect)}
          >
            <Sparkles size={14} />
            {busy ? 'Слушаю…' : 'Определить'}
          </button>
        </span>
      </div>
      {data && (
        <small>
          Оригинал · {moods[data.label]} {Math.round(data.score * 100)}%.{' '}
          {data.short ? 'Короче секунды, проверь на слух.' : 'Подсказка учитывает сцену.'}
        </small>
      )}
    </div>
  )
}
