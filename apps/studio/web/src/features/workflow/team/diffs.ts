import type { Change, Draft } from '@/shared/types'

export const roles: Record<string, string> = {
  owner: 'Владелец',
  editor: 'Редактор',
  reviewer: 'Рецензент',
}
export const labels: Record<string, string> = {
  edit: 'Правка',
  comment: 'Комментарий',
  suggest: 'Предложение',
  conflict: 'Параллельная правка',
  accept: 'Принято',
  reject: 'Отклонено',
  choose: 'Выбор в пакет',
  record: 'Запись дубля',
  montage: 'Монтаж',
  fragment: 'Генерация фрагмента',
  importPart: 'Импорт вставки',
  recognize: 'Проверка слов',
  voice: 'Новый образец',
  compareImport: 'Из сравнения',
  trashTake: 'Дубль в корзине',
  restoreTake: 'Дубль восстановлен',
  hide: 'Скрытие реплики',
  voiceReference: 'Эталон голоса',
}

const fields: Record<keyof Draft, string> = {
  text: 'Текст',
  actor: 'Персонаж',
  notes: 'Заметка',
  style: 'VoxCPM2',
  zonos_style: 'ZONOS3-Mini',
  star: 'Избранное',
}
const display = (value: string | boolean | undefined) =>
  typeof value === 'boolean' ? (value ? 'Да' : 'Нет') : value || '—'

export function changedFields(event: Change, current?: Draft) {
  const draft = event.draft
  if (!draft) return []
  const before = current ?? event.previous
  return (Object.keys(fields) as (keyof Draft)[])
    .filter((key) => (event.kind !== 'suggest' || key === 'text') && draft[key] !== before?.[key])
    .map((key) => ({
      key,
      label: fields[key],
      previous: display(before?.[key]),
      next: display(draft[key]),
      unchanged: before?.[key] === event.previous?.[key],
    }))
}
