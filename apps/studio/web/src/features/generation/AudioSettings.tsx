import { SlidersHorizontal, RotateCcw } from 'lucide-react'
import { useStudio } from '@/app/store'
import { recordOne } from './record'
import { useTask } from './hooks'

const flags = {
  fit: 'Подогнать темп к оригиналу',
  normalize: 'Выровнять громкость',
  trim: 'Убрать тишину по краям',
} as const
export function AudioSettings({ disabled }: { disabled: boolean }) {
  const settings = useStudio((s) => s.settings)
  const change = useStudio((s) => s.setSettings)
  const id = useStudio((s) => s.row?.id)
  const take = useStudio((s) => s.take)
  const { busy, run } = useTask()
  return (
    <details className="gen-fold">
      <summary>
        <SlidersHorizontal size={15} />
        Подгонка звука
      </summary>
      <div className="gen-stack">
        {(Object.keys(flags) as (keyof typeof flags)[]).map((k) => (
          <label className="gen-check" key={k}>
            <input
              type="checkbox"
              checked={settings[k]}
              onChange={(e) => change({ [k]: e.target.checked })}
            />
            {flags[k]}
          </label>
        ))}
        <div className="gen-grid">
          <label>
            Сдвиг, мс
            <input
              type="number"
              min={0}
              max={599999}
              value={settings.offset}
              onChange={(e) =>
                change({ offset: Math.min(599999, Math.max(0, Math.trunc(+e.target.value))) })
              }
            />
          </label>
          <label>
            Усиление, дБ
            <input
              type="number"
              min={-24}
              max={24}
              step={0.5}
              value={settings.gain}
              onChange={(e) => change({ gain: Math.min(24, Math.max(-24, +e.target.value)) })}
            />
          </label>
        </div>
        <button
          className="btn"
          disabled={disabled || busy || !take || !id}
          onClick={() => id && run(() => recordOne(id, true))}
        >
          <RotateCcw size={14} />
          Пересобрать дубль
        </button>
      </div>
    </details>
  )
}
