import { expect, test } from '@playwright/test'
import { readFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'

test('смета раздельно считает известные тексты, прогноз и повторные дубли', async ({ page }) => {
  const template = await readFile(
    '../../../crates/voice-project/examples/dub_groups/report.html',
    'utf8',
  )
  const row = {
    cost_known: 10,
    cost_inferred: 20,
    queue_known_cost: 1,
    queue_cost: 5,
    queue: 1,
    queue_known: 1,
    need: 2,
    known: 1,
    streams: 2,
    full_signal: 2,
    localized: 1,
    unique_text: 1,
    covered_voice: 1,
    reusable: 0,
  }
  const groups = Object.fromEntries(
    ['catalog', 'center', 'heli', 'patrol', 'ped', 'player', 'other'].map((key) => [key, row]),
  )
  const data = {
    groups,
    aliases: 0,
    speech: { ...row, active: 0, review_voice: 2, no_signal: 0, savings: 0, review_cost: 30 },
    combined: row,
    chapters: {},
    pricing: { rate: 0.5, tag: 1, receipts: 1 },
    threshold: 0.61,
  }
  const matches = Array.from({ length: 7 }, (_, i) => ({
    a: { id: String(i), ru: '<img src=x>' },
    b: { id: 'b', ru: 'Есть смысл' },
    reason: 'exact',
    group: 'heli',
  }))
  const snapshot = JSON.stringify({ data, matches }).replaceAll('<', '\\u003c')
  await page.setContent(template.replace('/*DATA*/', () => snapshot))
  await expect(page.locator('#sum')).toHaveText('180')
  await page.locator('#scope').selectOption('air')
  await expect(page.locator('#sum')).toHaveText('60')
  await page.locator('#retry').press('End')
  await expect(page.locator('#sum')).toHaveText('180')
  await page.locator('#share').press('Home')
  await expect(page.locator('#sum')).toHaveText('60')
  await page.locator('#scope').selectOption('heard')
  await expect(page.locator('#sum')).toHaveText('18')
  await page.locator('#clear').click()
  await page.locator('#rate').fill('1')
  await expect(page.locator('#sum')).toHaveText('360')
  await page.locator('#rate').fill('0')
  await page.locator('#rate').blur()
  await expect(page.locator('#sum')).toHaveText('180')
  await expect(page.locator('#dispatch')).toBeHidden()
  await expect(page.locator('#pairs img')).toHaveCount(0)
  await expect(page.locator('.pair')).toHaveCount(6)
  await page.locator('#next').click()
  await expect(page.locator('.pair')).toHaveCount(1)
  await page.locator('#prev').click()
  await page.locator('#filter').selectOption('center')
  await expect(page.locator('.pair')).toHaveCount(0)
  await page.locator('#filter').selectOption('heli')
  await page.locator('#search').fill('несуществующая реплика')
  await expect(page.locator('#pairs')).toContainText('Совпадений по этим условиям нет')
  await page.locator('#search').fill('СМЫСЛ')
  await expect(page.locator('.pair')).toHaveCount(6)
})

test('сохранённая смета и слепки работают локально на компьютере и телефоне', async ({
  page,
}, testInfo) => {
  const file = process.env.STUDIO_DEDUP_PAGE
  test.skip(!file, 'Нужна готовая смета с примерами голосов')
  const errors: string[] = []
  page.on('pageerror', (err) => errors.push(err.message))
  page.on('request', (req) => {
    if (!req.url().startsWith('file:')) errors.push(req.url())
  })
  await page.goto(pathToFileURL(file!).href)
  await expect(page.locator('#radioRows tr')).toHaveCount(3)
  const assembled = await page.locator('#assembled').innerText()
  await page.locator('#tones').press('End')
  await expect(page.locator('#assembled')).not.toHaveText(assembled)
  await page.locator('#clear').click()
  await expect(page.locator('#assembled')).toHaveText(assembled)
  await expect(page.locator('#inventory tr')).toHaveCount(6)
  const total = await page.locator('#sum').innerText()
  expect(total).toMatch(/\d/)
  await page.locator('#scope').selectOption('air')
  await expect(page.locator('#sum')).not.toHaveText(total)
  await page.locator('#clear').click()
  await expect(page.locator('#sum')).toHaveText(total)
  await page.locator('#reason').selectOption('text_voice_review')
  if ((await page.locator('#waves').innerText()).trim()) {
    await expect(page.locator('#installed')).toHaveValue('missing')
    await page.locator('#wave').selectOption('close')
    if (await page.locator('.pair').count()) {
      await expect(page.locator('.meta').first()).toContainText('Очень близкие')
    }
    await page.locator('#wave').selectOption('')
  }
  const first = page.locator('audio').first()
  await first.evaluate((a: HTMLAudioElement) => a.play())
  await expect.poll(() => first.evaluate((a: HTMLAudioElement) => a.currentTime)).toBeGreaterThan(0)
  await page
    .locator('audio')
    .nth(1)
    .evaluate((a: HTMLAudioElement) => a.play())
  expect(await first.evaluate((a: HTMLAudioElement) => a.paused)).toBeTruthy()
  await page
    .locator('audio')
    .nth(1)
    .evaluate((a: HTMLAudioElement) => a.pause())
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width)
    await page.screenshot({ path: testInfo.outputPath('dedup-' + width + '.png'), fullPage: true })
  }
  expect(errors).toEqual([])
})
