import { useState } from 'react'
import { useStudio, notice } from '@/app/store'
import { Modal } from '@/shared/ui'
import { api } from '@/shared/api'
import { useTask } from '../hooks'

function KeyRow({ provider, ready }: { provider: string; ready: boolean }) {
  const [key, setKey] = useState('')
  const { busy, run } = useTask()
  const update = async (action: 'save' | 'remove') => {
    if (action === 'remove' && !confirm('Удалить ключ ' + provider + ' с этого компьютера?')) return
    const input = key.trim()
    setKey('')
    await api('provider', { provider, action, ...(action === 'save' ? { key: input } : {}) })
    notice(action === 'save' ? 'Ключ сохранён' : 'Ключ удалён')
    await useStudio.getState().refresh()
  }
  return (
    <section className="gen-card">
      <strong>
        {provider} {ready && <span className="good"> · ключ задан</span>}
      </strong>
      <div className="gen-inline">
        <input
          aria-label={'Ключ ' + provider}
          type="password"
          maxLength={2048}
          autoComplete="new-password"
          value={key}
          onChange={(e) => setKey(e.target.value)}
          placeholder={ready ? 'Новый ключ для замены' : 'API-ключ'}
        />
        <button
          className="btn"
          disabled={busy || !key.trim()}
          onClick={() => run(() => update('save'))}
        >
          Сохранить
        </button>
        {ready && (
          <button className="btn" disabled={busy} onClick={() => run(() => update('remove'))}>
            Удалить
          </button>
        )}
      </div>
    </section>
  )
}

export function KeysDialog({ close }: { close: () => void }) {
  const providers = useStudio((s) => s.info?.providers)
  return (
    <Modal title="Ключи провайдеров" onClose={close}>
      <div className="gen gen-stack">
        <small>
          Ключи остаются в диспетчере учётных данных Windows. Запросы к платным сервисам доступны
          владельцу студии.
        </small>
        {Object.entries(providers ?? {}).map(([provider, ready]) => (
          <KeyRow key={provider} provider={provider} ready={ready} />
        ))}
      </div>
    </Modal>
  )
}
