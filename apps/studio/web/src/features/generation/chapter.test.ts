import { afterEach, describe, expect, it, vi } from 'vitest'
import { api } from '@/shared/api'
import { readyToRecord } from './record'
import { chapterRequest, confirmChapter, planChapter } from './chapter'

vi.mock('@/shared/api', () => ({ api: vi.fn() }))
vi.mock('./record', () => ({ readyToRecord: vi.fn() }))

const settings = { trim: false, fit: true, normalize: true, gain: 0, offset: 0 }
const options = {
  chapter: 1,
  limit: 10,
  inferred: false,
  emotion: true,
  actor: '  ',
  reference: 'profile:lucia',
}
const casting = { engines: ['ZONOS3-Mini'], rounds: 3, target: 80, voice_min: 35 }
const request = chapterRequest(options, casting, settings)
const preview = { digest: 'abc', count: 10, variants: 30, preview: [] }

afterEach(() => {
  vi.resetAllMocks()
  vi.unstubAllGlobals()
})

describe('кастинг по главе', () => {
  it('всем ролям оставляет оригиналы, а выбранный профиль применяет только к одной роли', () => {
    expect(request).toMatchObject({ actor: '', reference: 'original', emotion: true })
    const role = { ...options, actor: '  Люсия ' }
    expect(chapterRequest(role, { ...casting, engines: ['Qwen3-TTS'] }, settings)).toMatchObject({
      actor: 'Люсия',
      reference: 'profile:lucia',
      emotion: false,
    })
    expect(chapterRequest({ ...role, reference: '' }, casting, settings).reference).toBe('original')
  })

  it('сначала сохраняет строку, затем запрашивает план без запуска', async () => {
    const info = { team: { me: { role: 'owner' } }, models: { 'ZONOS3-Mini': 'OK' } }
    vi.mocked(readyToRecord).mockResolvedValue({ info, settings } as unknown as Awaited<
      ReturnType<typeof readyToRecord>
    >)
    vi.mocked(api).mockResolvedValue(preview)
    expect(await planChapter('line', request)).toEqual(preview)
    expect(readyToRecord).toHaveBeenCalledWith('line')
    expect(api).toHaveBeenCalledExactlyOnceWith('chapterPlan', { request })
    info.team.me.role = 'editor'
    await expect(planChapter('line', request)).rejects.toThrow('владельцу')
    info.team.me.role = 'owner'
    await expect(
      planChapter('line', { ...request, casting: { ...casting, engines: ['ElevenLabs'] } }),
    ).rejects.toThrow('локальные')
    expect(api).toHaveBeenCalledTimes(1)
  })

  it('передаёт подтверждённый план с контрольной суммой и не запускает пустую главу', async () => {
    const confirm = vi.fn(() => false)
    vi.stubGlobal('window', { confirm })
    expect(await confirmChapter(request, { ...preview, count: 0 })).toBe(false)
    expect(confirm).not.toHaveBeenCalled()
    expect(await confirmChapter(request, preview)).toBe(false)
    expect(api).not.toHaveBeenCalled()
    confirm.mockReturnValue(true)
    expect(await confirmChapter(request, preview)).toBe(true)
    expect(api).toHaveBeenCalledExactlyOnceWith('chapterRun', { request, digest: preview.digest })
  })
})
