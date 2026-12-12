import { expect, test } from '@playwright/test'

test('пропуск вне таблицы открывается из журнала после завершения игры', async ({ page }) => {
  const label = process.env.STUDIO_REPLAY_LABEL
  test.skip(!process.env.STUDIO_URL || !label, 'Нужна студия с записью из изолированного прогона')
  await page.goto('/')
  const open = page.getByTitle('Пропуски', { exact: true })
  await expect(open).toBeVisible({ timeout: 15000 })
  await open.click()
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
  const item = page.locator('.wf-misses button').filter({ hasText: label })
  await expect(item).toHaveCount(1)
  await expect(item).toContainText('× 1')
  await item.click()
  await expect(page.getByRole('heading', { name: 'Пропуски в игре' })).toBeHidden()
  await expect(page.getByText(label!, { exact: true }).first()).toBeVisible()
})
