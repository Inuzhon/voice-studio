import { expect, test } from '@playwright/test'

test('выбор сюжетного персонажа и переход к его миссии', async ({ page }) => {
  const name = process.env.STUDIO_STORY_ACTOR
  const mission = process.env.STUDIO_STORY_GROUP
  test.skip(!process.env.STUDIO_URL || !name || !mission, 'Нужна студия с сюжетным профилем')
  await page.goto('/')
  await page.getByRole('button', { name: 'Галерея голосов' }).click()
  const gallery = page.getByRole('dialog', { name: 'Галерея голосов' })
  await expect(gallery.locator('optgroup[label="Главные"] option').first()).toBeAttached()
  await expect(gallery.locator('optgroup[label="Сюжетные"]')).toContainText(name!)
  await gallery.getByLabel(/Голоса в галерее/).selectOption(name!)
  await gallery.getByLabel(/Миссии персонажа/).selectOption(mission!)
  await expect(gallery.locator('.wf-misses .wf-card').first()).toContainText(mission!)
  await page.screenshot({ path: test.info().outputPath('story.png') })
  await gallery.getByRole('button', { name: 'В каталог' }).click()
  await expect(page.getByLabel('Голос персонажа', { exact: true })).toHaveValue(name!)
  await expect(page.getByLabel('Миссия', { exact: true })).toHaveValue(mission!)
})

test('назначение оригинала, эталон, фильтры и снятие назначения', async ({ page }) => {
  const label = process.env.STUDIO_GALLERY_TEST_LINE
  test.skip(
    !process.env.STUDIO_URL || !label,
    'Нужна изолированная студия и неназначенный оригинал с готовым слепком',
  )
  const actor = 'Пробный персонаж'
  await page.goto('/')
  const only = page.getByLabel('Только без дубляжа')
  await only.check()
  await page.getByLabel('Поиск реплик').fill(label!)
  const row = page.locator('.lib-item').and(page.getByTitle(label!, { exact: true }))
  await row.click()
  await expect(row).toHaveAttribute('aria-current', 'true')
  const open = page.getByRole('button', { name: 'Галерея голосов' })
  await open.click()
  const modal = page.getByRole('dialog', { name: 'Галерея голосов' })
  await expect(modal.locator('.wf-misses .wf-card').first()).toBeVisible()
  await page.screenshot({ path: test.info().outputPath('gallery.png') })
  await expect(modal.getByRole('button', { name: 'Снять назначение' })).toHaveCount(0)
  await modal.getByRole('button', { name: 'Определить голос' }).click()
  await expect(modal.getByText(/^Обработано 1 из 1/)).toBeVisible({ timeout: 15000 })
  await modal.getByPlaceholder('Новое имя или выбор справа').fill(actor)
  await modal.getByRole('button', { name: 'Назначить · ' + actor }).click()
  await expect(modal.getByText('Вручную · 1', { exact: false })).toBeVisible()
  await modal.getByRole('button', { name: 'Сделать эталоном' }).click()
  await expect(modal.getByRole('button', { name: 'Убрать из эталонов' })).toBeEnabled()
  await modal.getByRole('button', { name: 'Эталоны', exact: true }).click()
  await expect(modal.locator('.wf-misses')).toContainText(label!)
  await modal.getByRole('button', { name: 'В каталог' }).click()
  await expect(page.getByLabel('Голос персонажа', { exact: true })).toHaveValue(actor)
  await expect(page.getByLabel('Источник привязки голоса')).toHaveValue('reference')
  await only.check()
  await expect(row).toContainText(actor)
  await expect(row.getByTitle('Эталон голоса')).toBeVisible()
  await open.click()
  await modal.getByRole('button', { name: 'Убрать из эталонов' }).click()
  await expect(modal.getByRole('button', { name: 'Сделать эталоном' })).toBeEnabled()
  page.once('dialog', (d) => d.accept())
  await modal.getByRole('button', { name: 'Снять назначение' }).click()
  await expect(modal.getByRole('button', { name: 'Снять назначение' })).toHaveCount(0)
  await expect(modal.getByLabel(/Голоса в галерее/)).not.toContainText(actor)
})
