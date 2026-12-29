/**
 * The critical CSS of an app without a server, with `inlineCriticalCss: true`. What the pages of a
 * server have is in ssr-manifest.test.ts.
 */
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, type InlineConfig } from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { withoutInlinedCss } from '../vite-plugin/critical-css.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

const page = (script: string) =>
  `<!doctype html><html><head><title>App</title></head>` +
  `<body><app-root></app-root><script type="module" src="${script}"></script></body></html>`

/** A beasties that finds all CSS critical, except `.unused`. */
const BEASTIES = {
  'node_modules/beasties/package.json': JSON.stringify({
    name: 'beasties',
    exports: { '.': { import: './index.mjs', require: './index.cjs' } },
  }),
  'node_modules/beasties/index.mjs': 'export default class {}',
  'node_modules/beasties/index.cjs': `module.exports = class {
    async process(html) { return html.replace(/\\.unused ?{[^}]*}/g, '') }
  }`,
}

const APP = {
  'index.html': page('/main.js'),
  'main.js': "import './main.css'",
  'main.css': 'app-root { top: 0; background: url(./logo.svg?no-inline) } .unused { top: 0 }',
  'logo.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
}

/** The page that a build of `files` writes to `file`, with names without their hash. */
async function builtPage(
  files: Record<string, string>,
  options: PluginOptions = { inlineCriticalCss: true },
  config: InlineConfig = {},
  file = 'index.html',
): Promise<string> {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'critical-css-')))
  roots.push(root)
  for (const [name, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true })
    writeFileSync(join(root, name), content)
  }
  await build({
    root,
    configFile: false,
    logLevel: 'silent',
    ...config,
    plugins: [angular({ workspaceRoot: root, zoneless: true, ...options })],
  })
  return readFileSync(join(root, 'dist', file), 'utf-8').replace(/-[\w-]{8}\./g, '.')
}

describe('withoutInlinedCss', () => {
  it('leaves a page that something else changed', () => {
    const link = '<link media="print" data-beasties-media="all" href="a.css">'
    for (const html of [
      link,
      `<style></style>${link}`,
      `<style></style>${link}<noscript>`,
      `${link}<noscript><link href="a.css"></noscript>`,
      `<style></style>${link}<noscript><link href="a.css"></noscript>`,
    ]) {
      expect(withoutInlinedCss(html)).toBe(html)
    }
  })
})

describe('an app without a server', () => {
  it('has its critical CSS in the page with inlineCriticalCss: true', async () => {
    const html = await builtPage({ ...APP, ...BEASTIES })
    const link = '<link rel="stylesheet" crossorigin href="/assets/index.css">'
    expect(html).toContain(
      '<style>app-root{background:url(/assets/logo.svg);top:0}\n</style>' +
        `${link.replace('<link', '<link media="print" data-beasties-media="all"')}` +
        `<noscript>${link}</noscript>`,
    )
    expect(html).toMatch(
      /<app-root><\/app-root><script>document\.querySelectorAll\([^<]*<\/script><\/body><\/html>$/,
    )
  }, 60_000)

  it('has it in each page, with a relative base and the nonce of Vite', async () => {
    const html = await builtPage(
      { ...APP, ...BEASTIES, 'a/b/other.html': page('/main.js') },
      undefined,
      {
        base: './',
        html: { cspNonce: 'n0nce' },
        build: {
          rolldownOptions: { input: { index: 'index.html', other: 'a/b/other.html' } },
        },
      },
      'a/b/other.html',
    )
    expect(html).toMatch(/<style nonce="n0nce">app-root{background:url\(\.\.\/\.\.\/assets\/logo/)
    expect(html).toContain('<script nonce="n0nce">document.querySelectorAll')
  }, 60_000)

  it('is told to install beasties', async () => {
    await expect(builtPage(APP)).rejects.toThrow(
      /needs the package `beasties` for an app without a server.*npm install --save-dev beasties/,
    )
  }, 60_000)

  it('is left as it is without the option, and an app with a server too', async () => {
    const plain = await builtPage(APP, {})
    expect(plain).not.toMatch(/<style|media="print"/)
    // No beasties is needed.
    expect(await builtPage({ ...APP, 'src/main.server.ts': 'export default 1' })).toBe(plain)
    expect(await builtPage(APP, undefined, { environments: { ssr: {} } })).toBe(plain)
  }, 60_000)
})
