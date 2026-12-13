import { expect, test } from '@playwright/test'

test('скрытие и возврат обновляют открытую очередь у другого редактора', async ({ page, context }) => {
  const label = process.env.STUDIO_HIDDEN_FIXTURE
  test.skip(!process.env.STUDIO_URL || !label, 'Нужна изолированная студия со скрытым пропуском')
  test.setTimeout(90000)
  await page.goto('/')
  await page.getByTitle('Пропуски', { exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Пропуски в игре' })
  await dialog.getByLabel('Поиск по журналу').fill(label!)
  const empty = dialog.getByText('По запросу ничего не найдено.')
  await expect(empty).toBeVisible({ timeout: 15000 })

  const editor = await context.newPage()
  await editor.goto('/')
  await editor.getByLabel('Статус реплики').selectOption('hidden')
  const hidden = editor.locator('.lib-item').and(editor.getByTitle(label!, { exact: true }))
  await hidden.click()
  await editor.getByRole('button', { name: 'Вернуть реплику в каталог' }).click()
  await expect(hidden).toHaveCount(0, { timeout: 15000 })
  await page.bringToFront()
  const line = dialog.locator('.miss-open').filter({ has: page.getByTitle(label!, { exact: true }) })
  await expect(line).toBeVisible({ timeout: 15000 })
  await expect(line).toContainText(/× \d+/)
  await line.click()
  await expect(dialog).toBeHidden()
  await expect(page.locator('h1').and(page.getByTitle(label!, { exact: true }))).toBeVisible()
  const saved = page.waitForResponse((r) => r.request().postData()?.includes('"op":"hide"') === true)
  await page.getByRole('button', { name: 'Скрыть реплику из каталога' }).click()
  expect((await saved).ok()).toBe(true)
  await page.getByTitle('В игре', { exact: true }).first().click()
  await page.getByText('Журнал пропусков', { exact: true }).click()
  await page.getByLabel('Только без подмены').uncheck()
  await page.getByLabel('Поиск по журналу').fill(label!)
  await expect(page.getByText('По запросу ничего не найдено.')).toBeVisible({ timeout: 15000 })
})

test('фоновая речь попадает в очередь и открывается в редакторе', async ({ page }, testInfo) => {
  test.skip(
    process.env.STUDIO_FREQUENCY_FIXTURE !== '1' || !process.env.STUDIO_URL,
    'Нужна изолированная копия журнала с тестовыми записями',
  )
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play
    HTMLMediaElement.prototype.play = function () {
      this.muted = true
      return play.call(this)
    }
  })
  await page.goto('/')
  const open = page.getByTitle('Пропуски', { exact: true })
  await open.click()
  const dialog = page.getByRole('dialog', { name: 'Пропуски в игре' })
  await expect(dialog.getByLabel('Порядок пропусков')).toHaveValue('frequency')
  await dialog.getByLabel('Источник реплики').selectOption('police')
  const rows = dialog.locator('.miss-row')
  await expect(rows).toHaveCount(3)
  await expect(rows.first()).toContainText('× 2')
  await expect(rows.first()).toContainText('Патрульные')
  await dialog.getByLabel('Порядок пропусков').selectOption('recent')
  await expect(rows.first()).toContainText('Вертолёт')
  await dialog.getByLabel('Порядок пропусков').selectOption('frequency')
  await expect(rows.first()).toContainText('Патрульные')
  const first = rows.first()
  const clear = first.getByRole('button', { name: 'Убрать из очереди' })
  if (await clear.count()) {
    await clear.click()
  }
  await first.getByRole('button', { name: 'В озвучку', exact: true }).click()
  await expect(clear).toBeVisible()
  await dialog.screenshot({ path: testInfo.outputPath('ranking.png') })
  await page.reload()
  await open.click()
  await dialog.getByRole('button', { name: /Выбрано в озвучку · 1/ }).click()
  await expect(rows).toHaveCount(1)
  await expect(first).toContainText('Патрульные')
  const preview = page.waitForResponse((r) => r.request().postData()?.includes('"op":"audio"') ?? false)
  await first.getByRole('button', { name: 'Оригинал', exact: true }).click()
  const response = await preview
  expect(response.status()).toBe(200)
  expect((await response.body()).toString('ascii', 0, 4)).toBe('RIFF')
  await first.locator('.miss-open').click()
  await expect(dialog).toBeHidden()
  await expect(
    page.getByText('AMBIENT_dba16ef85233fb29_d57f7e82a6b84fa8_00006D02', { exact: true }).first(),
  ).toBeVisible()
})

test('пропуск вне таблицы открывается из журнала после завершения игры', async ({ page }) => {
  const label = process.env.STUDIO_REPLAY_LABEL
  test.skip(!process.env.STUDIO_URL || !label, 'Нужна студия с записью из изолированного прогона')
  await page.goto('/')
  const open = page.getByTitle('Пропуски', { exact: true })
  await expect(open).toBeVisible({ timeout: 15000 })
  await open.click()
  await expect(page.getByLabel('Порядок пропусков')).toHaveValue('frequency')
  await page.getByText('Подключение и индекс игры').click()
  await expect(page.getByText('Глобальный индекс на диске')).toBeVisible()
  await expect(page.getByText('Индекс в последнем сеансе')).toBeVisible()
  const filter = page.getByLabel('Только без подмены')
  await expect(filter).toBeChecked()
  await filter.uncheck()
  const journal = page.getByRole('dialog', { name: 'Пропуски в игре' })
  const next = journal.getByRole('button', { name: 'Дальше', exact: true })
  await expect(journal.getByText(/^1–\d+ из \d+/)).toBeVisible()
  if (await next.isVisible()) {
    await next.click()
    await expect(journal.getByText(/^51–\d+ из \d+/)).toBeVisible()
  }
  await filter.check()
  await page.getByLabel('Игровой сеанс').selectOption({ index: 1 })
  await page.getByLabel('Поиск по журналу').fill(label!)
  const item = page.locator('.miss-open').filter({ has: page.getByTitle(label!, { exact: true }) })
  await expect(item).toHaveCount(1)
  await expect(item).toContainText('× 1')
  await item.click()
  await expect(page.getByRole('heading', { name: 'Пропуски в игре' })).toBeHidden()
  await expect(page.getByText(label!, { exact: true }).first()).toBeVisible()
})
