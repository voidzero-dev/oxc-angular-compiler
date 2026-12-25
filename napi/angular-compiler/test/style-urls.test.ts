/**
 * The paths behind the `url()`s of component styles, with the rules of Windows where Node.js has
 * them for every system. `component-styles-build.test.ts` and `component-styles-dev.test.ts` have
 * the rest.
 */
import { posix, win32 } from 'node:path'

import { describe, expect, it } from 'vitest'

import { rebased, relativeUrls, resolveUrl } from '../vite-plugin/utils/style-urls.js'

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
