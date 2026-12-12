import { test, expect } from '@playwright/test'

test('опубликованный дубль открывается в монтаже и в журнале игры', async ({ page }, testInfo) => {
  test.skip(!process.env.STUDIO_URL, 'Для проверки нужен запущенный EXE с библиотекой записей')
  const errors: string[] = []
  page.on('pageerror', (err) => errors.push(err.message))
  page.on('response', (response) => {
    if (!response.ok()) errors.push(response.status() + ' ' + new URL(response.url()).pathname)
  })
  await page.goto('/')
  const game = page.getByRole('button', { name: /В игре ·/ })
  await expect(game).toBeVisible({ timeout: 15000 })
  test.skip((await game.innerText()).endsWith('· 0'), 'Нет опубликованных дублей')
  await game.click()
  await expect(game).toHaveAttribute('aria-pressed', 'true')
  const edit = page.getByRole('button', { name: 'Монтаж', exact: true })
  await expect(edit).toBeEnabled({ timeout: 15000 })
  await edit.click()
  await expect(page.getByRole('heading', { name: 'Монтаж дубля' })).toBeVisible()
  await expect(page.getByLabel('Итоговый текст')).toBeVisible()
  await page.screenshot({ path: testInfo.outputPath('montage.png') })
  await page.keyboard.press('Escape')
  await page.getByTitle('В игре', { exact: true }).first().click()
  await expect(page.getByRole('heading', { name: 'Реплики в игре' })).toBeVisible()
  await page.keyboard.press('Escape')
  expect(errors).toEqual([])
})
