import { test, expect } from '@playwright/test'

test('прослушивание готового отчёта о паузах без запуска обработки', async ({ page }, testInfo) => {
  test.skip(
    !process.env.STUDIO_URL || process.env.STUDIO_PAUSES !== '1',
    'Нужна студия с отчётом и готовыми вариантами',
  )
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  const requests: string[] = []
  page.on('request', (req) => {
    if (req.url().endsWith('/api')) requests.push(req.postDataJSON().op)
  })
  await page.goto('/')
  await page.getByTitle('Анализ').click({ timeout: 15000 })
  const report = page.waitForResponse(
    (r) => r.url().endsWith('/api') && r.request().postDataJSON().op === 'pauses',
  )
  await page.getByRole('button', { name: 'Синхронизация пауз' }).click()
  const dialog = page.getByRole('dialog', { name: 'Синхронизация пауз' })
  const result = await (await report).json()
  expect(result.rows.length).toBeGreaterThan(0)
  await dialog.getByLabel('Результат проверки').selectOption('ready')
  const tracks = dialog.getByRole('region', { name: 'Сравнить озвучку' })
  const player = tracks.locator('audio')
  await player.evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  for (const name of [
    'Оригинал',
    'До · Целиком',
    'До · Как в игре',
    'После · Целиком',
    'После · Как в игре',
  ]) {
    const play = tracks.getByRole('button', { name, exact: true })
    await play.click()
    await expect(play).toHaveAttribute('aria-pressed', 'true')
    await expect
      .poll(() => player.evaluate((el: HTMLAudioElement) => el.currentTime))
      .toBeGreaterThan(0)
    await player.evaluate((el: HTMLAudioElement) => el.pause())
    await expect(tracks.getByRole('alert')).toHaveCount(0)
  }
  await dialog.screenshot({ path: testInfo.outputPath('pauses.png') })
  await page.setViewportSize({ width: 390, height: 844 })
  await dialog.locator('.pause-row').first().click()
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.screenshot({ path: testInfo.outputPath('pauses-phone.png') })
  expect(requests.filter((op) => op === 'pauseAudio').length).toBeGreaterThanOrEqual(5)
  expect(requests).not.toContain('pauseRun')
  expect(errors).toEqual([])
})

test('прослушивание реальной перезаписи без запуска генерации', async ({ page }, testInfo) => {
  test.skip(
    !process.env.STUDIO_URL || process.env.STUDIO_RETAKES !== '1',
    'Нужна студия с отчётом по перезаписи',
  )
  const errors: string[] = []
  const requests: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  page.on('request', (req) => {
    if (req.url().endsWith('/api')) requests.push(req.postDataJSON().op)
  })
  await page.goto('/')
  await page.getByTitle('Анализ').click({ timeout: 15000 })
  await page.getByRole('button', { name: 'Синхронизация пауз' }).click()
  const dialog = page.getByRole('dialog', { name: 'Синхронизация пауз' })
  const report = page.waitForResponse(
    (r) => r.url().endsWith('/api') && r.request().postDataJSON().op === 'retakes',
  )
  await dialog.getByRole('button', { name: 'Перезапись' }).click()
  const result = await (await report).json()
  expect(result.rows.length).toBeGreaterThan(0)
  const rows = result.rows as { id: string; neighbour: boolean; status: string; hash: string | null }[]
  const ready = rows.filter((r) => r.status === 'ready' && !!r.hash)
  const normal = ready.find((r) => !r.neighbour)
  const neighbour = ready.find((r) => r.neighbour)
  expect(normal).toBeDefined()
  const tracks = dialog.getByRole('region', { name: 'Сравнить озвучку' })
  const player = tracks.locator('audio')
  for (const row of [normal!, ...(neighbour ? [neighbour] : [])]) {
    await dialog.getByLabel('Найти дубль с паузами').fill(row.id)
    await expect(dialog.getByText('1–1 из 1')).toBeVisible()
    await player.evaluate((el: HTMLAudioElement) => {
      el.muted = true
    })
    for (const name of [
      row.neighbour ? 'До · Оригинал' : 'До · Старый дубль',
      'После · Лучший дубль',
    ]) {
      const play = tracks.getByRole('button', { name, exact: true })
      await play.click()
      await expect(play).toHaveAttribute('aria-pressed', 'true')
      await expect
        .poll(() => player.evaluate((el: HTMLAudioElement) => el.currentTime))
        .toBeGreaterThan(0)
      await player.evaluate((el: HTMLAudioElement) => el.pause())
      await expect(tracks.getByRole('alert')).toHaveCount(0)
    }
    await dialog.screenshot({
      path: testInfo.outputPath(row.neighbour ? 'retake-near.png' : 'retake.png'),
    })
  }
  await page.setViewportSize({ width: 390, height: 844 })
  await dialog.locator('.pause-row').first().click()
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.screenshot({ path: testInfo.outputPath('retake-phone.png') })
  const create = dialog.getByRole('button', { name: 'Новая подборка' })
  if ((await create.isVisible()) && (await create.isEnabled())) {
    const preview = page.waitForResponse(
      (r) => r.url().endsWith('/api') && r.request().postDataJSON().op === 'retakes',
    )
    await create.click()
    const draft = await (await preview).json()
    expect(draft.newSelection).toBe(true)
    expect(draft.counts.story).toBeGreaterThanOrEqual(0)
    expect(draft.counts.other).toBeGreaterThanOrEqual(0)
    await expect(dialog.getByText('Новая подборка появится после подтверждения.')).toBeVisible()
    if (draft.prepared) {
      await expect(dialog.getByRole('button', { name: 'Перезаписать и выбрать' })).toBeDisabled()
    }
    await dialog.screenshot({ path: testInfo.outputPath('retake-preview.png') })
  }
  expect(requests.filter((op) => op === 'retakeAudio').length).toBeGreaterThanOrEqual(neighbour ? 4 : 2)
  expect(requests).not.toContain('retakeRun')
  expect(requests).not.toContain('pauseRun')
  expect(errors).toEqual([])
})
