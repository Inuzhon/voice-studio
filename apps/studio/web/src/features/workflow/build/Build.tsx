import { useCallback, useState } from 'react'
import { Package, ShieldCheck } from 'lucide-react'
import { api } from '@/shared/api'
import { useStudio } from '@/app/store'
import { useQuery } from '../shared/useQuery'
import { timestamp, useTask } from '../shared/useTask'
import { buildRequest, destination, formats, sources, spaceHint, type Format } from './formats'

export function Build() {
  const { busy, run } = useTask()
  const [selected, setSelected] = useState('0')
  const [format, setFormat] = useState<Format>(() =>
    useStudio.getState().info?.runtime === 'VIctory' ? 'victory' : 'vodka',
  )
  const [confirmed, setConfirmed] = useState(false)
  const { data, error, reload } = useQuery(
    useCallback(async () => {
      const studio = useStudio.getState()
      await studio.save()
      const [saved, info] = await Promise.all([
        api<Record<string, string>>('exports'),
        api<{ packages: Record<string, number>; free: number }>('info'),
      ])
      return { inputs: sources(info.packages, saved), free: info.free }
    }, []),
  )
  if (error)
    return (
      <p role="alert">
        {error}{' '}
        <button className="btn" onClick={reload}>
          Повторить
        </button>
      </p>
    )
  if (!data) return <p role="status">Проверяем источники…</p>
  const item = data.inputs[Number(selected)]
  if (!item)
    return (
      <p>Пока нет принятых дублей или предыдущих сборок. Выбери дубль и нажми «Принять в пакет».</p>
    )
  const build = (full: boolean) =>
    run(async () => {
      if (full && !confirmed) return
      await api('build', buildRequest(item, format, full))
      const studio = useStudio.getState()
      if (studio.dialog === 'build') studio.setDialog('jobs')
      await studio.refresh()
    })
  return (
    <div className="wf-list">
      <label className="wf-field">
        Источник
        <select
          value={selected}
          disabled={busy}
          onChange={(event) => {
            setSelected(event.target.value)
            setConfirmed(false)
          }}
        >
          {data.inputs.map((source, i) => (
            <option key={i} value={i}>
              {source.previous
                ? timestamp(Number(source.previous.split('-')[0])) +
                  ' · ' +
                  source.archive +
                  ' · ' +
                  source.previous.slice(-8)
                : 'Принятые · ' + source.archive + ' · ' + source.count + ' шт.'}
            </option>
          ))}
        </select>
      </label>
      {item.previous ? (
        <p className="muted">
          Используется предыдущая сборка. Последние правки проекта сюда не войдут.
        </p>
      ) : (
        <button className="btn" onClick={() => build(false)} disabled={busy}>
          <ShieldCheck size={16} /> Проверить AWC без копии RPF
        </button>
      )}
      <label className="wf-field">
        Формат
        <select
          value={format}
          disabled={busy}
          onChange={(event) => {
            setFormat(event.target.value as Format)
            setConfirmed(false)
          }}
        >
          {formats.map((f) => (
            <option key={f.key} value={f.key}>
              {f.label}
            </option>
          ))}
        </select>
      </label>
      <section className="wf-card">
        <code>{destination(format, item.archive)}</code>
        <p>{formats.find((f) => f.key === format)?.install}</p>
        <small>
          {spaceHint(format, item)} Свободно {(data.free / 2 ** 30).toFixed(1)} ГиБ.
        </small>
      </section>
      <label className="wf-check">
        <input
          type="checkbox"
          checked={confirmed}
          disabled={busy}
          onChange={(e) => setConfirmed(e.target.checked)}
        />
        Создать отдельный пакет в exports. Исходные архивы останутся без изменений.
      </label>
      <button className="btn primary" disabled={!confirmed || busy} onClick={() => build(true)}>
        <Package size={16} /> Собрать и проверить пакет
      </button>
    </div>
  )
}
