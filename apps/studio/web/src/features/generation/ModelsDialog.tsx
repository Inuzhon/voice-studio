import { useEffect, useState } from 'react'
import { Download, ShieldCheck } from 'lucide-react'
import { useStudio, notice } from '@/app/store'
import { api } from '@/shared/api'
import { Modal } from '@/shared/ui'
import { errorText, useTask } from './hooks'

interface Asset {
  id: string
  name: string
  needed: number
  runtime: string
  canSetup: boolean
  source: string
  guide: string
}
interface Library {
  native?: boolean
  free: number
  items: Asset[]
  job?: { id: string; active: boolean; error: boolean; message: string; total: number; done: number }
}
const size = (n: number) =>
  n >= 2 ** 30 ? (n / 2 ** 30).toFixed(2) + ' ГиБ' : (n / 2 ** 20).toFixed(1) + ' МиБ'

export function ModelsDialog({ close }: { close: () => void }) {
  const [data, setData] = useState<Library>()
  const { busy, run } = useTask()
  const job = data?.job
  const locked = busy || job?.active
  useEffect(() => {
    let current = true
    if (data && !data.job?.active) return
    const timer = setTimeout(
      async () => {
        try {
          const result = await api<Library>('models')
          if (!current) return
          setData(result)
          if (data?.job?.active && !result.job?.active) await useStudio.getState().refresh()
        } catch (e) {
          if (current) notice(errorText(e), true)
        }
      },
      data ? 900 : 0,
    )
    return () => {
      current = false
      clearTimeout(timer)
    }
  }, [data])
  const start = (item: Asset, action: 'runtime' | 'install' | 'verify') =>
    run(async () => {
      if (
        action === 'install' &&
        !confirm(
          item.name +
            ' · ' +
            size(item.needed) +
            '\n' +
            item.source +
            '\nСкачать недостающие файлы и проверить SHA-256?',
        )
      )
        return
      if (
        action === 'runtime' &&
        !confirm(
          'Установить окружение ' +
            item.name +
            '? uv загрузит Python 3.12, PyTorch для CPU и пакеты из PyPI, PyTorch и GitHub. Нужно от 6 ГиБ.',
        )
      )
        return
      const result = await api<Library>('models', { action, id: item.id, confirmed: true })
      setData(result)
      if (!result.job?.active) await useStudio.getState().refresh()
    })
  return (
    <Modal title="Локальные модели" onClose={close}>
      <div className="gen gen-stack">
        <small>
          {data
            ? 'Свободно ' +
              size(data.free) +
              '. Размеры указаны без окружений. Для облачной записи локальный синтез необязателен.'
            : 'Проверяем файлы…'}
        </small>
        {job && (
          <section aria-live="polite" className="gen-card">
            <b>{data?.items.find((i) => i.id === job.id)?.name}</b>
            <span className={job.error ? 'warn' : ''}>{job.message}</span>
            {job.active && <progress value={job.total ? job.done : undefined} max={job.total || 1} />}
            {job.active && job.total > 0 && (
              <small>
                {size(job.done)} из {size(job.total)}
              </small>
            )}
          </section>
        )}
        {data?.items.map((m) => (
          <section className="gen-card" key={m.id}>
            <div className="gen-between">
              <b>{m.name}</b>
              {!m.needed && !m.runtime && <span className="good">Установлено</span>}
            </div>
            {m.runtime && <small>{m.runtime}</small>}
            <div className="gen-inline">
              {m.needed ? (
                <button className="btn" disabled={locked} onClick={() => start(m, 'install')}>
                  <Download size={14} />
                  Скачать · {size(m.needed)}
                </button>
              ) : (
                <button className="btn" disabled={locked} onClick={() => start(m, 'verify')}>
                  <ShieldCheck size={14} />
                  Проверить SHA-256
                </button>
              )}
              {m.canSetup && (
                <button className="btn" disabled={locked} onClick={() => start(m, 'runtime')}>
                  Установить окружение
                </button>
              )}
            </div>
          </section>
        ))}
        <small>
          {data?.native
            ? 'Модели работают через Rust. Для обработки звука нужен FFmpeg.'
            : 'Для обработки звука нужен FFmpeg. Для установки Python нужен uv.'}{' '}
          Загрузки продолжатся, пока студия запущена.
        </small>
      </div>
    </Modal>
  )
}
