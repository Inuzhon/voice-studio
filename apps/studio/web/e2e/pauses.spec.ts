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
