import { expect, test, type Page, type TestInfo } from '@playwright/test'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

const template = '../../../crates/voice-project/examples/radio_lab/listen.html'
const id = (n: number) => n.toString(16).padStart(24, '0')
const pair = {
  id: id(1),
  group: 'center',
  plays: 23,
  ms: 3000,
  ru: 'Всем экипажам. Подозреваемый едет в сторону моста.',
  en: 'All units. Suspect heading for the bridge.',
  parts: [
    { text: 'Всем экипажам.', tone: 'Вызов' },
    { text: 'Подозреваемый едет в сторону моста.', tone: 'Срочно' },
  ],
  joins: [{ ms: 1500, risk: 0.23, gap_ms: 65 }],
  whole: true,
  assembled: true,
  whole_asr: 'всем экипажам подозреваемый едет в сторону моста',
  assembled_asr: 'два слова и повтор',
  whole_wer: 0,
  assembled_wer: 1.25,
  status: 'review',
  reason: 'Послушай переход',
}
const second = {
  ...pair,
  id: id(2),
  group: 'heli',
  plays: 12,
  ru: 'Вижу цель. Поворачивает к шоссе.',
  en: 'Target in sight. Turning towards the road.',
  status: 'ok',
  joins: [
    { ms: 250, risk: 0.1, gap_ms: 10 },
    { ms: 2750, risk: 0.4, gap_ms: -25 },
  ],
  parts: [
    { text: 'Вижу цель.', tone: '' },
    { text: 'Поворачивает', tone: '' },
    { text: 'к шоссе.', tone: '' },
  ],
}
const single = {
  ...pair,
  id: id(3),
  group: 'heli',
  plays: 3,
  ru: 'Принято.',
  en: 'Copy.',
  whole: false,
  status: 'single',
  parts: [{ text: 'Принято.', tone: 'Спокойно' }],
  joins: [],
  whole_wer: null,
  assembled_wer: null,
}
const montage = {
  ...pair,
  id: id(4),
  plays: 4,
  ru: 'Поворачивает на север. Держу его в поле зрения.',
  en: 'Turning north. I still have visual.',
  whole: false,
  status: 'single',
}
const none = {
  ...pair,
  id: id(5),
  plays: 2,
  ru: 'Внимание. Дорога перекрыта.',
  en: 'Attention. Road blocked.',
  whole: false,
  assembled: false,
  status: 'unavailable',
}
const rows = [pair, second, montage, single, none]

// Local uncompressed PCM keeps these tests independent of codecs, an HTTP
// server, production data and the presence of either provider.
function pcm(hz: number) {
  const rate = 48000,
    samples = rate * 3
  const wav = Buffer.alloc(44 + samples * 2)
  wav.write('RIFF', 0)
  wav.writeUInt32LE(wav.length - 8, 4)
  wav.write('WAVEfmt ', 8)
  wav.writeUInt32LE(16, 16)
  wav.writeUInt16LE(1, 20)
  wav.writeUInt16LE(1, 22)
  wav.writeUInt32LE(rate, 24)
  wav.writeUInt32LE(rate * 2, 28)
  wav.writeUInt16LE(2, 32)
  wav.writeUInt16LE(16, 34)
  wav.write('data', 36)
  wav.writeUInt32LE(wav.length - 44, 40)
  for (let i = 0; i < samples; i++)
    wav.writeInt16LE(Math.round(1000 * Math.sin((2 * Math.PI * hz * i) / rate)), 44 + 2 * i)
  return wav
}
async function offline(page: Page) {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  page.on('request', (req) => {
    if (!/^(file|blob|data):/.test(req.url())) errors.push(req.url())
  })
  await page.addInitScript(() => {
    document.addEventListener(
      'loadstart',
      (event) => {
        if (event.target instanceof HTMLAudioElement) event.target.muted = true
      },
      true,
    )
  })
  return errors
}
async function fixture(page: Page, info: TestInfo, entries: unknown[] = rows) {
  const errors = await offline(page)
  for (const [folder, hz] of [
    ['originals', 200],
    ['whole', 300],
    ['assembled', 400],
  ] as const) {
    await mkdir(info.outputPath(folder), { recursive: true })
    for (const r of rows) {
      if ((folder === 'whole' && !r.whole) || (folder === 'assembled' && !r.assembled)) continue
      await writeFile(info.outputPath(folder, r.id + '.wav'), pcm(hz))
    }
  }
  const html = await readFile(template, 'utf8')
  const file = info.outputPath('report', 'index.html')
  await mkdir(info.outputPath('report'), { recursive: true })
  const open = async (revision: string) => {
    const snapshot = JSON.stringify({
      summary: { engine: 'Qwen · CPU', revision, credits: 0 },
      rows: entries,
    }).replaceAll('<', '\\u003c')
    await writeFile(
      file,
      html.replace('/*DATA*/', () => snapshot),
    )
    await page.goto(pathToFileURL(file).href)
  }
  await open('v1')
  return { errors, open }
}

async function playing(page: Page) {
  const active = page
    .locator('audio')
    .evaluateAll((els: HTMLAudioElement[]) =>
      els.filter((el) => !el.paused && el.currentTime > 0).map((el) => el.currentSrc),
    )
  return active
}
async function listen(page: Page, slot: 'O' | 'A' | 'B') {
  await page.locator('#track' + slot).click()
  await expect.poll(async () => (await playing(page)).length).toBe(1)
  return (await playing(page))[0]
}
async function exported(page: Page) {
  const download = page.waitForEvent('download')
  await page.getByRole('button', { name: 'Экспорт оценок' }).click()
  return JSON.parse(await readFile(await (await download).path(), 'utf8'))
}

test('локальный плеер хранит слепой выбор, порядок и отдельные оценки после раскрытия', async ({
  page,
}, info) => {
  const { errors, open } = await fixture(page, info)
  await expect(page.locator('#engine')).toContainText('Qwen')
  await expect(page.locator('#score')).toHaveText('0 из 2')
  await expect(page.locator('#answer')).toBeEmpty()
  await expect(page.locator('#voteA')).toBeDisabled()
  await expect(page.locator('#export')).toBeDisabled()
  const original = await listen(page, 'O')
  expect(original).toContain('/originals/')
  const a = await listen(page, 'A')
  await expect(page.locator('#voteA')).toBeDisabled()
  const b = await listen(page, 'B')
  expect(a).not.toBe(b)
  const winner = a.includes('/whole/') ? 'whole' : 'assembled'
  await expect(page.locator('#voteA')).toBeEnabled()
  await page.keyboard.press('1')
  await expect(page.locator('#score')).toHaveText('1 из 2')
  await expect(page.locator('#voteA')).toHaveAttribute('aria-pressed', 'true')
  await page.keyboard.press('Space')
  await page.screenshot({ path: info.outputPath('blind.png') })
  await page.reload()
  await expect(page.locator('#voteA')).toHaveAttribute('aria-pressed', 'true')
  expect(await listen(page, 'A')).toBe(a)
  expect(await listen(page, 'B')).toBe(b)
  await page.keyboard.press('r')
  await expect(page.locator('#answer')).toContainText('125 %')
  await expect(page.locator('#answer')).toContainText('Пауза 65 мс')
  await expect(page.locator('#answer')).toContainText('Риск 23 %')
  await expect(page.locator('#answer')).toContainText('Послушай переход')
  await page.screenshot({ path: info.outputPath('diagnostics.png'), fullPage: true })
  const first = await exported(page)
  expect(first.revision).toBe('v1')
  expect(first.ratings).toEqual([
    expect.objectContaining({ id: pair.id, pick: 'A', winner, blind: true, A: winner }),
  ])
  await page.keyboard.press('3')
  expect((await exported(page)).ratings[0]).toMatchObject({ pick: 'tie', winner: 'tie', blind: false })
  await page.getByRole('button', { name: 'Снять оценку' }).click()
  await expect(page.locator('#export')).toBeDisabled()
  await page.keyboard.press('2')
  await expect(page.locator('#score')).toHaveText('1 из 2')
  await open('v2')
  await expect(page.locator('#score')).toHaveText('0 из 2')
  expect(errors).toEqual([])
})

test('три подачи доступны только после раскрытия и проигрываются целиком вне голосования', async ({
  page,
}, info) => {
  const tones = ['calm', 'serious', 'urgent']
  const requests: string[] = []
  page.on('request', (req) => {
    if (req.url().includes('/tones/')) requests.push(req.url())
  })
  for (const [i, tone] of tones.entries()) {
    await mkdir(info.outputPath('tones', tone), { recursive: true })
    await writeFile(info.outputPath('tones', tone, pair.id + '.wav'), pcm(500 + i * 100))
  }
  const { errors } = await fixture(page, info, [
    {
      ...pair,
      tones: ['../bad', 'calm', ...tones],
      parts: pair.parts.map((p, i) => ({ ...p, tone: tones[i] })),
    },
    { ...single, tones: ['urgent'] },
  ])
  await expect(page.locator('#tonePanel')).toBeHidden()
  await expect(page.locator('#toneTracks')).toBeEmpty()
  await listen(page, 'A')
  await page.locator('[data-join="0"]').click()
  await expect(page.locator('#range')).toBeVisible()
  expect(requests).toEqual([])
  await page.locator('#reveal').click()
  await expect(page.locator('#answer')).toContainText('Серьёзно')
  await expect(page.locator('#toneTracks button')).toHaveCount(3)
  for (const tone of tones) {
    await page.locator('#tone-' + tone).click()
    await expect
      .poll(async () => (await playing(page)).map((u) => u.includes('/tones/' + tone + '/')))
      .toEqual([true])
    await expect(page.locator('#segments')).toBeHidden()
    await expect(page.locator('#range')).toBeHidden()
  }
  await expect(page.locator('#voteB')).toBeDisabled()
  await page.screenshot({ path: info.outputPath('tones.png'), fullPage: true })
  await page.locator('#reveal').click()
  await expect.poll(() => playing(page)).toHaveLength(0)
  await expect(page.locator('audio')).toHaveCount(3)
  await expect(page.locator('#toneTracks')).toBeEmpty()
  await expect(page.locator('#segments')).toBeVisible()
  await page.locator('#next').click()
  await page.locator('#reveal').click()
  await expect(page.locator('#problem')).toContainText('Срочно')
  await expect(page.locator('#tone-urgent')).toBeDisabled()
  expect(await listen(page, 'B')).toContain('/assembled/')
  expect(errors).toEqual([])
})

test('фильтры учитывают скорость монтажа, ошибки слов и отсутствие измерений', async ({
  page,
}, info) => {
  const { errors } = await fixture(page, info, [
    {
      ...pair,
      assembled_wer: 0,
      assembled_metrics: { speed: 1.25, cosine: 0.36, peak: -4.3, timing: 0.88, contour: 0.56 },
      whole_metrics: { speed: 1.6, cosine: null, peak: 0 },
    },
    { ...second, assembled_wer: 0, assembled_metrics: { speed: 1.251 } },
    { ...montage, assembled_wer: 0.1, assembled_metrics: { speed: 1 } },
    { ...single, assembled_wer: 0, assembled_metrics: { speed: null } },
    {
      ...pair,
      id: id(8),
      plays: 1,
      assembled_wer: 0,
      assembled_metrics: { speed: 1.04 },
      joins: [{ ms: 700, risk: 0.25 }],
    },
    none,
  ])
  const pace = page.getByLabel('Темп монтажа')
  await pace.selectOption('safe')
  await expect(page.locator('#queue button')).toHaveCount(1)
  await expect(page.locator('#ru')).toHaveText(pair.ru)
  await expect(page.locator('.metrics')).toHaveCount(0)
  await page.locator('#reveal').click()
  await expect(page.locator('.metrics')).toHaveCount(2)
  const assembly = page.locator('.report').filter({ hasText: 'Монтаж' })
  for (const token of ['×1,25', '0,36', '4,3 дБ', '88 %', '56 %', 'Стыков'])
    await expect(assembly).toContainText(token)
  await expect(page.locator('.report').filter({ hasText: 'Целый дубль' })).not.toContainText('косинус')
  await expect(assembly).toContainText('23 %')
  await pace.selectOption('fast')
  await expect(page.locator('#queue button')).toHaveCount(1)
  await expect(page.locator('#ru')).toHaveText(second.ru)
  await page.locator('#reveal').click()
  await expect(page.locator('#answer')).toContainText('> ×1,25')
  await page.getByLabel('Группа').selectOption('center')
  await expect(page.locator('#empty')).toBeVisible()
  await page.locator('#clear').click()
  await expect(page.locator('#queue button')).toHaveCount(6)
  await expect(pace).toHaveValue('')
  expect(errors).toEqual([])
})

test('зацикливание стыков ограничено окном, переключение не накладывает звук', async ({
  page,
}, info) => {
  const { errors } = await fixture(page, info)
  const join = page.getByRole('button', { name: /Стык 1/ })
  await expect(join).toBeEnabled()
  await page.locator('audio').evaluateAll((els: HTMLAudioElement[]) =>
    els.forEach((el) => {
      el.addEventListener('seeking', () => {
        if (Math.abs(el.currentTime - 0.8) < 0.1)
          el.dataset.seeks = String(Number(el.dataset.seeks || 0) + 1)
      })
    }),
  )
  await join.click()
  await expect(join).toHaveAttribute('aria-pressed', 'true')
  await expect
    .poll(() =>
      page.locator('audio').evaluateAll((els) => els.some((el) => Number(el.dataset.seeks) >= 2)),
    )
    .toBe(true)
  const currentTime = () =>
    page
      .locator('audio')
      .evaluateAll((els: HTMLAudioElement[]) => els.find((el) => !el.paused)?.currentTime || 0)
  await listen(page, 'B')
  expect(await currentTime()).toBeGreaterThanOrEqual(0.79)
  expect(await currentTime()).toBeLessThan(2.21)
  await page.keyboard.press('l')
  await expect(page.locator('#loop')).not.toBeChecked()
  await expect.poll(() => playing(page)).toHaveLength(0)
  await expect(page.locator('#clock')).toHaveText('2,2 / 3,0 с')
  await page.keyboard.press('f')
  await expect(page.locator('#entire')).toHaveAttribute('aria-pressed', 'true')
  await expect.poll(currentTime).toBeGreaterThan(0)
  expect(await currentTime()).toBeLessThan(0.8)
  await page.keyboard.press('ArrowRight')
  await expect(page.locator('#ru')).toHaveText(second.ru)
  await expect.poll(() => playing(page)).toHaveLength(0)
  await expect(page.locator('[data-join="0"]')).toBeEnabled()
  await page.keyboard.press(']')
  await expect(page.locator('[data-join="0"]')).toHaveAttribute('aria-pressed', 'true')
  await expect.poll(currentTime).toBeGreaterThan(0)
  expect(await currentTime()).toBeLessThan(0.96)
  await page.keyboard.press(']')
  await expect(page.locator('[data-join="1"]')).toHaveAttribute('aria-pressed', 'true')
  await expect.poll(currentTime).toBeGreaterThan(2.02)
  await page.keyboard.press('r')
  await expect(page.locator('#answer')).toContainText('Перекрытие 25 мс')
  await page.setViewportSize({ width: 390, height: 844 })
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth))
    .toBe(true)
  await page.screenshot({ path: info.outputPath('mobile.png'), fullPage: true })
  expect(errors).toEqual([])
})

test('поиск, группы, короткое слово, отсутствие платного целого и недоступный WAV', async ({
  page,
}, info) => {
  const { errors } = await fixture(page, info, [
    ...rows,
    { ...pair, id: id(6), plays: 0, ru: 'Пропал файл' },
  ])
  await page.getByLabel('Группа').selectOption('heli')
  await expect(page.locator('#queue button')).toHaveCount(2)
  await page.getByLabel('Отбор').selectOption('single')
  await expect(page.locator('#ru')).toHaveText(single.ru)
  await expect(page.locator('#vote')).toBeHidden()
  await expect(page.locator('#segments')).toBeHidden()
  await expect(page.locator('#excerpt')).toContainText('Один фрагмент')
  await expect(page.locator('#trackA')).toBeDisabled()
  await listen(page, 'B')
  await page.getByLabel('Группа').selectOption('center')
  await expect(page.locator('#ru')).toHaveText(montage.ru)
  await expect(page.locator('#segments')).toBeVisible()
  await expect(page.locator('#excerpt')).toContainText('Целый дубль не записан')
  await page.getByLabel('Отбор').selectOption('missing')
  await expect(page.locator('#ru')).toHaveText(none.ru)
  await expect(page.locator('#trackA')).toBeDisabled()
  await expect(page.locator('#trackB')).toBeDisabled()
  await listen(page, 'O')
  await page.getByLabel('Отбор').selectOption('')
  await page.getByLabel('Поиск').fill('Пропал файл')
  await expect(page.locator('#problem')).toBeVisible()
  await expect(page.locator('#transport')).toBeDisabled()
  await expect(page.locator('#vote')).toBeHidden()
  await page.getByLabel('Поиск').fill('no such recording')
  await expect(page.locator('#empty')).toBeVisible()
  await expect(page.locator('audio')).toHaveCount(0)
  await page.locator('#clear').click()
  await expect(page.locator('#queue button')).toHaveCount(6)
  expect(errors).toEqual([])
})

test('ненадёжные данные и закрытое хранилище не ломают автономный просмотр', async ({ page }, info) => {
  await page.addInitScript(() =>
    Object.defineProperty(window, 'localStorage', {
      get() {
        throw Error('disabled')
      },
    }),
  )
  const attack = '</script><img src="https://invalid.example/1" onerror="alert(1)">'
  const { errors } = await fixture(page, info, [
    { ...pair, ru: attack, whole_asr: attack },
    pair,
    { ...pair, id: '../../passwd' },
    null,
  ])
  await expect(page.locator('#queue button')).toHaveCount(1)
  await expect(page.locator('#ru')).toHaveText(attack)
  await page.locator('#reveal').click()
  await expect(page.locator('#answer')).toContainText(attack)
  await expect(page.locator('img')).toHaveCount(0)
  await expect(page.locator('#setup')).toContainText('до закрытия страницы')
  await listen(page, 'A')
  await listen(page, 'B')
  await page.locator('#tie').click()
  expect((await exported(page)).ratings[0]).toMatchObject({ winner: 'tie', blind: false })
  const file = info.outputPath('report', 'broken.html')
  await writeFile(file, await readFile(template, 'utf8'))
  await page.goto(pathToFileURL(file).href)
  await expect(page.locator('#setup')).toContainText('Данные сравнения повреждены')
  await expect(page.locator('audio')).toHaveCount(0)
  expect(errors).toEqual([])
})

test('очередь из 220 реплик загружает звук только открытой строки и переходит к следующей без оценки', async ({
  page,
}, info) => {
  const requested = new Set<string>()
  page.on('request', (req) => {
    if (req.url().endsWith('.wav')) requested.add(req.url())
  })
  const { errors } = await fixture(page, info, [
    ...rows,
    ...Array.from({ length: 215 }, (_, i) => ({ ...none, id: id(i + 6) })),
  ])
  await expect(page.locator('#queue button')).toHaveCount(220)
  await expect(page.locator('#trackA')).toBeEnabled()
  await expect(page.locator('#trackB')).toBeEnabled()
  expect([...requested].every((url) => url.endsWith(pair.id + '.wav'))).toBe(true)
  await page.getByLabel('Отбор').selectOption('todo')
  await expect(page.locator('#queue button')).toHaveCount(2)
  await listen(page, 'A')
  await listen(page, 'B')
  await page.getByRole('button', { name: 'Лучше B' }).click()
  await expect(page.locator('#ru')).toHaveText(second.ru)
  await expect(page.locator('#queue button')).toHaveCount(1)
  await expect(page.locator('#answer')).toBeEmpty()
  await expect(page.locator('#score')).toHaveText('1 из 2')
  await page.getByLabel('Отбор').selectOption('voted')
  await expect(page.locator('#ru')).toHaveText(pair.ru)
  await expect(page.locator('audio')).toHaveCount(3)
  expect(errors).toEqual([])
})

test('фильтры свежего шаблона совпадают с отчётом Rust, короткие ответы без голосования', async ({
  page,
}, info) => {
  const file = process.env.STUDIO_RADIO_LAB
  test.skip(!file, 'Нужен готовый автономный отчёт рации')
  const errors = await offline(page)
  const source = await readFile(file!, 'utf8')
  const snapshot = source.match(
    /<script id="snapshot" type="application\/json">([\s\S]*?)<\/script>/,
  )?.[1]
  expect(snapshot).toBeTruthy()
  const { summary } = JSON.parse(snapshot!)
  test.skip(!summary.pairs?.count || !summary.singles?.count, 'Нужны длинные и короткие реплики')
  // Use the report's local directory for relative WAV URLs. The new template
  // and a copy of the snapshot stay in this isolated browser context only.
  await page.goto(pathToFileURL(join(dirname(file!), 'stats.json')).href)
  const html = await readFile(template, 'utf8')
  await page.setContent(html.replace('/*DATA*/', () => snapshot!.replaceAll('<', '\\u003c')))
  await expect(page.locator('#score')).toHaveText('0 из ' + summary.pairs.count)
  await expect(page.locator('#queue button')).toHaveCount(summary.all.count)
  await page.screenshot({ path: info.outputPath('real-blind.png') })
  await listen(page, 'O')
  await listen(page, 'A')
  await listen(page, 'B')
  await page.locator('#reveal').click()
  await expect(page.locator('.metrics')).toHaveCount(2)
  await expect(page.locator('#answer')).toContainText('Запас до перегрузки')
  await expect(page.locator('#answer')).toContainText('Стыков')
  if (await page.locator('#tone-urgent').count()) {
    await page.locator('#tone-urgent').click()
    await expect
      .poll(async () => (await playing(page)).map((u) => u.includes('/tones/urgent/')))
      .toEqual([true])
  }
  await page.screenshot({ path: info.outputPath('real-pair.png'), fullPage: true })
  await page.getByLabel('Отбор').selectOption('single')
  await expect(page.locator('#queue button')).toHaveCount(summary.singles.count)
  await expect(page.locator('#vote')).toBeHidden()
  expect(await listen(page, 'A')).toContain('/whole/')
  expect(await listen(page, 'B')).toContain('/assembled/')
  await page.locator('#reveal').click()
  await expect(page.locator('#segments')).toBeHidden()
  await expect(page.locator('#export')).toBeDisabled()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth))
    .toBe(true)
  await page.screenshot({ path: info.outputPath('real-single.png'), fullPage: true })
  await page.locator('#state').selectOption('')
  await page.locator('#pace').selectOption('safe')
  await expect(page.locator('#queue button')).toHaveCount(summary.all.assembled.eligible)
  await page.locator('#pace').selectOption('fast')
  await expect(page.locator('#queue button')).toHaveCount(summary.all.assembled.fast)
  if (summary.boundaries && summary.check_first) {
    await page.locator('#pace').selectOption('')
    for (const [mode, count] of Object.entries({
      sentence: summary.boundaries.sentence,
      internal: summary.boundaries.internal,
      reserve: summary.check_first.assembled,
      manual: summary.check_first.review,
    })) {
      await page.locator('#state').selectOption(mode)
      await expect(page.locator('#queue button')).toHaveCount(Number(count))
    }
  }
  expect(errors).toEqual([])
})

test('готовый отчёт рации открывает запись автономно без выставления оценок', async ({
  page,
}, info) => {
  const file = process.env.STUDIO_RADIO_LAB
  test.skip(!file, 'Нужен готовый автономный отчёт рации')
  const errors = await offline(page)
  await page.goto(pathToFileURL(file!).href)
  await expect(page.locator('#detail')).toBeVisible()
  await expect(page.locator('#setup')).toBeHidden()
  await expect(page.locator('#engine')).not.toBeEmpty()
  await listen(page, 'O')
  if (await page.locator('#vote').isVisible()) {
    await listen(page, 'A')
    await listen(page, 'B')
    await expect(page.locator('#tie')).toBeEnabled()
  } else if (await page.locator('#trackB').isEnabled()) {
    await listen(page, 'B')
  } else if (await page.locator('#trackA').isEnabled()) {
    await listen(page, 'A')
  }
  await page.keyboard.press('Space')
  await expect(page.locator('#problem')).toBeHidden()
  await page.screenshot({ path: info.outputPath('radio.png') })
  await page.locator('#reveal').click()
  await expect(page.locator('#answer')).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth))
    .toBe(true)
  await page.screenshot({ path: info.outputPath('radio-mobile.png'), fullPage: true })
  expect(errors).toEqual([])
})
