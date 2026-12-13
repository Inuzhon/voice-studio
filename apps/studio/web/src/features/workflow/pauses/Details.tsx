import { ArrowUpRight, Check, Minus } from 'lucide-react'
import { goToLine, useTask } from '../shared/useTask'
import { kinds, ms, percent, statuses, type PauseRow } from './report'
import { Playback } from './Playback'

function Checks({ row }: { row: PauseRow }) {
  const hasText = row.text?.trim()
  const measures = [
    ['Звук в паузах', ms(row.lossMs), ms(row.afterLossMs)],
    ['Звук вне пауз', percent(row.pauseScore), percent(row.afterPauseScore)],
    ['Совпадение слов', percent(row.wordScore), percent(row.afterScore)],
    ['Слова в режиме «Как в игре»', percent(row.gameScore), percent(row.afterGameScore)],
  ]
  const transcripts = [
    ['До', row.before],
    ['До · как в игре', row.beforeGame],
    ['После', row.after],
    ['После · как в игре', row.afterGame],
  ]
  return (
    <section className="pause-checks" aria-label="Результаты проверок">
      <table>
        <thead>
          <tr>
            <th>Сравнение</th>
            <th>До</th>
            {row.hash && <th>После</th>}
          </tr>
        </thead>
        <tbody>
          {measures.map(([title, before, after]) => (
            <tr key={title}>
              <th scope="row">{title}</th>
              <td>{before}</td>
              {row.hash && <td>{after}</td>}
            </tr>
          ))}
        </tbody>
      </table>
      <div className="wf-actions">
        <small>{row.hash ? 'После монтажа' : 'Исходный дубль'}</small>
        <span title="Сходство с голосом в оригинале по WeSpeaker">
          Голос <b>{percent(row.voiceScore)}</b>
        </span>
        <span title="Близость эмоций к оригиналу по emotion2vec+">
          Эмоции <b>{percent(row.emotionScore)}</b>
        </span>
        {row.hash && row.speed != null && (
          <span>
            Темп <b>{row.speed.toLocaleString('ru-RU', { maximumFractionDigits: 2 })}×</b>
          </span>
        )}
      </div>
      <small>
        {hasText
          ? 'Слова, распознанные GigaAM, сверяются с русским текстом.'
          : 'Нет текста. Слова сравниваются с распознанным дублем до монтажа.'}{' '}
        Прочерк означает, что оценки нет.
      </small>
      {transcripts.some(([, text]) => text != null) && (
        <details>
          <summary>Что услышал GigaAM</summary>
          {transcripts.map(
            ([label, text]) =>
              text != null && (
                <p key={label}>
                  <small>{label}</small> {text || 'Слов не распознано'}
                </p>
              ),
          )}
        </details>
      )}
    </section>
  )
}

export function Details({ row, run }: { row: PauseRow; run: string }) {
  const { busy, run: task } = useTask()
  const neighbours = row.neighbours ?? []
  const missing = neighbours.filter((n) => !n.dubbed).length
  return (
    <article aria-label="Выбранная реплика" className="pause-detail">
      <div className="wf-between">
        <div>
          <strong>{row.speaker || kinds[row.kind] || row.kind}</strong>
          <small className="mono">{row.label || row.id}</small>
        </div>
        {row.kind !== 'scene' && (
          <button className="btn" disabled={busy} onClick={() => task(() => goToLine(row.id))}>
            Открыть реплику <ArrowUpRight size={14} />
          </button>
        )}
      </div>
      {row.text && <p className="pause-script">{row.text}</p>}
      <p className="pause-verdict">
        <strong data-status={row.status}>{statuses[row.status]}</strong>
        {row.reason && ' · ' + row.reason}
      </p>
      <Playback run={run} row={row} />
      <Checks row={row} />
      {neighbours.length > 0 && (
        <details>
          <summary>
            Соседние реплики · {neighbours.length}{' '}
            <span className={missing ? 'warn' : 'good'}>
              {missing ? 'Без дубля · ' + missing : 'Все озвучены'}
            </span>
          </summary>
          <small>
            Реплики подобраны по соседним номерам в метках. В игре порядок может отличаться.
          </small>
          {neighbours.map((n) => (
            <div className="wf-between" key={n.id}>
              <span className={'row ' + (n.dubbed ? 'good' : 'warn')}>
                {n.dubbed ? <Check size={14} /> : <Minus size={14} />}
                {n.dubbed ? 'Есть дубль' : 'Без дубля'}
              </span>
              <button className="btn mono" disabled={busy} onClick={() => task(() => goToLine(n.id))}>
                {n.label || n.id} <ArrowUpRight size={14} />
              </button>
            </div>
          ))}
        </details>
      )}
    </article>
  )
}
