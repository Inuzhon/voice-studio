import { useState } from 'react'
import { api, message } from '@/shared/api'
import { useStudio, notice } from '@/app/store'
import { download } from './waveform'

export function useTakeActions() {
  const [busy, setBusy] = useState(false)
  const line = useStudio((s) => s.row)
  const take = useStudio((s) => s.take)
  const id = line?.id
  async function run(work: () => Promise<void>) {
    if (!id || busy) return
    setBusy(true)
    try {
      await work()
    } catch (e) {
      notice(message(e), true)
    } finally {
      setBusy(false)
    }
  }
  async function current() {
    await useStudio.getState().save()
    const st = useStudio.getState()
    if (st.row?.id !== id || st.entry?.conflict) throw Error('Перед продолжением обнови реплику')
    return st
  }
  const choose = () =>
    run(async () => {
      if (!take) return
      const state = await current()
      const next = state.entry?.selected === take.id ? '' : take.id
      await api('choose', { id, take: next })
      await state.refresh()
      notice(
        next ? 'Дубль принят в пакет' : 'Дубль снят из пакета. Подмена в игре управляется отдельно',
      )
    })
  const move = (target: string, restore: boolean) =>
    run(async () => {
      const state = await current()
      if (
        !restore &&
        !confirm(
          'Переместить выбранный дубль в корзину? Его можно восстановить. Опубликованная копия останется в игре.',
        )
      )
        return
      await api(restore ? 'restoreTake' : 'trashTake', { id, take: target })
      await state.refresh()
      if (restore && useStudio.getState().row?.id === id) state.setTake(target)
      notice(restore ? 'Дубль восстановлен' : 'Дубль в корзине этой реплики')
    })
  const raw = () =>
    run(async () => {
      if (!take || !line) return
      const blob = await api<Blob>('audio', { id, take: take.id, raw: true })
      const url = URL.createObjectURL(blob)
      download(url, line.wave + '-' + take.id.slice(0, 8) + '-raw.wav')
      setTimeout(() => URL.revokeObjectURL(url), 2000)
    })
  const recognize = () =>
    run(async () => {
      if (!take) return
      await api('recognize', { id, take: take.id })
      notice('Проверка GigaAM добавлена в очередь')
      await useStudio.getState().refresh()
    })
  const upload = (file: File) =>
    run(async () => {
      if (!/\.wav$/i.test(file.name) || !file.size || file.size > 63 * 1024 * 1024)
        throw Error('Выбери WAV до 63 МиБ')
      const state = await current()
      await api(
        'record',
        { id, engine: 'WAV', draft: state.draft, settings: state.settings, reference: '' },
        file,
      )
      notice('Импорт WAV добавлен в очередь')
      await state.refresh()
    })
  return { busy, choose, move, raw, recognize, upload }
}
