import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { angular } from '@oxc-angular/vite'
import type { Page } from '@playwright/test'
import { createServer, type ViteDevServer } from 'vite'

import { test, expect, WATCHER_THROTTLE_MS } from '../fixtures/test-fixture.js'

const root = fileURLToPath(new URL('../app', import.meta.url))

const typeErrors = (page: Page) => page.locator('angular-type-errors')
const compileErrors = (page: Page) => page.locator('vite-error-overlay')

// The app of the other tests, with a server that checks its types.
test.describe('The option typeCheck', () => {
  let server: ViteDevServer

  test.beforeAll(async () => {
    server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      cacheDir: join(root, 'node_modules/.vite-type-errors'),
      server: { port: 5174 },
      plugins: [angular({ tsconfig: join(root, 'tsconfig.json'), typeCheck: true })],
    })
    await server.listen()
  })

  test.afterAll(() => server.close())

  test.beforeEach(async ({ page }) => {
    await page.goto(server.resolvedUrls!.local[0]!)
    await expect(page.locator('h1')).toBeVisible()
    await expect(typeErrors(page)).toHaveCount(0)
  })

  test('shows the errors over the page, which goes on, until they are fixed', async ({
    page,
    fileModifier,
    hmrDetector,
  }) => {
    const sentinelId = await hmrDetector.addSentinel()
    const overlay = typeErrors(page)

    // The attribute is a text, and the input a number.
    await fileModifier.modifyFile('app.html', (content) =>
      content.replace('[cardValue]="42"', 'cardValue="42"').replace('<app-at />', '{{ nobody }}'),
    )
    await expect(overlay.locator('.message-body')).toContainText('TS2322: ')
    await expect(overlay.locator('.file')).toContainText(/app\.html:\d+:\d+/)
    await expect(overlay.locator('.frame')).toContainText('cardValue="42"')
    await expect(overlay.locator('.stack')).toContainText(
      /1 other error:\s.*app\.html:\d+:\d+\s+TS2339: /,
    )
    // A long line does not go on where nobody sees it.
    await page.setViewportSize({ width: 400, height: 600 })
    const hidden = await overlay.locator('.stack').evaluate((it) => it.scrollWidth - it.clientWidth)
    expect(hidden).toBe(0)
    // The page has the new template.
    await expect(page.locator('.at-text')).toHaveCount(0)

    await fileModifier.modifyFile('card.html', (content) =>
      content.replace('</h2>', ' of a card</h2>'),
    )
    await expect(page.locator('.card-title')).toHaveText('INPUT_TITLE of a card')
    await expect(overlay).toHaveCount(1)

    await fileModifier.modifyFile('app.html', (content) =>
      content.replace('cardValue="42"', '[cardValue]="42"').replace('{{ nobody }}', '<app-at />'),
    )
    await expect(overlay).toHaveCount(0)
    await expect(page.locator('.at-text')).toHaveCount(1)
    expect(await hmrDetector.sentinelExists(sentinelId)).toBe(true)
  })

  test('shows the errors to a page that is opened or loaded later', async ({
    page,
    context,
    fileModifier,
  }) => {
    await fileModifier.modifyFile('app.html', (content) => `${content}{{ nobody }}`)
    await expect(typeErrors(page)).toHaveCount(1)
    const other = await context.newPage()
    await other.goto(page.url())
    await expect(typeErrors(other).locator('.message-body')).toContainText('TS2339: ')
    await page.reload()
    await expect(typeErrors(page).locator('.message-body')).toContainText('TS2339: ')
  })

  test('stays behind the overlay of Vite, and when that one goes', async ({
    page,
    fileModifier,
  }) => {
    await fileModifier.modifyFile('app.html', (content) => `${content}{{ nobody }}`)
    await expect(typeErrors(page)).toHaveCount(1)

    await fileModifier.modifyFile('card.html', (content) => `${content}</b>`)
    await expect(compileErrors(page)).toHaveCount(1)
    await expect(typeErrors(page)).toHaveCount(1)
    const top = await page.evaluate(() => document.elementFromPoint(400, 200)?.localName)
    expect(top).toBe('vite-error-overlay')

    await page.waitForTimeout(WATCHER_THROTTLE_MS)
    await fileModifier.modifyFile('card.html', (content) => content.replace('</b>', ''))
    await expect(compileErrors(page)).toHaveCount(0)
    await expect(typeErrors(page).locator('.message-body')).toContainText('TS2339: ')
  })
})
