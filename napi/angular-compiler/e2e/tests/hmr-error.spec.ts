import { test, expect, WATCHER_THROTTLE_MS } from '../fixtures/test-fixture.js'

// Like the Angular CLI, which shows the errors of a failed build over the page and leaves the page
// as it is until a build succeeds.
test.describe('Errors in an update', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/')
    await page.waitForLoadState('networkidle')
  })

  test('a template error shows over the page until it is fixed', async ({
    page,
    fileModifier,
    hmrDetector,
  }) => {
    const sentinelId = await hmrDetector.addSentinel()
    const heading = page.locator('h1')
    const text = await heading.textContent()
    const overlay = page.locator('vite-error-overlay')

    await fileModifier.modifyFile('app.html', (content) => content.replace('</h1>', '!</h2></h1>'))
    await expect(overlay.locator('.message-body')).toContainText(
      'NG5002: Unexpected closing tag "h2"',
    )
    await expect(overlay.locator('.file')).toContainText('app.html:')
    await expect(overlay.locator('.frame')).toContainText('</h2>')
    await expect(heading).toHaveText(text!)

    await page.waitForTimeout(WATCHER_THROTTLE_MS)
    await fileModifier.modifyFile('app.html', (content) => content.replace('</h2></h1>', '</h1>'))
    await expect(heading).toHaveText(`${text}!`)
    await expect(overlay).toHaveCount(0)
    expect(await hmrDetector.sentinelExists(sentinelId)).toBe(true)
  })

  test('a stylesheet error shows over the page, which keeps its styles', async ({
    page,
    fileModifier,
    hmrDetector,
  }) => {
    const sentinelId = await hmrDetector.addSentinel()
    const heading = page.locator('h1')
    const color = await heading.evaluate((element) => getComputedStyle(element).color)
    const overlay = page.locator('vite-error-overlay')

    await fileModifier.modifyFile('app.css', (content) => `@import './gone.css';\n${content}`)
    await expect(overlay.locator('.message-body')).toContainText('gone.css')
    await expect(heading).toHaveCSS('color', color)
    expect(await hmrDetector.sentinelExists(sentinelId)).toBe(true)

    await page.waitForTimeout(WATCHER_THROTTLE_MS)
    await fileModifier.modifyFile(
      'app.css',
      (content) =>
        `${content.replace("@import './gone.css';", '')}\nh1 { color: rgb(1, 2, 3) !important }`,
    )
    await expect(heading).toHaveCSS('color', 'rgb(1, 2, 3)')
    await expect(overlay).toHaveCount(0)
  })
})
