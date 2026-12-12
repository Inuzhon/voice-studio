import { lazy, Suspense, useEffect } from 'react'
import {
  AudioLines,
  Boxes,
  CircleUserRound,
  KeyRound,
  Layers3,
  Mic2,
  SlidersVertical,
} from 'lucide-react'
import { notice, useStudio } from '@/app/store'
import { providers, styles } from './catalog'
import { useGeneration } from './store'
import { errorText, useTask } from './hooks'
import { ProviderFields } from './cloud/ProviderFields'
import { profileTitle } from './profiles/types'
import { AudioSettings } from './AudioSettings'
import { recordOne } from './record'
import { isQwen, localName } from './local'
import './generation.css'

const Models = lazy(() => import('./ModelsDialog').then((m) => ({ default: m.ModelsDialog })))
const Keys = lazy(() => import('./cloud/KeysDialog').then((m) => ({ default: m.KeysDialog })))
const Voices = lazy(() => import('./profiles/VoicesDialog').then((m) => ({ default: m.VoicesDialog })))
const Profiles = lazy(() =>
  import('./profiles/ProfilesDialog').then((m) => ({ default: m.ProfilesDialog })),
)
const Actors = lazy(() => import('./cloud/ActorsDialog').then((m) => ({ default: m.ActorsDialog })))
const Batch = lazy(() => import('./BatchDialog').then((m) => ({ default: m.BatchDialog })))

function Direction() {
  const engine = useGeneration((s) => s.engine)
  const field = engine === 'VoxCPM2' ? 'style' : 'zonos_style'
  const value = useStudio((s) => s.draft[field])
  const patch = useStudio((s) => s.patchDraft)
  if (isQwen(engine)) return null
  return (
    <div className="gen-stack">
      <label>
        Подача
        <textarea
          rows={2}
          placeholder="Тембр, настроение, паузы…"
          value={value}
          onChange={(e) => patch({ [field]: e.target.value })}
        />
      </label>
      <div className="gen-chips">
        {styles.map((t) => (
          <button
            type="button"
            key={t}
            aria-pressed={t === value}
            onClick={() => patch({ [field]: value === t ? '' : t })}
          >
            {t}
          </button>
        ))}
      </div>
    </div>
  )
}

function Reference() {
  const { reference, setReference, samples, profiles, cloud } = useGeneration()
  const open = useStudio((s) => s.setDialog)
  return (
    <>
      <label>
        {cloud ? 'Сравнивать тембр с' : 'Образец голоса'}
        <select value={reference} onChange={(e) => setReference(e.target.value)}>
          <option value="">{cloud ? 'Без оценки' : 'Автоматически'}</option>
          <option value="original">Оригинал реплики</option>
          {!!profiles.length && (
            <optgroup label="Профили">
              {profiles.map((p) => (
                <option key={p.id} value={'profile:' + p.id}>
                  {profileTitle(p)}
                </option>
              ))}
            </optgroup>
          )}
          {!!samples.length && (
            <optgroup label="Образцы">
              {samples.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </optgroup>
          )}
        </select>
      </label>
      <div className="gen-grid">
        <button className="btn" onClick={() => open('profiles')}>
          <CircleUserRound size={14} />
          Профили
        </button>
        <button className="btn" onClick={() => open('voices')}>
          <Mic2 size={14} />
          Образцы
        </button>
      </div>
    </>
  )
}

export function GenerationPanel() {
  const info = useStudio((s) => s.info)
  const row = useStudio((s) => s.row)
  const text = useStudio((s) => s.draft.text)
  const dialog = useStudio((s) => s.dialog)
  const open = useStudio((s) => s.setDialog)
  const { engine, cloud, setEngine, selectCloud, fetchLibrary } = useGeneration()
  const owner = info?.team.me.role === 'owner'
  const write = owner || info?.team.me.role === 'editor'
  const { busy, run } = useTask()
  const user = info?.team.me.id
  useEffect(() => {
    if (user) void fetchLibrary().catch((e) => notice(errorText(e), true))
  }, [fetchLibrary, user])
  useEffect(() => {
    if (user && !owner && cloud) setEngine(engine)
  }, [owner, cloud, engine, setEngine, user])
  const message = info?.models[engine] ?? ''
  const available = cloud
    ? owner && !!info?.providers?.[cloud.provider] && !!cloud.voice.trim()
    : message.startsWith('OK')
  const disabled = !available || !write || busy || row?.status !== 'single' || !text.trim()
  const close = () => open(null)
  return (
    <section className="gen gen-panel" aria-label="Запись дубля">
      <div className="gen-between gen-heading">
        <strong>
          <SlidersVertical size={16} />
          Запись дубля
        </strong>
        <span className={available ? 'good' : 'muted'}>{available ? 'Готово' : 'Настройка'}</span>
      </div>
      <div className="gen-body gen-stack">
        <label>
          Синтез речи
          <select
            value={cloud?.provider ?? engine}
            onChange={(e) =>
              providers.includes(e.target.value)
                ? selectCloud(e.target.value)
                : setEngine(e.target.value)
            }
          >
            <optgroup label="На компьютере">
              {Object.keys(info?.models ?? {}).map((id) => (
                <option key={id} value={id}>
                  {localName(id)}
                </option>
              ))}
            </optgroup>
            {owner && (
              <optgroup label="В облаке">
                {providers.map((p) => (
                  <option key={p}>{p}</option>
                ))}
              </optgroup>
            )}
          </select>
        </label>
        {owner && (
          <div className="gen-inline">
            <button className="btn" onClick={() => open('models')}>
              <Boxes size={14} />
              {info?.missingModels ? 'Скачать модели · ' + info.missingModels : 'Локальные модели'}
            </button>
            {!cloud && (
              <button className="btn" onClick={() => open('providers')}>
                <KeyRound size={14} />
                Ключи
              </button>
            )}
          </div>
        )}
        {cloud ? (
          <ProviderFields />
        ) : (
          <small className={available ? '' : 'warn'}>
            {available ? message.replace(/^OK\s*·?\s*/, '') : message}
          </small>
        )}
        <Reference />
        {cloud ? (
          <small>
            Профиль используется для местной оценки. Платная отправка текста требует подтверждения.
          </small>
        ) : (
          <fieldset className="gen-bare" disabled={!write}>
            <Direction />
          </fieldset>
        )}
        <AudioSettings disabled={!write} />
      </div>
      <div className="gen-actions">
        <button
          className="btn primary"
          disabled={disabled}
          onClick={() => row && run(() => recordOne(row.id))}
        >
          <AudioLines size={17} />
          {busy ? 'Подготовка…' : 'Создать дубль'}
        </button>
        <button
          className="btn"
          disabled={!write || busy}
          title="Записать серию"
          onClick={() => open('batch')}
        >
          <Layers3 size={15} />
          Серия
        </button>
      </div>
      <Suspense fallback={<small>Открываем…</small>}>
        {owner && dialog === 'models' && <Models close={close} />}
        {owner && dialog === 'providers' && <Keys close={close} />}
        {owner && dialog === 'actors' && <Actors close={close} />}
        {dialog === 'voices' && <Voices close={close} />}
        {dialog === 'profiles' && <Profiles close={close} />}
        {write && dialog === 'batch' && <Batch close={close} />}
      </Suspense>
    </section>
  )
}
