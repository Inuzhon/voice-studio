import { useState } from 'react'
import { KeyRound, AudioLines, RefreshCw, Pin } from 'lucide-react'
import { api } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import {
  type Model,
  type Voice,
  eleven,
  router,
  fish,
  acceptsDirection,
  presets,
  presetFor,
} from '../catalog'
import { readPin, pinChoice, useGeneration } from '../store'
import { useTask } from '../hooks'
import { Emotion } from './Emotion'

export function ProviderFields() {
  const { models, names, cloud, reference, selectCloud, updateModels, updateActors } = useGeneration()
  const row = useStudio((s) => s.row)
  const setPreset = useGeneration((s) => s.setPreset)
  const open = useStudio((s) => s.setDialog)
  const connected = useStudio((s) => s.info?.providers?.[cloud?.provider ?? ''])
  const { busy, run } = useTask()
  const [, redraw] = useState(0)
  if (!cloud) return null
  const { provider, model, voice } = cloud
  const options = models[provider]
  const current = options.find((m) => m.id === model)
  const pin = readPin(reference)
  const reload = async () => {
    if (provider === router)
      updateModels(provider, await api<Model[]>('provider', { provider, action: 'catalog' }))
    else {
      const data = await api<{ voices: Voice[]; more: boolean }>('provider', {
        provider,
        action: 'voices',
      })
      updateActors(data.voices)
      notice(
        'Голоса ElevenLabs · ' + data.voices.length + (data.more ? ' · остальные доступны по ID' : ''),
      )
    }
  }
  return (
    <>
      <label>
        Модель
        <select value={model} onChange={(e) => selectCloud(provider, e.target.value)}>
          {options.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </label>
      <div>
        <label htmlFor="gen-voice">Голос</label>
        <span className="gen-inline">
          <input
            id="gen-voice"
            type="text"
            list="gen-voices"
            value={voice}
            onChange={(e) => selectCloud(provider, model, e.target.value)}
            placeholder={provider === fish ? 'reference_id из Fish Audio' : 'Имя или ID голоса'}
          />
          <datalist id="gen-voices">
            {current?.voices.map((id) => (
              <option key={id} value={id}>
                {names[id] ?? id}
              </option>
            ))}
          </datalist>
          {(provider === router || provider === eleven) && (
            <button
              type="button"
              className="btn"
              aria-label="Обновить каталог"
              title="Обновить каталог"
              disabled={!connected || busy}
              onClick={() => run(reload)}
            >
              <RefreshCw size={14} />
            </button>
          )}
        </span>
      </div>
      <div className="gen-inline">
        {provider === eleven && (
          <button className="btn" disabled={!connected} onClick={() => open('actors')}>
            <AudioLines size={14} />
            Кастинг{names[voice] ? ' · ' + names[voice] : ''}
          </button>
        )}
        <button className="btn" onClick={() => open('providers')}>
          <KeyRound size={14} />
          {connected ? 'Ключи' : 'Добавить ключ'}
        </button>
      </div>
      {provider === eleven && model === 'eleven_v4' && voice.trim() && (
        <div className="gen-stack">
          <div>
            <label htmlFor="gen-preset">Подача</label>
            <select
              id="gen-preset"
              value={presetFor(cloud)?.id ?? ''}
              onChange={(e) => {
                try {
                  setPreset(e.target.value)
                } catch (err) {
                  notice(String(err), true)
                }
              }}
            >
              <option value="">Настройки ElevenLabs</option>
              {presets.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label} · {p.stability} / {p.similarity}
                </option>
              ))}
            </select>
          </div>
          <small>
            Стабильность / сходство. Выбор сохраняется для этого голоса в браузере.
            {presetFor(cloud)?.id === 'plain' ? ' Эмоция отключена.' : ' Эмоцию выбери отдельно.'}
          </small>
        </div>
      )}
      {row?.status === 'single' && acceptsDirection(cloud) && <Emotion key={row.id} id={row.id} />}
      {reference.startsWith('profile:') && (
        <div className="gen-stack">
          {pin && (
            <small>
              Закреплено · {pin.provider} · {names[pin.voice] || pin.voice}
            </small>
          )}
          <div className="gen-inline">
            <button
              className="btn"
              disabled={!connected || !voice.trim()}
              onClick={() =>
                run(async () => {
                  pinChoice(reference, { ...cloud, voice: voice.trim() })
                  redraw((n) => n + 1)
                  notice('Голос закреплён в этом браузере')
                })
              }
            >
              <Pin size={14} />
              Закрепить
            </button>
            {pin && (
              <>
                <button
                  className="btn"
                  onClick={() => {
                    if (models[pin.provider]?.some((m) => m.id === pin.model))
                      selectCloud(pin.provider, pin.model, pin.voice)
                    else notice('Обнови каталог ' + pin.provider, true)
                  }}
                >
                  Применить
                </button>
                <button
                  className="btn"
                  onClick={() =>
                    run(async () => {
                      pinChoice(reference, null)
                      redraw((n) => n + 1)
                    })
                  }
                >
                  Снять
                </button>
              </>
            )}
          </div>
        </div>
      )}
    </>
  )
}
