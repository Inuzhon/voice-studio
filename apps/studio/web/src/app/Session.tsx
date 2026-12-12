import { useState, type FormEvent } from 'react'
import { api, isLocal, login, logout, message } from '@/shared/api'
import { useStudio, report } from './store'
import { Brand } from './Header'
import { FolderOpen, LogOut, Power } from 'lucide-react'
import { Modal } from '@/shared/ui'
import { useGeneration } from '@/features/generation/store'
import { localName, isQwen } from '@/features/generation/local'

export function Session({
  retry,
  problem,
  invite,
}: {
  retry: () => void
  problem: string
  invite: boolean
}) {
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  async function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault()
    setBusy(true)
    try {
      if (invite) await login(String(new FormData(e.currentTarget).get('code')).trim())
      retry()
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="splash">
      <form className="stack" onSubmit={submit}>
        <Brand />
        <h2>{invite ? 'Войти в студию' : 'Подключение к студии'}</h2>
        {invite && (
          <label className="field">
            Личный код приглашения
            <input type="password" autoComplete="off" autoFocus maxLength={64} required name="code" />
          </label>
        )}
        {(error || problem) && <span className="warn">{error || problem}</span>}
        <button className="btn primary" disabled={busy}>
          {invite ? 'Войти' : 'Попробовать снова'}
        </button>
      </form>
    </div>
  )
}
export function Preferences({ shutdown }: { shutdown: () => void }) {
  const info = useStudio((s) => s.info)
  const setDialog = useStudio((s) => s.setDialog)
  const save = useStudio((s) => s.save)
  const { engine, setEngine, cloud } = useGeneration()
  if (!info) return null
  async function stop() {
    if (!confirm('Остановить студию для всех участников?')) return
    await save()
    await api('stop')
    shutdown()
  }
  return (
    <Modal title="Настройки студии" onClose={() => setDialog(null)}>
      <div className="stack">
        <h3>
          {info.team.me.name} · {info.team.enabled ? 'Командный сеанс' : 'Локальный сеанс'}
        </h3>
        <p>
          {info.total.toLocaleString('ru-RU')} строк · {info.unique.toLocaleString('ru-RU')} со звуком ·{' '}
          {(info.free / 2 ** 30).toFixed(1)} ГиБ свободно
        </p>
        <label className="field">
          Модель для локальной озвучки
          <select value={cloud ? '' : engine} onChange={(e) => setEngine(e.target.value)}>
            {cloud && (
              <option value="" disabled>
                Сейчас выбран {cloud.provider}
              </option>
            )}
            {Object.keys(info.models).map((id) => (
              <option key={id} value={id}>
                {localName(id)}
              </option>
            ))}
          </select>
        </label>
        <small className="muted">
          Выбор сохранится в этом браузере для новых дублей. Задания в очереди сохранят свою модель.
        </small>
        {!cloud && isQwen(engine) && (
          <small>
            1.7B — старшая модель, 0.6B требует меньше памяти. CUDA занимает видеокарту, CPU оставляет
            её свободной. Без образца используется оригинал реплики.
          </small>
        )}
        <h3>Доступность моделей</h3>
        {Object.entries(info.models).map(([m, status]) => (
          <div key={m}>
            <strong>{localName(m)}</strong>{' '}
            <span className={status.startsWith('OK') ? 'good' : 'muted'}>
              {status.startsWith('OK') && isQwen(m) && !m.includes('CUDA') ? 'Готово' : status}
            </span>
          </div>
        ))}
        {isLocal && (
          <div className="row">
            <button className="btn" onClick={() => setDialog('models')}>
              Локальные модели
            </button>
            <button className="btn" onClick={() => setDialog('providers')}>
              Ключи API
            </button>
          </div>
        )}
        {info.root && (
          <>
            <h3>Файлы проекта</h3>
            <div className="mono">{info.root}</div>
            <button className="btn" onClick={() => api('folder', { job: '' }).catch(report)}>
              <FolderOpen size={16} />
              Открыть папку
            </button>
          </>
        )}
        <h3>Горячие клавиши</h3>
        <p>
          Пробел — воспроизведение · A / B — дорожки · ↑ / ↓ — реплики · / — поиск · Ctrl + S —
          сохранить
        </p>
        {isLocal ? (
          <button className="btn danger" onClick={() => stop().catch(report)}>
            <Power size={15} />
            Завершить работу студии
          </button>
        ) : (
          <button className="btn" onClick={() => save().then(logout).catch(report)}>
            <LogOut size={15} />
            Выйти
          </button>
        )}
      </div>
    </Modal>
  )
}
