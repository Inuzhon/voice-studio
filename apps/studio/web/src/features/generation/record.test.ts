import { afterEach, describe, expect, it, vi } from 'vitest'
import { api } from '@/shared/api'
import { useStudio } from '@/app/store'
import { eleven, consentText } from './catalog'
import { requests, submit, type Plan } from './record'

const refresh = vi.hoisted(() => vi.fn(async () => {}))
vi.mock('@/shared/api', () => ({ api: vi.fn() }))
vi.mock('@/app/store', () => ({ useStudio: { getState: () => ({ refresh }) }, notice: vi.fn() }))

const line = {
  id: 'a',
  draft: { text: 'Привет!', style: '', zonos_style: '', actor: '', notes: '', star: false },
}
const casting = { rounds: 3, target: 80, voice_min: 70 }
const plan: Plan = {
  lines: [line],
  engines: ['Qwen3-TTS', eleven],
  casting: null,
  cloud: { provider: eleven, voice: ' Anna ', model: 'eleven_v3', format: 'mp3' },
  settings: { fit: true, normalize: true, trim: false, offset: 0, gain: 0 },
  reference: 'profile:anna',
  tags: new Map([['a', 'angry']]),
}

afterEach(() => {
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

describe('подготовка дублей', () => {
  it('применяет подачу только к Eleven v4 и убирает тег при выборе режима без подсказки', () => {
    const cloud = { ...plan.cloud!, model: 'eleven_v4', preset: 'plain' }
    expect(requests({ ...plan, cloud })[1]).toMatchObject({
      emotionTag: '',
      cloud: { tuning: { stability: 50, similarity: 95 } },
    })
    expect(requests({ ...plan, cloud: { ...cloud, preset: 'steady' } })[1]).toMatchObject({
      emotionTag: 'angry',
      cloud: { tuning: { stability: 75, similarity: 95 } },
    })
    expect(requests({ ...plan, cloud: { ...cloud, model: 'eleven_v3' } })[1].cloud).not.toHaveProperty(
      'tuning',
    )
  })
  it('применяет тег к подходящей модели ElevenLabs без изменения черновика', () => {
    const [local, remote] = requests(plan)
    expect(local).not.toHaveProperty('cloud')
    expect(local).not.toHaveProperty('confirmed')
    expect(local).not.toHaveProperty('emotionTag')
    expect(remote).toMatchObject({ confirmed: true, emotionTag: 'angry', cloud: { voice: 'Anna' } })
    expect(remote.draft.text).toBe('Привет!')
    const legacy = requests({ ...plan, cloud: { ...plan.cloud!, model: 'eleven_multilingual_v2' } })
    expect(legacy[1].emotionTag).toBe('')
  })
  it('отклоняет повторы платной генерации и создаёт одно задание на реплику для локального отбора', () => {
    expect(() => requests({ ...plan, casting })).toThrow('повторы')
    const engines = ['Qwen3-TTS', 'VoxCPM2']
    const local = { ...plan, cloud: null, engines, casting }
    expect(requests(local)).toMatchObject([{ casting: { ...casting, engines } }])
    expect(() => requests({ ...local, casting: { ...casting, rounds: 7 } })).toThrow('повторов')
  })
  it('учитывает число моделей в лимите очереди', () => {
    const lines = Array.from({ length: 51 }, (_, i) => ({ ...line, id: String(i) }))
    expect(() => requests({ ...plan, lines })).toThrow('100')
    expect(requests({ ...plan, lines: lines.slice(1) })).toHaveLength(100)
  })
  it('отменяет всю серию до первого запроса при отказе от оплаты', async () => {
    const confirm = vi.fn(() => false)
    vi.stubGlobal('window', { confirm })
    expect(await submit(plan)).toBe(false)
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('[angry] Привет!'))
    expect(api).not.toHaveBeenCalled()
  })
  it('учитывает уже принятые задания при ошибке без обработчика прогресса', async () => {
    vi.mocked(api).mockResolvedValueOnce({}).mockRejectedValueOnce(Error('Сбой'))
    await expect(submit({ ...plan, cloud: null, engines: ['Qwen3-TTS', 'VoxCPM2'] })).rejects.toThrow(
      '1 из 2',
    )
    expect(useStudio.getState().refresh).toHaveBeenCalledOnce()
  })
  it('учитывает длину текста с тегом и считает символы Unicode', () => {
    expect(consentText(plan.cloud!, ['Ж🎤'])).toContain('символов — 2')
    expect(() => consentText(plan.cloud!, ['[angry] ' + 'а'.repeat(5000)])).toThrow('5000')
  })
})
