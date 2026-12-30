/**
 * The paths behind the `url()`s of component styles, with the rules of Windows where Node.js has
 * them for every system. `component-styles-build.test.ts` and `component-styles-dev.test.ts` have
 * the rest.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, posix, win32 } from 'node:path'

import { resolveConfig } from 'vite'
import { describe, expect, it, onTestFinished, vi } from 'vitest'

import {
  rebased,
  rebaseImportedUrls,
  relativeUrls,
  resolveUrl,
} from '../vite-plugin/utils/style-urls.js'

// The option for source maps of CSS that `preprocessCSS` reads: `css.devSourcemap` until Vite 8.3,
// `dev.sourcemap.css` since 8.4.
const mapOption = vi.hoisted(() => ({ read: '' }))

vi.mock('vite', async (importOriginal) => {
  const actual = await importOriginal<typeof import('vite')>()
  const preprocessCSS: typeof actual.preprocessCSS = (code, file, config) => {
    const client = config.environments.client as any
    const css = client.css ?? config.css
    const isOn =
      mapOption.read === 'css.devSourcemap' ? css.devSourcemap : client.dev.sourcemap?.css
    // For the Vite that is installed, both.
    const options = {
      css: { ...css, devSourcemap: isOn === true },
      dev: { ...client.dev, sourcemap: { js: true, css: isOn === true } },
    }
    const environments = { ...config.environments, client: { ...client, ...options } }
    return actual.preprocessCSS(code, file, { ...config, environments })
  }
  return { ...actual, preprocessCSS }
})

describe('the URL of an imported stylesheet, from the one that imports it', () => {
  it.each([
    [
      './logo.png',
      '/app/theme/t.css',
      '/app/a.css',
      posix,
      './theme/logo.png',
      '/app/theme/logo.png',
    ],
    ['../logo.png', '/lib/t/t.css', '/app/a.css', posix, '../lib/logo.png', '/lib/logo.png'],
    ['./a b.png', '/app/x y/t.css', '/app/a.css', posix, './x%20y/a b.png', '/app/x y/a b.png'],
    [
      './logo.png',
      'C:/app/theme/t.css',
      'C:/app/a.css',
      win32,
      './theme/logo.png',
      'C:\\app\\theme\\logo.png',
    ],
    // No relative path leads to another drive.
    ['./logo.png', 'D:/lib/t.css', 'C:/app/a.css', win32, 'D:/lib/logo.png', 'D:\\lib\\logo.png'],
    [
      '../i/logo.png#x',
      'D:/my lib/t/t.css',
      'C:/app/a.css',
      win32,
      'D:/my%20lib/i/logo.png#x',
      'D:\\my lib\\i\\logo.png',
    ],
  ])('%s in %s, for %s', (url, file, entry, path, expected, resolved) => {
    const result = rebased(url, file, entry, path)
    expect(result).toBe(expected)
    // What the entry then has is looked up.
    expect(relativeUrls(`.a { background: url("${result}") }`)).toMatchObject([{ text: result }])
    expect(resolveUrl(result.replace(/#.*/, ''), entry, path)).toBe(resolved)
  })
})

describe('a URL that is not relative', () => {
  it.each(['/a.png', '#id', 'data:,a', 'https://h/a.png', '//h/a.png', 'about:blank', ''])(
    '%j',
    (url) => {
      expect(relativeUrls(`.a { background: url("${url}") }`)).toEqual([])
    },
  )
})

describe('the URLs of a stylesheet with a plain CSS @import', () => {
  it.each(['css.devSourcemap', 'dev.sourcemap.css'])('with a Vite that reads %s', async (read) => {
    mapOption.read = read
    const root = mkdtempSync(join(tmpdir(), 'style-urls-'))
    onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const imported = join(root, 'theme', 'b.css')
    const images = [join(root, 'theme', 'b.png'), join(root, 'a.png')]
    mkdirSync(join(root, 'theme'))
    for (const image of images) writeFileSync(image, '')
    writeFileSync(imported, '.b { background: url(./b.png) }')
    const css = '.b { background: url(./b.png) }\n.a { background: url(./a.png) }'
    const source = '@import "./theme/b.css";\n.a { background: url(./a.png) }'

    const config = await resolveConfig({ root, configFile: false }, 'build')
    const entry = join(root, 'a.css')
    const result = await rebaseImportedUrls(css, source, entry, [imported], config)
    // Not the text: Vite has the real path of `b.css`, and the temporary directory can be a link.
    const files = relativeUrls(result).map(({ text }) => resolveUrl(text, entry))
    const real = (file: string) => realpathSync.native(file)
    expect(files.map(real)).toEqual(images.map(real))
  })
})
