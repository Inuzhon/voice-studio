import { useState, useCallback } from 'react'
import { UserPlus } from 'lucide-react'
import { api } from '@/shared/api'
import type { Author } from '@/shared/types'
import { useTask } from '../shared/useTask'
import { useQuery } from '../shared/useQuery'
import { roles } from './diffs'

interface List {
  key: string | null
  members: Author[]
}

export function Members({ port }: { port: number }) {
  const [name, setName] = useState('')
  const [role, setRole] = useState('reviewer')
  const [invite, setInvite] = useState<{ name: string; code: string }>()
  const { busy, run } = useTask()
  const { data, error, reload } = useQuery(
    useCallback(() => api<List>('members', { action: 'list' }), []),
  )

  const create = () =>
    run(async () => {
      const result = await api<List>('members', { action: 'invite', name: name.trim(), role })
      if (result.key) setInvite({ name: name.trim(), code: result.key })
      setName('')
      reload()
    })
  const revoke = (member: Author) =>
    run(async () => {
      if (!confirm('Отозвать доступ у «' + member.name + '»? История правок сохранится.')) return
      await api('members', { action: 'revoke', member: member.id })
      if (invite?.name === member.name) setInvite(undefined)
      reload()
    })
  return (
    <section className="wf-list">
      <p>
        Открой на другом устройстве <b>http://&lt;IP компьютера&gt;:{port}/</b> и введи личный код.
        Используй защищённую сеть. HTTP передаёт данные без шифрования.
      </p>
      <form
        className="wf-card"
        onSubmit={(e) => {
          e.preventDefault()
          void create()
        }}
      >
        <div className="wf-grid">
          <label className="wf-field">
            Имя участника
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              required
              maxLength={48}
              disabled={busy}
            />
          </label>
          <label className="wf-field">
            Роль
            <select value={role} onChange={(e) => setRole(e.target.value)} disabled={busy}>
              <option value="reviewer">Рецензент</option>
              <option value="editor">Редактор</option>
            </select>
          </label>
        </div>
        <small>
          {role === 'reviewer'
            ? 'Слушает дубли, комментирует и предлагает текст.'
            : 'Может править текст, записывать дубли и принимать предложения. Выпуском управляет владелец.'}
        </small>
        <button className="btn primary" disabled={!name.trim() || busy || Boolean(invite)}>
          <UserPlus size={16} /> Создать приглашение
        </button>
      </form>
      {invite && (
        <section className="wf-card">
          <strong>Код для {invite.name}</strong>
          <input
            aria-label="Личный код приглашения"
            value={invite.code}
            readOnly
            autoComplete="off"
            className="mono"
            onFocus={(e) => e.target.select()}
            onClick={(e) => e.currentTarget.select()}
          />
          <small>Код виден один раз. Скопируй его и передай участнику лично.</small>
          <button className="btn" onClick={() => setInvite(undefined)}>
            Скрыть код
          </button>
        </section>
      )}
      <strong>Участники{data ? ' · ' + data.members.length : ''}</strong>
      {error && (
        <p role="alert">
          {error}{' '}
          <button className="btn" onClick={reload}>
            Повторить
          </button>
        </p>
      )}
      {data?.members.map((member) => (
        <div className="wf-between" key={member.id}>
          <div>
            <b>{member.name}</b> · {roles[member.role]}
          </div>
          <button className="btn" disabled={busy} onClick={() => revoke(member)}>
            Отозвать доступ
          </button>
        </div>
      ))}
      {!data?.members.length && !error && (
        <p className="muted">{data ? 'Пока нет активных приглашений.' : 'Загружаем…'}</p>
      )}
    </section>
  )
}
