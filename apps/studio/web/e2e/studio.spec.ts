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
    if (op === 'audio' || op === 'sceneAudio') {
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
      return route.fulfill({ contentType: 'audio/wav', body: wav })
    }
    if (op === 'save') drafts[id] = draft
    return route.fulfill({ json: data[op] ?? {} })
  })
  return drafts
}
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
