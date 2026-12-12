import { test, expect } from '@playwright/test'

test('записи диспетчера воспроизводятся на частоте игры', async ({ page }) => {
  const url = process.env.STUDIO_RADIO_REPORT
  test.skip(!url, 'Нужен локальный пакет диспетчера')
  await page.goto(url!)
  const audio = page.locator('audio')
  await audio.evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  await page.getByLabel('Категория').selectOption('radio')
  const row = page.locator('article').first()
  await expect(row).toBeVisible()
  for (const name of ['▶ Оригинал', '▶ Русский']) {
    await row.getByRole('button', { name }).click()
    await expect.poll(() => audio.evaluate((el: HTMLAudioElement) => el.currentTime)).toBeGreaterThan(0)
    const duration = await audio.evaluate((el: HTMLAudioElement) => {
      el.pause()
      return el.duration
    })
    const seconds = Number((await row.locator('small').first().innerText()).match(/([\d.]+) с/)?.[1])
    expect(Math.abs(duration - seconds)).toBeLessThan(0.02)
  }
})

test('локальные пробы воспроизводятся без подключения к студии', async ({ page }) => {
  const url = process.env.STUDIO_REPORT
  test.skip(!url, 'Нужна готовая локальная подборка')
  const errors: string[] = []
  page.on('pageerror', (err) => errors.push(err.message))
  await page.addInitScript(() => {
    document.addEventListener(
      'play',
      (event) => {
        if (event.target instanceof HTMLAudioElement) event.target.muted = true
      },
      true,
    )
  })
  await page.goto(url!)
  const audio = page.locator('audio')
  await expect(page.locator('article')).toHaveCount(5)
  await expect(page.locator('[data-take]')).toHaveCount(10)
  await audio.evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  for (const selector of ['#orig', '[data-take="0-0"]', '[data-take="4-1"]']) {
    await page.locator(selector).click()
    await expect.poll(() => audio.evaluate((el: HTMLAudioElement) => el.currentTime)).toBeGreaterThan(0)
    await expect(page.locator('.playing')).toHaveCount(1)
    await audio.evaluate((el: HTMLAudioElement) => el.pause())
  }
  await page.locator('#filter').selectOption({ index: 1 })
  await expect(page.locator('#list button').first()).toBeVisible()
  await page.locator('#tested').uncheck()
  await page.locator('#search').fill('zzzz12345')
  await expect(page.locator('#detail')).toContainText('Нет совпадений')
  await page.locator('#actor').selectOption({ index: 1 })
  await expect(page.locator('#orig')).toBeVisible()
  expect(errors).toEqual([])
})

test('полицейский пакет открывается без сервера и воспроизводит обе дорожки', async ({ page }) => {
  const url = process.env.STUDIO_POLICE_REPORT
  test.skip(!url, 'Нужен локальный пакет полиции')
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  await page.goto(url!)
  const audio = page.locator('audio')
  await audio.evaluate((el: HTMLAudioElement) => {
    el.muted = true
  })
  const filter = page.getByLabel('Категория')
  for (const key of ['radio', 'patrol', 'command']) {
    await filter.selectOption(key)
    const row = page.locator('article').first()
    await expect(row).toBeVisible()
    for (const name of ['▶ Оригинал', '▶ Русский']) {
      await row.getByRole('button', { name }).click()
      await expect
        .poll(() => audio.evaluate((el: HTMLAudioElement) => el.currentTime))
        .toBeGreaterThan(0)
      await audio.evaluate((el: HTMLAudioElement) => el.pause())
    }
  }
  await page.getByLabel('Поиск').fill('zzzzz12345')
  await expect(page.locator('article')).toHaveCount(0)
  expect(errors).toEqual([])
})
