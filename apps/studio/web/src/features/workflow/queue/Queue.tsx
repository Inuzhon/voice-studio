import { ArrowUpRight, FolderOpen, StopCircle } from 'lucide-react'
import { useStudio } from '@/app/store'
import { api } from '@/shared/api'
import { goToLine, timestamp, useTask } from '../shared/useTask'

const states: Record<string, string> = {
  waiting: 'В очереди',
  running: 'В работе',
  done: 'Готово',
  failed: 'Ошибка',
  cancelled: 'Отменено',
}

export function Queue() {
  const jobs = useStudio((s) => s.jobs)
  const owner = useStudio((s) => s.info?.team.me.role === 'owner')
  const { busy, run } = useTask()
  if (!jobs.length)
    return (
      <p className="muted">
        В этом сеансе пока нет заданий. Здесь появятся записи, проверки и сборки пакетов.
      </p>
    )
  return (
    <div className="wf-list">
      {jobs.map((job) => {
        const running = job.state === 'running'
        const canCancel = owner && (job.state === 'waiting' || (running && job.stoppable))
        return (
          <article className="wf-card" key={job.key}>
            <div className="wf-between">
              <small>{timestamp(job.created)}</small>
              <span
                className={
                  'pill ' + (job.state === 'done' ? 'good' : job.state === 'failed' ? 'warn' : '')
                }
              >
                {states[job.state] ?? job.state}
              </span>
            </div>
            <strong>{job.title}</strong>
            {owner && job.state === 'waiting' && job.priority != null && (
              <label className="wf-between">
                Приоритет
                <select
                  disabled={busy}
                  value={job.priority}
                  onChange={(e) => {
                    const priority = Number(e.target.value)
                    void run(async () => {
                      await api('priority', { job: job.key, priority })
                      await useStudio.getState().refresh()
                    })
                  }}
                >
                  <option value={1}>Высокий</option>
                  <option value={0}>Обычный</option>
                  <option value={-1}>Фоновый</option>
                </select>
              </label>
            )}
            {job.message && <p>{job.message}</p>}
            {owner && job.path && <code>{job.path}</code>}
            <div className="wf-actions">
              {job.line && (
                <button
                  className="btn"
                  disabled={busy}
                  onClick={() => run(() => goToLine(job.line, job.winner))}
                >
                  {job.winner ? 'К лучшему дублю' : 'К реплике'} <ArrowUpRight size={14} />
                </button>
              )}
              {owner && job.path && (
                <button
                  className="btn"
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      await api('folder', { job: job.key })
                    })
                  }
                >
                  <FolderOpen size={15} /> Открыть папку
                </button>
              )}
              {canCancel && (
                <button
                  className="btn"
                  disabled={busy || job.stop_requested}
                  onClick={() =>
                    run(async () => {
                      await api('cancel', { job: job.key })
                      await useStudio.getState().refresh()
                    })
                  }
                >
                  <StopCircle size={15} />
                  {running
                    ? job.stop_requested
                      ? 'Останавливаем…'
                      : 'После текущей пробы'
                    : 'Отменить'}
                </button>
              )}
            </div>
          </article>
        )
      })}
    </div>
  )
}
