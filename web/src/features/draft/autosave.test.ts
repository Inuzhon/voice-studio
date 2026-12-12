import { afterEach, expect, it, vi } from 'vitest'
import { api } from '@/shared/api'
import { useStudio } from '@/app/store'
import type { Entry, Line } from '@/shared/types'

vi.mock('@/shared/api', () => ({ api: vi.fn() }))

const initial = useStudio.getInitialState()

function editor() {
  useStudio.setState({
    ...initial,
    row: { id: 'line' } as Line,
    entry: { draft: initial.draft, revision: 'one', history: [], takes: [] } as unknown as Entry,
  })
  return useStudio.getState()
}

afterEach(() => {
  useStudio.setState(initial)
  vi.resetAllMocks()
})

it('правка во время отправки сохраняется поверх подтверждённой версии', async () => {
  const { patchDraft, save } = editor()
  let resolve!: (value: { revision: string }) => void
  const pending = new Promise<{ revision: string }>((done) => {
    resolve = done
  })
  const send = vi.mocked(api)
  send.mockReturnValueOnce(pending).mockResolvedValueOnce({ revision: 'three' })
  patchDraft({ text: 'Начало' })
  const saved = save()
  patchDraft({ text: 'Начало разговора' })
  expect(save()).toBe(saved)
  expect(send).toHaveBeenCalledOnce()
  resolve({ revision: 'two' })
  await saved
  expect(send).toHaveBeenCalledTimes(2)
  expect(send).toHaveBeenLastCalledWith(
    'save',
    expect.objectContaining({
      base: 'two',
      draft: expect.objectContaining({ text: 'Начало разговора' }),
    }),
  )
  expect(useStudio.getState()).toMatchObject({
    dirty: false,
    saving: false,
    entry: { revision: 'three' },
  })
})

it('после обрыва связи текст остаётся в редакторе и допускает повторную отправку', async () => {
  const { patchDraft, save } = editor()
  vi.mocked(api)
    .mockRejectedValueOnce(new Error('Связь потеряна'))
    .mockResolvedValueOnce({ revision: 'two' })
  patchDraft({ text: 'До встречи' })
  await expect(save()).rejects.toThrow('Связь потеряна')
  expect(useStudio.getState()).toMatchObject({
    dirty: true,
    saving: false,
    draft: { text: 'До встречи' },
  })
  await save()
  expect(useStudio.getState()).toMatchObject({ dirty: false, entry: { revision: 'two' } })
})
