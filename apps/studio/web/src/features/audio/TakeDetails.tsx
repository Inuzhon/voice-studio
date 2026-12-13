import type { Entry, Take } from '@/shared/types'
import { auditionWord } from './transport'
import { Delivery } from './Delivery'

export const similarity = (cosine: number) =>
  (Math.max(0, cosine) * 100).toLocaleString('ru-RU', { maximumFractionDigits: 1 }) + '%'
export const created = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString('ru-RU', {
    day: '2-digit',
    month: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  })

export function TakeDetails({ take, entry }: { take: Take; entry: Entry }) {
  const { similarity: score, transcript, profile, delivery } = take
  const i = entry.takes.findIndex((t) => t.id === take.id)
  const author = entry.history?.find(
    (h) =>
      h.target === (take.series || take.id) && ['record', 'montage', 'compareImport'].includes(h.kind),
  )?.author.name
  return (
    <section className="take-details">
      <div className="take-title">
        <b>{take.imported?.pack ?? take.source}</b>
        {take.imported && (
          <span
            className="pill"
            title={take.imported.archive + ' · поток ' + take.imported.stream}
          >
            Импорт
          </span>
        )}
        {entry.ranks?.[i] != null && (
          <span className="mono" title="Слова до 40, тембр до 25, подача до 25, темп до 10">
            {entry.ranks[i]} / 100
          </span>
        )}
      </div>
      <p>{take.draft.text}</p>
      <div className="take-meta">
        {author && author + ' · '}
        {created(take.created)} · {take.ratio.toFixed(2)}× · {take.gain.toFixed(1)} дБ · {take.offset}{' '}
        мс
      </div>
      {score && (
        <div className="take-detail-score">
          <div className="take-title">
            <span>Сходство тембра</span>
            <strong>{similarity(score.cosine)}</strong>
          </div>
          <progress value={Math.max(0, score.cosine)} max={1} />
          <div className="take-meta">
            WeSpeaker {score.cosine.toFixed(3)} · MECT-B2 {score.second?.toFixed(3) ?? '—'}
          </div>
          {score.active_ms < 2000 && (
            <small className="warn">Меньше 2 с речи. Проверь тембр на слух.</small>
          )}
        </div>
      )}
      {profile && (
        <div className="take-detail-score">
          <b>
            {profile.name} · {profile.percent}%
          </b>{' '}
          по профилю из {profile.samples} записей
          {profile.calibrated != null && <div>После калибровки · {profile.calibrated}%</div>}
          {profile.nearest && (
            <div>
              Отрыв от «{profile.nearest}» · {profile.margin} п. п.
            </div>
          )}
          {profile.warning && <small className="warn">{profile.warning}</small>}
        </div>
      )}
      {transcript && (
        <div className="take-detail-score">
          <span className={transcript.exact ? 'good' : 'warn'}>
            {transcript.exact ? 'Слова совпали' : 'Проверь слова на слух'} · {transcript.model}
          </span>
          <div className="take-words">
            {transcript.words.length
              ? transcript.words.map((word, index) => (
                  <button
                    key={index}
                    title={word.start.toFixed(2) + '–' + word.end.toFixed(2) + ' с'}
                    onClick={() => auditionWord(take.id, word.start)}
                  >
                    {word.text}
                  </button>
                ))
              : transcript.text}
          </div>
        </div>
      )}
      {delivery && <Delivery delivery={delivery} takeId={take.id} />}
    </section>
  )
}
