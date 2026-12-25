/**
 * The page's own tags with the nonce of its `ngCspNonce`, as the `addNonce` of the Angular CLI
 * writes them (@angular/build 22.3.1 src/utils/index-file/nonce.ts).
 */
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, createServer, type InlineConfig } from 'vite'
import { afterEach, describe, expect, it } from 'vitest'

import { addNonce } from '../vite-plugin/angular-csp-nonce-plugin.js'
import { angular } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

function createProject(files: Record<string, string>): InlineConfig {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'csp-nonce-')))
  roots.push(root)
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ workspaceRoot: root, zoneless: true })],
  }
}

const page = (attrs: string) => `<!doctype html>
<html>
  <head>
    <script>window.first = 1</script>
    <style>body { margin: 0 }</style>
    <link rel="icon" href="data:,">
  </head>
  <body>
    <app-root${attrs}></app-root>
    <script nonce="own">window.second = 2</script>
    <script type="module" src="/main.js"></script>
  </body>
</html>
`

const files = { 'main.js': "import './main.css';", 'main.css': 'a { top: 0 }' }

/** The start tags of `html` that a CSP is about. */
const tags = (html: string) => html.match(/<(?:script|style|link)\b[^>]*>/g)

describe('a page with ngCspNonce', () => {
  it('has the nonce on its tags and those of Vite in a build', async () => {
    const config = createProject({ ...files, 'index.html': page(' ngCspNonce="{% nonce %}"') })
    await build(config)
    const html = readFileSync(join(config.root!, 'dist/index.html'), 'utf-8')
    expect(tags(html.replace(/-[\w-]{8}\./g, '.'))).toEqual([
      '<script nonce="{% nonce %}">',
      '<style nonce="{% nonce %}">',
      '<link rel="icon" href="data:,">',
      '<script type="module" crossorigin src="/assets/index.js" nonce="{% nonce %}">',
      '<link rel="stylesheet" crossorigin href="/assets/index.css" nonce="{% nonce %}">',
      '<script nonce="own">',
    ])
    expect(html).toContain('window.first = 1')
  }, 60_000)

  it('has it in the dev server', async () => {
    const config = createProject({ ...files, 'index.html': page(' ngCspNonce="abc"') })
    const server = await createServer({ ...config, server: { middlewareMode: true, ws: false } })
    try {
      const html = await server.transformIndexHtml('/', page(' ngCspNonce="abc"'))
      expect(tags(html)).toEqual([
        '<script type="module" src="/@vite/client" nonce="abc">',
        '<script nonce="abc">',
        '<style nonce="abc">',
        '<link rel="icon" href="data:,">',
        '<script nonce="own">',
        '<script type="module" src="/main.js" nonce="abc">',
      ])
    } finally {
      await server.close()
    }
  }, 60_000)

  it("is left to Vite's html.cspNonce", async () => {
    const config = createProject({ ...files, 'index.html': page(' ngCspNonce="abc"') })
    await build({ ...config, html: { cspNonce: 'def' } })
    const html = readFileSync(join(config.root!, 'dist/index.html'), 'utf-8')
    expect(html).toContain('<script nonce="def">')
    expect(html).not.toContain('nonce="abc">window')
  }, 60_000)

  it('is as it was without one', async () => {
    const config = createProject({ ...files, 'index.html': page('') })
    await build(config)
    const html = readFileSync(join(config.root!, 'dist/index.html'), 'utf-8')
    expect(tags(html)!.filter((tag) => tag.includes('nonce'))).toEqual(['<script nonce="own">'])
  }, 60_000)
})

describe('addNonce', () => {
  it.each([
    ['<script src="a.js"></script>', '<script src="a.js" nonce="abc"></script>'],
    ['<script src=a.js></script>', '<script src=a.js nonce="abc"></script>'],
    ['<SCRIPT ASYNC></SCRIPT>', '<SCRIPT ASYNC nonce="abc"></SCRIPT>'],
    ['<style\n>a{}</style>', '<style nonce="abc"\n>a{}</style>'],
    ['<script NONCE=""></script>', '<script NONCE=""></script>'],
    ['<link rel="stylesheet" href="a.css"/>', '<link rel="stylesheet" href="a.css" nonce="abc"/>'],
    [
      '<link rel=" Alternate STYLESHEET" href=a.css>',
      '<link rel=" Alternate STYLESHEET" href=a.css nonce="abc">',
    ],
    [
      '<link rel="modulepreload" href="a.js">',
      '<link rel="modulepreload" href="a.js" nonce="abc">',
    ],
    ['<link rel="preload" href="a.js">', '<link rel="preload" href="a.js">'],
    ['<link href="a.js">', '<link href="a.js">'],
    ['<!-- <script></script> -->', '<!-- <script></script> -->'],
    [
      '<script>"<style>"</script><style></style>',
      '<script nonce="abc">"<style>"</script><style nonce="abc"></style>',
    ],
    ['<svg><style></style></svg>', '<svg><style nonce="abc"></style></svg>'],
    // Text for parse5, as in a browser that runs scripts.
    ['<noscript><style></style></noscript>', '<noscript><style></style></noscript>'],
    ['<img alt="<script>">', '<img alt="<script>">'],
  ])('%s', (html, expected) => {
    const app = '<app-root ngCspNonce="abc"></app-root>'
    expect(addNonce(html + app)).toBe(expected + app)
    expect(addNonce(app + html)).toBe(app + expected)
    expect(addNonce(html)).toBe(html)
  })

  it('writes the value as an attribute', () => {
    expect(addNonce(`<a ngcspnonce='"&amp;<%= n %>'></a><script></script>`)).toBe(
      `<a ngcspnonce='"&amp;<%= n %>'></a><script nonce="&quot;&amp;<%= n %>"></script>`,
    )
  })
})
