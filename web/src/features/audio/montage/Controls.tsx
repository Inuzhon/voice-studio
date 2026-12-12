import { defaults, type Options, type Mode } from './recipe'

type Props = {
  mode: Mode
  setMode: (mode: Mode) => void
  options: Options
  setOptions: (opt: Options) => void
}
export const names = { adjust: 'Коррекция', mute: 'Тишина', move: 'Сдвиг', replace: 'Замена' }

export function Controls({ mode, setMode, options, setOptions }: Props) {
  const replace = mode === 'replace',
    adjust = mode === 'adjust' || replace,
    fit = replace && options.fit
  const numeric = (
    key: 'fade' | 'gain' | 'pitch' | 'offset' | 'tempo',
    label: string,
    min: number,
    max: number,
    step: number,
  ) => (
    <label>
      {label}
      <input
        type="number"
        min={min}
        max={max}
        step={step}
        value={options[key]}
        onChange={(e) => setOptions({ ...options, [key]: +e.target.value })}
      />
    </label>
  )
  const toggle = (key: 'trim' | 'fit' | 'normalize' | 'match_pitch', label: string) => (
    <label className="cut-check">
      <input
        type="checkbox"
        checked={options[key]}
        onChange={(e) => setOptions({ ...options, [key]: e.target.checked })}
      />
      {label}
    </label>
  )
  return (
    <>
      <div className="cut-bar">
        {(Object.keys(names) as Mode[]).map((m) => (
          <button
            key={m}
            className={m === mode ? 'btn primary' : 'btn'}
            aria-pressed={m === mode}
            onClick={() => {
              setMode(m)
              setOptions(defaults)
            }}
          >
            {names[m]}
          </button>
        ))}
      </div>
      {replace && (
        <div className="cut-bar">
          {toggle('fit', 'Подогнать длину')}
          {toggle('normalize', 'Громкость')}
          {toggle('trim', 'Убрать тишину')}
          {toggle('match_pitch', 'Согласовать тон')}
        </div>
      )}
      <div className="cut-bar">
        {adjust && numeric('gain', 'Уровень, дБ', -24, 24, 0.5)}
        {adjust && numeric('pitch', 'Тон, пт', -12, 12, 0.1)}
        {adjust && !fit && numeric('tempo', 'Темп', 0.5, 2, 0.05)}
        {mode !== 'mute' && !fit && numeric('offset', 'Сдвиг, мс', -600000, 600000, 1)}
        {numeric('fade', 'Шов, мс', 0, 100, 1)}
      </div>
    </>
  )
}
