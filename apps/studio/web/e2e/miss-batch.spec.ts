import { expect, test } from '@playwright/test'

test('прослушивание, скрытие и две операции над одной подборкой', async ({ page }, testInfo) => {
  test.skip(
    process.env.STUDIO_MISS_BATCH_FIXTURE !== '1' || !process.env.STUDIO_URL,
    'Нужна отдельная копия журнала с GigaAM и двумя страницами пропусков',
  )
  test.setTimeout(120000)
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play
    HTMLMediaElement.prototype.play = function () {
      this.muted = true
      return play.call(this)
    }
  })
  await page.goto('/')
  await page.getByTitle('Пропуски', { exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Пропуски в игре' })
  const rows = dialog.locator('.miss-row')
  await expect(rows).toHaveCount(50, { timeout: 15000 })
  const audio = page.waitForResponse((r) => r.request().postData()?.includes('"op":"audio"') ?? false)
  const first = rows.first()
  const label = await first.locator('.mono').getAttribute('title')
  await first.getByRole('button', { name: 'Оригинал' }).click()
  expect((await (await audio).body()).toString('ascii', 0, 4)).toBe('RIFF')
  await first.getByRole('button', { name: 'Скрыть', exact: true }).click()
  await expect(dialog.getByTitle(label!, { exact: true })).toHaveCount(0, { timeout: 15000 })
  await dialog.getByRole('button', { name: 'Вернуть скрытую' }).click()
  await expect(dialog.getByTitle(label!, { exact: true })).toBeVisible()

  const pageCheck = dialog.getByLabel('Выбрать страницу')
  await pageCheck.check()
  await expect(pageCheck).toBeChecked()
  await dialog.getByLabel('Снять все отметки').click()
  await expect(pageCheck).not.toBeChecked()
  const blanks = rows
    .filter({ has: page.getByRole('button', { name: 'Распознать', exact: true }) })
    .filter({ has: page.getByRole('button', { name: 'В озвучку', exact: true }) })
  for (const i of [0, 1]) await blanks.nth(i).getByRole('checkbox').check()
  await dialog.getByRole('button', { name: 'Дальше', exact: true }).click()
  await expect(dialog.getByText(/^51–100 из /)).toBeVisible()
  await expect(dialog.getByText('Вне этой страницы · 2')).toBeVisible()
  await dialog.getByRole('button', { name: 'Назад', exact: true }).click()
  await expect(dialog.getByText(/^1–50 из /)).toBeVisible()
  await expect(rows.locator('input:checked')).toHaveCount(2)
  const bar = dialog.getByRole('region', { name: 'Действия с выбранными репликами' })
  await expect(dialog.locator('.toast')).toHaveCount(0, { timeout: 10000 })
  await dialog.screenshot({ path: testInfo.outputPath('selection.png') })
  await page.setViewportSize({ width: 390, height: 844 })
  await expect.poll(() => dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await dialog.screenshot({ path: testInfo.outputPath('phone.png') })
  await page.setViewportSize({ width: 1440, height: 900 })
  const batch = (op: string) =>
    page.waitForResponse(
      (r) =>
        r
          .request()
          .postData()
          ?.includes('"op":"' + op + '"') === true &&
        r.request().postData()?.includes('"ids":') === true,
    )
  const speech = batch('originalSpeech')
  await bar.getByRole('button', { name: 'Распознать · 2' }).click()
  const queued = await (await speech).json()
  expect(queued.accepted).toHaveLength(2)
  expect(queued.job).toBeTruthy()
  const picks = batch('missPick')
  await bar.getByRole('button', { name: 'В озвучку · 2' }).click()
  expect((await (await picks).json()).accepted).toEqual(queued.accepted)
  await expect(bar.getByRole('button', { name: 'В озвучку · 0' })).toBeDisabled()
  await expect(rows.locator('input:checked')).toHaveCount(2)
  await dialog.getByRole('button', { name: /Выбрано в озвучку/ }).click()
  await expect(rows.locator('input:checked')).toHaveCount(2)
  await expect(
    rows.filter({ has: page.locator('input:checked') }).getByText('Распознаём…'),
  ).toHaveCount(0, { timeout: 90000 })
})

test('остановка распознавания освобождает остальные оригиналы', async ({ page }) => {
  test.skip(
    process.env.STUDIO_MISS_BATCH_FIXTURE !== '1' || !process.env.STUDIO_URL,
    'Нужна отдельная копия журнала с GigaAM и фоновой речью',
  )
  test.setTimeout(90000)
  await page.goto('/')
  await page.getByTitle('Пропуски', { exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Пропуски в игре' })
  const bar = dialog.getByRole('region', { name: 'Действия с выбранными репликами' })
  await dialog.getByLabel('Выбрать страницу').check()
  await dialog.getByRole('button', { name: 'Дальше', exact: true }).click()
  await expect(dialog.getByText(/^51–100 из /)).toBeVisible()
  await dialog.getByLabel('Выбрать страницу').check()
  const recognize = bar.getByRole('button', { name: /Распознать ·/ })
  expect(Number((await recognize.innerText()).split('·')[1])).toBeGreaterThan(10)
  await recognize.click()
  await dialog.getByRole('button', { name: 'Остановить после реплики' }).click()
  await expect(recognize).toBeEnabled({ timeout: 60000 })
  await expect(dialog.getByText('Распознаём…')).toHaveCount(0, { timeout: 30000 })
  const remaining = await recognize.innerText()
  await dialog.getByRole('button', { name: 'Назад', exact: true }).click()
  await expect(dialog.getByText(/^1–50 из /)).toBeVisible()
  await expect(recognize).toHaveText(remaining)
})
