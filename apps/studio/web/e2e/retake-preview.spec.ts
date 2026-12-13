import { test, expect } from '@playwright/test'
import { readFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'

test('локальный плеер безопасно показывает текст и разделяет группы', async ({ page }) => {
  const template = await readFile('../src/acting/retake/listen.html', 'utf8')
  const rows = [
    {
      id: 'a'.repeat(24),
      status: 'ready',
      text: '<img src=x onerror=alert()>',
      label: 'ACT_01',
      kind: 'story',
      hash: 'b'.repeat(64),
      variants: [{ hash: 'c'.repeat(64), text: 'Второй вариант', status: 'review' }],
    },
    { id: 'f'.repeat(24), status: 'review', text: 'Привет', label: 'ACT_02', neighbour: true },
  ]
  const data = JSON.stringify({ base: 'a'.repeat(16), rows }).replaceAll('<', '\\u003c')
  await page.setContent(template.replace('RETAKE_JSON', () => data))
  await expect(page.getByRole('heading', { level: 2 })).toHaveText(rows[0].text)
  await expect(page.locator('img')).toHaveCount(0)
  await expect(page.locator('#choices button')).toHaveCount(1)
  await page.getByLabel('Статус').selectOption('review')
  await page.getByLabel('Группа').selectOption('near')
  await expect(page.getByRole('heading', { level: 2 })).toHaveText('Привет')
  await expect(page.getByText('2 Было в игре')).toBeDisabled()
  await page.getByLabel('Поиск').fill('нет совпадений')
  await expect(page.locator('#pos')).toHaveText('Нет совпадений')
  await expect(page.locator('#actions button')).toHaveCount(0)
})

test('сохранённый отчёт воспроизводит WAV без сервера студии', async ({ page }, testInfo) => {
  const file = process.env.STUDIO_RETAKE_PAGE
  test.skip(!file, 'Нужна готовая локальная подборка')
  const issues: string[] = []
  page.on('pageerror', (err) => issues.push(err.message))
  page.on('request', (req) => {
    if (!req.url().startsWith('file:')) issues.push('Неожиданный сетевой запрос')
  })
  await page.goto(pathToFileURL(file!).href)
  const checkPlay = async (n: number) => {
    await page.keyboard.press(String(n))
    await expect
      .poll(() => page.locator('audio').evaluate((x) => (x as HTMLAudioElement).readyState))
      .toBeGreaterThan(1)
    await expect
      .poll(() => page.locator('audio').evaluate((x) => (x as HTMLAudioElement).currentTime))
      .toBeGreaterThan(0)
  }
  await page.getByLabel('Группа').selectOption('story')
  await page.locator('#detail').click()
  await checkPlay(1)
  await checkPlay(2)
  await checkPlay(3)
  await page.screenshot({ path: testInfo.outputPath('listening.png') })
  await page.getByLabel('Группа').selectOption('near')
  await page.locator('#detail').click()
  await checkPlay(1)
  await checkPlay(3)
  await page.setViewportSize({ width: 390, height: 844 })
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390)
  expect(issues).toEqual([])
})
