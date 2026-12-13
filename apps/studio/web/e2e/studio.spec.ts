import { test, expect, type Page } from '@playwright/test'

const live = Boolean(process.env.STUDIO_URL)
const lines = ['Поехали домой?', 'Через минуту.', 'Увидимся завтра.'].map((ru, i) => ({
  id: String(i + 1),
  status: 'single',
  wave: 'DIALOGUE_' + i,
  label: 'INTRO_' + i,
  hint: '',
  ru,
  en: 'Original line ' + i,
  bank: 'intro',
  selector: 'test',
  samples: 48000,
  story: { chapter: 1, group: 'INTRO', inferred: false, number: 1, scene: 'Вступление' },
}))
async function fixture(page: Page) {
  const drafts: Record<string, { text: string }> = {}
  await page.route('**/api', async (route) => {
    const { op, id, query, draft, filter } = route.request().postDataJSON()
    const row = lines.find((x) => x.id === id)
    const rows = lines
      .filter((x) => x.ru.includes(query || '') && filter !== 'ready')
      .map((row) => ({ row, draft: drafts[row.id] || null, ready: false, takes: 0, best: null }))
    const data: Record<string, unknown> = {
      info: {
        total: 3,
        unique: 3,
        takes: 0,
        initial: '1',
        banks: ['intro'],
        packages: {},
        models: { VoxCPM2: 'OK', 'Qwen3-TTS': 'OK', 'Qwen3-TTS 1.7B · CUDA': 'OK' },
        missingModels: 6,
        published: { lines: 1, scenes: 2, errors: 0 },
        providers: {},
        team: { me: { role: 'owner', name: 'Режиссёр', id: 'owner' }, enabled: false },
        story: { groups: [], mapped: 3, direct: 3, heard: 0 },
      },
      list: { rows, count: rows.length, offset: 0 },
      line: {
        row,
        entry: {
          draft: drafts[id] || {
            text: row?.ru,
            actor: '',
            style: '',
            zonos_style: '',
            notes: '',
            star: false,
          },
          takes: [],
          selected: null,
        },
        trash: [],
        ranks: [],
        revision: '1',
      },
      save: { revision: '2', draft },
      chapterPlan: {
        digest: 'fixture',
        count: 3,
        variants: 9,
        preview: lines.map((row) => ({ wave: row.wave, actor: '', text: row.ru })),
      },
      chapterRun: 'test-chapter',
      jobs: [],
      changes: null,
      voices: [],
      profiles: [],
      liveStatus: {},
      models: { items: [], free: 12345 },
      sceneList: [
        { id: 'a', bank: 'intro', start: 1000, end: 1200, role: 'lucia', tag: 'whispers', text: 'Эй!' },
        { id: 'b', bank: 'cafe', start: 3500, end: 5200, role: 'jason', tag: 'angry', text: 'Куда?' },
      ],
    }
    if (op === 'audio' || op === 'sceneAudio' || op === 'pauseAudio' || op === 'retakeAudio') {
      const wav = Buffer.alloc(96044)
      wav.write('RIFF')
      wav.writeUInt32LE(wav.length - 8, 4)
      wav.write('WAVEfmt ', 8)
      wav.writeUInt32LE(16, 16)
      wav.writeUInt16LE(1, 20)
      wav.writeUInt16LE(1, 22)
      wav.writeUInt32LE(48000, 24)
      wav.writeUInt32LE(96000, 28)
      wav.writeUInt16LE(2, 32)
      wav.writeUInt16LE(16, 34)
      wav.write('data', 36)
      wav.writeUInt32LE(wav.length - 44, 40)
      if (op === 'pauseAudio' || op === 'retakeAudio') {
        const after = route.request().postDataJSON().variant.startsWith('after')
        for (let i = 0; i < 48000; i++) {
          if (after && i > 14000 && i < 22900) continue
          wav.writeInt16LE(
            26000 * Math.sin(i / 980) * Math.sin(i / 1900) * Math.sin(i / 50),
            44 + i * 2,
          )
        }
      }
      return route.fulfill({ contentType: 'audio/wav', body: wav })
    }
    if (op === 'save') drafts[id] = draft
    return route.fulfill({ json: data[op] ?? {} })
  })
  return drafts
}
test('пропуски всех сборок сохраняют источник, счётчик и фильтры сеансов', async ({
  page,
}, testInfo) => {
  test.skip(live, 'Только изолированный каталог')
  await fixture(page)
  const release = 'stream:story-release-01'
  const next = 'stream:story-release-02'
  const trial = 'pause:ef12345678901234'
  const at = Date.UTC(2026, 11, 12, 14)
  const builds = [
    { id: 'live', total: 3 },
    { id: trial, total: 3, table: false },
    { id: release, total: 2 },
    { id: next, total: 0, table: true },
  ]
  const summary = {
    waiting: 2,
    publishedTotal: 305,
    missingRevision: 'stable',
    globalIndex: { covered: 1500000 },
  }
  await page.route('**/api', async (route) => {
    const req = route.request().postDataJSON()
    if (req.op !== 'liveStatus') return route.fallback()
    if (!req.missing) return route.fulfill({ json: { ...summary, tracked: 3, published: 1 } })
    const selected = req.build === release
    const table = req.checkBuild || req.build
    const pending = table === next
    const item = {
      id: '1',
      text: lines[0].ru,
      label: 'INTRO_0',
      source: 'catalog',
      playable: true,
      group: 'catalog',
      count: selected ? 2 : 4,
      at_ms: at,
      builds: [
        { id: 'live', count: 3 },
        { id: trial, count: 2 },
      ],
    }
    const rows = [
      { ...item, inBuild: pending || table === release },
      {
        ...item,
        id: '2',
        inBuild: pending,
        text: lines[1].ru,
        label: 'INTRO_1',
        count: 1,
        builds: [{ id: release, count: 1 }],
      },
      {
        ...item,
        id: '3',
        text: 'Уже записано в студии',
        label: 'INTRO_2',
        inLive: true,
        count: 1,
        builds: [{ id: trial, count: 1 }],
      },
    ]
    const history = selected ? rows.slice(0, 1) : rows
    const resolved = pending ? ['1', '2'] : table === release ? ['1', '3'] : ['3']
    const remaining = history.filter((row) => !resolved.includes(row.id))
    const items = req.unresolved ? remaining : history
    const sessions = [{ pid: 42, session_ms: at, at_ms: at, total: 2, builds: [release] }]
    return route.fulfill({
      json: {
        ...summary,
        missing: {
          builds,
          buildPublished: pending ? 400 : table === release ? 345 : null,
          sessions,
          selected: 0,
          offset: 0,
          limit: 50,
          remaining: remaining.length,
          unique: history.length,
          total: selected ? 2 : 6,
          matched: items.length,
          items,
          resolved,
          skipped: 0,
        },
      },
    })
  })
  await page.goto('/')
  await page.getByTitle('Пропуски', { exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Пропуски в игре' })
  const source = dialog.getByLabel('История', { exact: true })
  const check = dialog.getByLabel('Проверять подмены', { exact: true })
  await expect(source).toHaveValue('')
  await expect(check).toHaveValue('')
  await expect(check.locator('option[value="' + trial + '"]')).toHaveCount(0)
  await expect(dialog.getByText('Разных пропусков 3 · воспроизведений 6')).toBeVisible()
  await expect(dialog.locator('.miss-origins').first()).toContainText(
    'Основная × 3 / Паузы · ef12345678901234 × 2',
  )
  const selection = dialog.getByLabel('Игровой сеанс')
  const row = dialog.locator('.miss-row')
  await check.selectOption(next)
  await expect(source).toHaveValue('')
  await expect(dialog.getByText('400', { exact: true })).toBeVisible()
  await expect(dialog.locator('.miss-totals strong').nth(1)).toHaveText('1')
  await expect(row).toHaveCount(1)
  await expect(row).toContainText('В основной таблице есть дубль')
  await expect(row.getByRole('button', { name: 'В озвучку', exact: true })).toHaveCount(0)
  await dialog.screenshot({ path: testInfo.outputPath('combined.png') })
  await selection.selectOption('42/' + at)
  await check.selectOption('live')
  await expect(selection).toHaveValue('42/' + at)
  await expect(row).toHaveCount(2)
  await source.selectOption(release)
  await expect(selection).toHaveValue('')
  await expect(check).toHaveValue('live')
  await expect(row).toHaveCount(1)
  await check.selectOption('')
  await expect(dialog.getByText('Для всех записанных пропусков подключены дубли.')).toBeVisible()
  await expect(dialog.getByText('345', { exact: true })).toBeVisible()
  await dialog.getByLabel('Только без подмены').uncheck()
  await expect(row).toHaveCount(1)
  await expect(row).toContainText('В сборке')
  await expect(row.getByRole('button', { name: 'В озвучку', exact: true })).toHaveCount(0)
  await page.setViewportSize({ width: 390, height: 844 })
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.screenshot({ path: testInfo.outputPath('release-mobile.png') })
})

test('Qwen сохраняет версию из настроек и переключается в записи', async ({ page }) => {
  test.skip(live, 'Только изолированный каталог')
  await fixture(page)
  await page.goto('/')
  await page.getByRole('button', { name: 'Настройки', exact: true }).click()
  await page.getByLabel('Модель для локальной озвучки').selectOption('Qwen3-TTS 1.7B · CUDA')
  await page.reload()
  const engine = page.getByRole('combobox', { name: 'Синтез речи', exact: true })
  await expect(engine).toHaveValue('Qwen3-TTS 1.7B · CUDA')
  await engine.selectOption({ label: 'Qwen3-TTS 0.6B · CPU' })
  await page.getByRole('button', { name: 'Настройки', exact: true }).click()
  await expect(page.getByLabel('Модель для локальной озвучки')).toHaveValue('Qwen3-TTS')
})
test('предпросмотр главы сбрасывается при изменении лимита, запуск требует подтверждения', async ({
  page,
}) => {
  test.skip(live, 'Только изолированный каталог')
  await fixture(page)
  let submissions = 0
  page.on('request', (req) => {
    if (req.url().endsWith('/api') && req.postDataJSON()?.op === 'chapterRun') submissions++
  })
  await page.goto('/')
  await page.getByTitle('Записать серию').click()
  await page.getByLabel('Повторять слабые пробы и выбирать лучший дубль').check()
  await page.getByRole('button', { name: 'По главе' }).click()
  const preview = page.getByRole('button', { name: 'Предпросмотр главы' })
  await preview.click()
  await expect(page.getByText('Максимум проб · 9')).toBeVisible()
  await page.getByLabel('Лимит реплик').fill('3')
  await expect(preview).toBeVisible()
  await preview.click()
  const start = page.getByRole('button', { name: 'В очередь · 3' })
  page.once('dialog', (dialog) => dialog.dismiss())
  await start.click()
  await expect(start).toBeEnabled()
  expect(submissions).toBe(0)
  page.once('dialog', (dialog) => dialog.accept())
  await start.click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  expect(submissions).toBe(1)
})
test('приоритет ожидающей серии меняется в очереди', async ({ page }) => {
  test.skip(live, 'Только изолированный каталог')
  await fixture(page)
  let priority = -1
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'jobs')
      return route.fulfill({
        json: [{ key: 'test', title: 'Тестовая серия', created: 1, state: 'waiting', priority }],
      })
    if (body.op === 'priority' && body.job === 'test') {
      priority = body.priority
      return route.fulfill({ json: true })
    }
    return route.fallback()
  })
  await page.goto('/')
  await page.getByTitle('Очередь', { exact: true }).click()
  const control = page.getByRole('combobox', { name: 'Приоритет', exact: true })
  await expect(control).toHaveValue('-1')
  await control.selectOption('1')
  await expect(control).toHaveValue('1')
  expect(priority).toBe(1)
})
test('каталог, автосохранение и возврат к реплике', async ({ page }) => {
  test.skip(live, 'Проверка правок только в тестовом каталоге')
  const drafts = await fixture(page)
  await page.goto('/')
  const text = page.getByLabel('Русский текст')
  await expect(text).toHaveValue(lines[0].ru)
  await text.fill('Новая редакция')
  await page.getByText(lines[1].ru, { exact: true }).click()
  await expect(text).toHaveValue(lines[1].ru)
  expect(drafts['1'].text).toBe('Новая редакция')
  await page.getByText('Новая редакция', { exact: true }).first().click()
  await expect(text).toHaveValue('Новая редакция')
  await page.getByLabel('Поиск реплик').fill('завтра')
  await expect(page.locator('.lib-item')).toHaveCount(1)
  await page.locator('.lib-item').click()
  await expect(text).toHaveValue(lines[2].ru)
})
test('рабочее место, панель управления и узкий экран', async ({ page }, testInfo) => {
  const errors: string[] = []
  page.on('pageerror', (err) => errors.push(err.message))
  if (!live) await fixture(page)
  await page.goto('/')
  await expect(page.locator('.lib-item').first()).toBeVisible({ timeout: 15000 })
  await expect(page.getByLabel('Русский текст')).toBeVisible()
  await expect(page.locator('.audio-deck')).toBeVisible()
  await expect(page.locator('.gen-panel')).toBeVisible()
  if (live) await page.waitForTimeout(900)
  await page.screenshot({ path: testInfo.outputPath('desktop.png') })
  await page.getByRole('button', { name: 'Настройки', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Настройки студии' })).toBeVisible()
  await page.keyboard.press('Escape')
  await page.getByTitle('Очередь', { exact: true }).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('navigation').getByText('Реплики').click()
  await page.locator('.lib-item').first().click()
  await expect(page.locator('.audio-deck')).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('phone.png') })
  await page.getByRole('navigation').getByText('Запись').click()
  await expect(page.locator('.gen-panel')).toBeVisible()
  expect(errors).toEqual([])
})

test('параллельная правка остаётся в обсуждении до обновления реплики', async ({ page }) => {
  test.skip(live, 'Конфликт имитируется только в тестовом каталоге')
  await fixture(page)
  await page.route('**/api', async (route) => {
    if (route.request().postDataJSON().op !== 'save') return route.fallback()
    return route.fulfill({ json: { conflict: true, revision: '2' } })
  })
  await page.goto('/')
  const text = page.getByLabel('Русский текст')
  await text.fill('Моя версия')
  await text.press('Control+s')
  await expect(page.getByText('Твоя версия сохранена в обсуждении.')).toBeVisible()
  await expect(text).toHaveValue('Моя версия')
  await expect(text).not.toBeEditable()
  await page.getByRole('button', { name: 'Обновить', exact: true }).click()
  await expect(text).toBeEditable()
  await expect(text).toHaveValue(lines[0].ru)
})

test('кат-сцены открываются, ищутся по роли и подаче и воспроизводятся', async ({ page }) => {
  if (!live) await fixture(page)
  await page.goto('/')
  const open = page.getByRole('button', { name: /Сцены ·/ })
  await expect(open).toBeVisible({ timeout: 15000 })
  test.skip(await open.isDisabled(), 'В каталоге нет кат-сцен')
  await open.click()
  const query = page.getByPlaceholder('Текст, голос или подача')
  if (!live) {
    await query.fill('люсия')
    await expect(page.locator('.scene-clip')).toHaveCount(1)
    await query.fill('шепот')
    await expect(page.locator('.scene-clip')).toHaveText(/Люсия · шёпот/)
  }
  await page.locator('.scene-clip').first().click()
  await expect(page.locator('dialog audio')).toHaveAttribute('src', /^blob:/)
  await expect
    .poll(() => page.locator('dialog audio').evaluate((el: HTMLAudioElement) => el.currentTime))
    .toBeGreaterThan(0)
  await page.keyboard.press('Escape')
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

const pauseRows = Array.from({ length: 28 }, (_, i) => ({
  id: String(i + 1),
  label: i ? 'INTRO_IG_' + i : 'PATROL',
  speaker: i ? 'Люсия' : 'Патруль',
  text: lines[i % 3].ru,
  kind: i ? 'story' : 'patrol',
  durationMs: 1000,
  lossMs: i ? 190 - i : 300,
  pauses: [
    { startMs: 300, endMs: 470 },
    { startMs: 800, endMs: 850 },
  ],
  status: i ? 'ready' : 'blocked',
  hash: i ? 'fixed' : null,
  reason: i ? 'Слова сохранены, пересечений с паузами нет' : 'Недостаточно места для слов',
  afterLossMs: 0,
  speed: 1.12,
  before: lines[i % 3].ru,
  beforeGame: 'Минуту',
  after: lines[i % 3].ru,
  afterGame: lines[i % 3].ru,
  wordScore: 100,
  gameScore: 50,
  afterScore: 100,
  afterGameScore: 100,
  pauseScore: 78,
  afterPauseScore: 100,
  voiceScore: 81,
  emotionScore: 93,
  neighbours: [{ id: '3', label: 'INTRO_3', dubbed: false }],
}))

test('паузы в студии, сравнение в игре и переход к реплике', async ({ page }, testInfo) => {
  test.skip(live, 'Только изолированный каталог')
  const errors: string[] = []
  page.on('pageerror', (err) => errors.push(err.message))
  const variants = new Set<string>()
  await fixture(page)
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'pauses')
      return route.fulfill({
        json: { version: 1, run: 'abc', scanned: 420, rows: pauseRows, stale: true },
      })
    if (body.op === 'pauseAudio' && body.id === '2' && body.run === 'abc') variants.add(body.variant)
    return route.fallback()
  })
  await page.goto('/')
  await page.getByTitle('Анализ').click()
  await page.getByRole('button', { name: 'Синхронизация пауз' }).click()
  const dialog = page.getByRole('dialog', { name: 'Синхронизация пауз' })
  const track = dialog.getByRole('region', { name: 'Сравнить озвучку' })
  await expect(dialog.getByText('1–25 из 28')).toBeVisible()
  await expect(dialog.getByText(/Подключённый пакет изменился/)).toBeVisible()
  await expect(dialog.getByRole('article')).toContainText('INTRO_IG_1')
  await track.locator('audio').evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  for (const name of [
    'Оригинал',
    'До · Целиком',
    'До · Как в игре',
    'После · Целиком',
    'После · Как в игре',
  ]) {
    const play = track.getByRole('button', { name, exact: true })
    await play.click()
    await expect(play).toHaveAttribute('aria-pressed', 'true')
    await expect
      .poll(() => track.locator('audio').evaluate((el: HTMLAudioElement) => el.currentTime))
      .toBeGreaterThan(0)
  }
  expect([...variants].sort()).toEqual(['after', 'afterGame', 'before', 'beforeGame', 'original'])
  await dialog.screenshot({ path: testInfo.outputPath('pauses.png') })
  await dialog.getByRole('button', { name: 'Следующая страница' }).click()
  await expect(dialog.getByText('26–28 из 28')).toBeVisible()
  await expect(track.locator('audio')).not.toHaveAttribute('src', /^blob:/)
  await dialog.getByLabel('Риск потери звука').selectOption('250')
  await expect(dialog.getByText('1–1 из 1')).toBeVisible()
  await expect(track.getByRole('button', { name: /После/ })).toHaveCount(0)
  await dialog.getByLabel('Найти дубль с паузами').fill('другая фраза')
  await dialog.getByRole('button', { name: 'Сбросить фильтры' }).click()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.locator('.pause-row').first().click()
  await track.locator('audio').evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  await track.getByRole('button', { name: 'После · Целиком' }).click()
  await expect(track.locator('audio')).toHaveAttribute('src', /^blob:/)
  await track.getByRole('button', { name: 'До · Целиком' }).click()
  await expect(track.locator('audio')).toHaveAttribute('src', /^blob:/)
  await track.getByRole('button', { name: 'До · Как в игре' }).click()
  await expect(track.locator('audio')).toHaveAttribute('src', /^blob:/)
  await dialog.screenshot({ path: testInfo.outputPath('pauses-phone.png') })
  await dialog.getByText('Что услышал GigaAM').click()
  await expect(dialog.getByRole('article')).toContainText('Минуту')
  await dialog.getByRole('button', { name: 'К списку реплик' }).click()
  await expect(dialog.getByRole('region', { name: 'Очередь проверки пауз' })).toBeInViewport()
  await page.setViewportSize({ width: 1440, height: 900 })
  await dialog.getByRole('button', { name: 'Открыть реплику' }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.getByLabel('Русский текст')).toHaveValue(lines[1].ru)
  expect(errors).toEqual([])
})

test('паузы из игры, запуск по подтверждению и смена отчёта после проверки', async ({ page }) => {
  test.skip(live, 'Только изолированный каталог')
  await fixture(page)
  let submitted = 0
  let done = false
  await page.route('**/api', async (route) => {
    const { op } = route.request().postDataJSON()
    if (op === 'pauses')
      return route.fulfill({
        json: {
          version: 1,
          run: done ? 'abc' : '',
          scanned: 40,
          rows: done ? pauseRows.slice(0, 1) : [],
          stale: false,
        },
      })
    if (op === 'pauseRun') {
      submitted++
      return route.fulfill({ json: 'exam' })
    }
    if (op === 'jobs' && submitted)
      return route.fulfill({
        json: [
          {
            key: 'exam',
            title: 'Синхронизация по паузам',
            state: done ? 'done' : 'running',
            message: 'Сверка слов',
          },
        ],
      })
    return route.fallback()
  })
  await page.goto('/')
  await page.getByTitle('В игре', { exact: true }).first().click()
  await page.getByRole('button', { name: 'Синхронизация пауз' }).click()
  const dialog = page.getByRole('dialog', { name: 'Синхронизация пауз' })
  await expect(dialog.getByText(/Студия найдёт/)).toBeVisible()
  const start = dialog.getByRole('button', { name: 'Синхронизировать и проверить' })
  page.once('dialog', (d) => d.dismiss())
  await start.click()
  expect(submitted).toBe(0)
  page.once('dialog', (d) => d.accept())
  await start.click()
  await expect(dialog.getByRole('button', { name: 'В работе…' })).toBeDisabled()
  await expect(dialog.getByText('Сверка слов')).toBeVisible()
  done = true
  await expect(dialog.getByText('1–1 из 1')).toBeVisible({ timeout: 9000 })
  await expect(start).toBeEnabled()
  expect(submitted).toBe(1)
})

test('перезапись в подборке, сверка соседей и общий лимит ElevenLabs', async ({ page }, testInfo) => {
  test.skip(live, 'Только изолированный каталог')
  const errors: string[] = []
  const orders: Record<string, unknown>[] = []
  const listened: string[] = []
  let spent: number | null = 125
  await fixture(page)
  page.on('pageerror', (e) => errors.push(e.message))
  await page.route('**/api', async (route) => {
    const body = route.request().postDataJSON()
    if (body.op === 'pauses')
      return route.fulfill({
        json: { version: 1, run: 'abc', stale: false, scanned: 40, rows: pauseRows },
      })
    if (body.op === 'retakes' && body.key !== 'retake-01')
      return route.fulfill({
        json: {
          version: 1,
          base: '',
          run: '',
          sourceBase: 'abc',
          rows: [],
          prepared: 'new-digest',
          newSelection: true,
          counts: { story: 0, other: 7 },
          near: false,
          spent: 0,
          limit: 25000,
        },
      })
    if (body.op === 'retakes')
      return route.fulfill({
        json: {
          version: 1,
          key: body.key,
          base: 'abc',
          run: 'new',
          frozen: 'abc',
          prepared: 'digest',
          near: true,
          limit: 25000,
          spent,
          rows: pauseRows.slice(1, 9).map((r, i) => ({
            ...r,
            hash: 'best' + i,
            previous: i === 1 ? null : 'previous',
            neighbour: i === 1,
            provider: i === 1 ? 'Qwen' : 'ElevenLabs',
            attempts: 3,
            variants: [
              { provider: 'ElevenLabs', score: 85 },
              { provider: 'Qwen', score: 61, reason: 'Слабое сходство' },
            ],
            score: 85 - i,
            originalText: 'Эй, погоди минутку!',
            text: 'Погоди!',
            reason: 'Нет пропусков в паузах',
          })),
        },
      })
    if (body.op === 'retakeAudio') {
      listened.push([body.key, body.run, body.id, body.variant, body.hash ?? 'original'].join('/'))
    }
    if (body.op === 'retakeRun') {
      orders.push(body)
      return route.fulfill({ json: 'retake-test' })
    }
    if (body.op === 'jobs' && orders.length)
      return route.fulfill({
        json: [
          {
            key: 'retake-test',
            title: 'Перезапись · retake-01 · ElevenLabs',
            state: 'running',
            message: 'Выбираем лучшие дубли',
          },
        ],
      })
    return route.fallback()
  })
  await page.goto('/')
  await page.getByTitle('Анализ').click()
  await page.getByRole('button', { name: 'Синхронизация пауз' }).click()
  const dialog = page.getByRole('dialog', { name: 'Синхронизация пауз' })
  await dialog.getByRole('button', { name: 'Перезапись' }).click()
  const selected = dialog.getByRole('region', { name: 'Выбор дубля' })
  const start = dialog.getByRole('button', { name: 'Перезаписать и выбрать' })
  const audio = dialog.locator('audio')
  const play = async (name: string) => {
    await audio.evaluate((el: HTMLAudioElement) => {
      el.muted = true
    })
    await dialog.getByRole('button', { name, exact: true }).click()
    await expect.poll(() => audio.evaluate((el: HTMLAudioElement) => el.currentTime)).toBeGreaterThan(0)
  }
  await expect(selected).toContainText('Эй, погоди минутку!')
  await selected.getByText('Оценки проб · 2').click()
  await expect(selected.getByText('Слабое сходство')).toBeVisible()
  await selected.getByText('Оценки проб · 2').click()
  await expect(dialog.getByText(/Во втором участвуют только реплики/)).toBeVisible()
  await expect(dialog.getByText(/Перезапись использует сохранённый пакет/)).toBeVisible()
  await expect(start).toBeDisabled()
  await play('До · Старый дубль')
  await play('После · Лучший дубль')
  expect(listened).toContain('retake-01/new/2/before/previous')
  expect(listened).toContain('retake-01/new/2/after/best0')
  await dialog.getByLabel('Тип реплики').selectOption('near')
  await play('До · Оригинал')
  expect(listened).toContain('retake-01/new/3/before/original')
  await dialog.getByLabel('Тип реплики').selectOption('')
  const key = dialog.getByLabel('Подборка', { exact: true })
  const provider = dialog.getByRole('combobox', { name: 'Провайдер', exact: true })
  await dialog.getByRole('button', { name: 'Новая подборка' }).click()
  await expect(dialog.getByText(/Новая подборка появится после подтверждения/)).toBeVisible()
  await expect(dialog.getByLabel('Объём перезаписи')).toHaveValue('other')
  await expect(dialog.getByLabel('Объём перезаписи').locator('option[value="story"]')).toBeDisabled()
  await provider.selectOption('qwen')
  page.once('dialog', async (d) => {
    expect(d.message()).toContain('реплик с русским текстом и ролью — 7')
    await d.dismiss()
  })
  await start.click()
  expect(orders).toHaveLength(0)
  await key.fill('../other')
  await expect(dialog.getByRole('button', { name: 'Открыть', exact: true })).toBeDisabled()
  await expect(start).toHaveCount(0)
  await key.fill('retake-01')
  await dialog.getByRole('button', { name: 'Открыть', exact: true }).click()
  await provider.selectOption('qwen')
  await expect(start).toBeEnabled()
  await provider.selectOption('eleven')
  const cap = dialog.getByLabel('Общий лимит кредитов')
  for (const amount of ['125', '25001', '129.1']) {
    await cap.fill(amount)
    await expect(start).toBeDisabled()
  }
  await cap.fill('200')
  await expect(dialog.getByText(/Дополнительно можно потратить до 75/)).toBeVisible()
  await dialog.screenshot({ path: testInfo.outputPath('retakes.png') })
  await page.setViewportSize({ width: 390, height: 844 })
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.screenshot({ path: testInfo.outputPath('retakes-phone.png') })
  await page.setViewportSize({ width: 1440, height: 900 })
  page.once('dialog', (d) => d.dismiss())
  await start.click()
  expect(orders).toHaveLength(0)
  spent = null
  await dialog.getByRole('button', { name: 'Обновить' }).click()
  await expect(dialog.getByText(/Расход не подтверждён/)).toBeVisible()
  await expect(start).toBeDisabled()
  await provider.selectOption('qwen')
  await expect(start).toBeEnabled()
  spent = 125
  await dialog.getByRole('button', { name: 'Обновить' }).click()
  await provider.selectOption('eleven')
  await cap.fill('200')
  page.once('dialog', async (d) => {
    expect(d.message()).toContain('Дополнительно до 75 кредитов')
    await d.accept()
  })
  await start.click()
  await expect(start).toBeDisabled()
  await expect(dialog.getByText('Выбираем лучшие дубли')).toBeVisible()
  expect(orders).toEqual([
    {
      op: 'retakeRun',
      key: 'retake-01',
      base: 'abc',
      prepared: 'digest',
      provider: 'eleven',
      cap: 200,
      scope: 'story',
      confirm: true,
    },
  ])
  expect(errors).toEqual([])
})
