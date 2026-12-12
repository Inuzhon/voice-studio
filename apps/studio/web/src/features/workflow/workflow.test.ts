import { describe, expect, it } from 'vitest'
import type { Change, Draft } from '@/shared/types'
import { buildRequest, destination, sources } from './build/formats'
import { preferred } from './comparison/policy'
import { canPublish, type LiveStatus } from './live/types'
import { changedFields } from './team/diffs'

describe('Публикация и сборка', () => {
  it('не передаёт поле previous в запрос для текущих дублей и исключает пустые архивы', () => {
    const [item, old] = sources({ 'audio.rpf': 3, 'empty.rpf': 0 }, { '120-abc': 'test/archive.rpf' })
    expect(buildRequest(item, 'overlay', false)).not.toHaveProperty('previous')
    expect(buildRequest(old, 'portable', true).previous).toBe('120-abc')
    expect(() => buildRequest(old, 'portable', false)).toThrow()
    expect(destination('vise', old.archive)).toBe('mods/g/test/archive.rpf')
    expect(destination('victory', old.archive)).toBe('model.json + archive.rpf')
    expect(destination('vodka', old.archive)).toBe('model.json + archive.rpf')
  })
  it('разрешает подмену только при совпадении принятой версии с выбранным дублем', () => {
    const state: LiveStatus = {
      watching: true,
      tracked: 8,
      published: 0,
      active: null,
      revision: 'r',
      selected: 'x',
      indexed: true,
      last: null,
      marked: null,
      eventError: false,
    }
    expect(canPublish(state, true, 'x')).toBe(true)
    expect(canPublish(state, true, 'y')).toBe(false)
    expect(canPublish(state, false, 'x')).toBe(false)
    expect(canPublish({ ...state, selected: null }, true)).toBe(false)
  })
})

describe('Принятие правок', () => {
  const base: Draft = {
    text: 'Привет!',
    actor: 'Люсия',
    style: '',
    zonos_style: '',
    notes: '',
    star: false,
  }
  const event: Change = {
    id: 'a',
    kind: 'conflict',
    target: '',
    note: '',
    author: { id: 'b', name: 'Б', role: 'editor' },
    time: 12,
    previous: base,
    draft: { ...base, text: 'Привет, как ты?', star: true },
  }
  it('не включает изменённое коллегой поле в автоматический выбор', () => {
    expect(
      changedFields(event, { ...base, text: 'Привет, привет!' }).map((x) => [x.key, x.unchanged]),
    ).toEqual([
      ['text', false],
      ['star', true],
    ])
  })
  it('учитывает только текст в предложении рецензента', () => {
    expect(changedFields({ ...event, kind: 'suggest' }, base).map((x) => x.key)).toEqual(['text'])
  })
})

it('не отдаёт приоритет дублю с ошибкой, чужим голосом или чрезмерным ускорением', () => {
  const clip = {
    mode: 'vox/fixed',
    margin: 0.5,
    fit_ok: true,
    errors: 0,
    fit: { ratio: 1.25, heard: 'да' },
  }
  expect(preferred(clip, 'other')).toBe('vox/fixed')
  for (const patch of [
    { errors: 1 },
    { margin: 0 },
    { fit_ok: false },
    { fit: null },
    { fit: { ...clip.fit, ratio: 1.26 } },
  ]) {
    expect(preferred({ ...clip, ...patch }, 'other')).toBe('other')
  }
})
