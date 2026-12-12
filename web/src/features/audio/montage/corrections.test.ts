import { test, assert } from 'vitest'
import { voiceCorrections as corrections } from './corrections'
const run = (a: string, b: string) =>
  corrections(
    a.split(' ').map((text) => ({ text })),
    b,
  )
test('punctuation, case, hyphen and ё', () => {
  assert.deepEqual(run('елки-палки да', 'Ёлки-палки! Да?'), [])
  assert.deepEqual(run('', 'Ага'), [])
})
test('several errors preserve word indices and correct text', () => {
  assert.deepEqual(run('мы поедем в парк сейчас сейчас', 'Мы пойдём в парк сейчас!'), [
    { start: 1, end: 2, before: 'поедем', after: 'пойдём', missing: false },
    { start: 5, end: 6, before: 'сейчас', after: '', missing: false },
  ])
})
test('missing tokens borrow a neighbour, including on both ends', () => {
  assert.deepEqual(
    run('да я поняла', 'Ну да и я поняла тебя').map((v) => [v.start, v.end, v.after, v.missing]),
    [
      [0, 1, 'Ну да', true],
      [1, 2, 'и я', true],
      [2, 3, 'поняла тебя', true],
    ],
  )
})
test('different counts and compound word boundaries', () => {
  assert.deepEqual(run('так-то хорошо', 'так же хорошо')[0], {
    start: 0,
    end: 1,
    before: 'так-то',
    after: 'так же',
    missing: false,
  })
  assert.equal(run('ну да', 'Вот это да!')[0].after, 'Вот это')
})
