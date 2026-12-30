/**
 * Component styles in Vite's dev server: preprocessing errors, dependencies of inline styles, JIT
 * mode and `url()`s.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { createServer as createHttpServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { createServer, normalizePath, type InlineConfig } from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

/** Starts a dev server for a new project of `files` that reads its modules from `root`. */
async function start(
  files: Record<string, string>,
  options: PluginOptions = {},
  config: InlineConfig = {},
) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'component-styles-dev-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  const server = await createServer({
    root: join(root, 'app'),
    configFile: false,
    logLevel: 'silent',
    server: { middlewareMode: true, ws: false, preTransformRequests: false, watch: null },
    optimizeDeps: { noDiscovery: true },
    ...config,
    plugins: [
      {
        // Nothing to resolve packages from in the temp root.
        name: 'external-packages',
        resolveId: (source) =>
          /^@angular\/|^tslib$/.test(source) ? { id: source, external: true } : null,
      },
      angular({ workspaceRoot: join(root, 'app'), zoneless: true, ...options }),
    ],
  })
  cleanups.push(() => server.close())
  const http = createHttpServer(server.middlewares).listen(0, '127.0.0.1')
  await new Promise((done) => http.once('listening', done))
  cleanups.push(() => http.close())
  const { port } = http.address() as AddressInfo
  const load = async (url: string) => (await fetch(`http://127.0.0.1:${port}${url}`)).text()
  const sent = vi.spyOn(server.environments.client.hot, 'send')

  return {
    root,
    /** The code of the module at `url`, or its error. */
    code: async (url: string) => (await server.transformRequest(url))!.code,
    /** Edits `file` as the watcher reports it and returns what the page is told. */
    edit: async (file: string, content: string): Promise<string[]> => {
      sent.mockClear()
      writeFileSync(join(root, file), content)
      server.watcher.emit('change', normalizePath(join(root, file)))
      // The handler of the event compiles the styles first. Every edit here is
      // one the page is told about; a second message comes right after.
      await vi.waitFor(() => expect(sent).toHaveBeenCalled(), 4_000)
      await new Promise((done) => setTimeout(done, 50))
      return sent.mock.calls.map(([message]) => {
        const { type, event } = message as unknown as { type: string; event?: string }
        return event ?? type
      })
    },
    /** The response of the server for `url`. */
    load,
    /** The HMR module of the component `id`. */
    update: (id: string) =>
      load(`/@ng/component?c=${encodeURIComponent(normalizePath(join(root, id)))}&t=${Date.now()}`),
  }
}

const component = (metadata: string) => `import { Component } from '@angular/core';
@Component({ selector: 'a', template: '<b></b>', ${metadata} })
export class A {}
`

describe('an error', () => {
  it('has the code of Angular and the file it is in', async () => {
    const { root, code } = await start({
      'app/a.ts': component('').replace("template: '<b></b>'", "templateUrl: './a.html'"),
      'app/a.html': '<b>\n  {{ a b }}</b>',
    })
    const error = await code('/a.ts').catch((e) => e)
    expect(error.message).toMatch(/^NG5002: Parser Error: .*\n\.\/a\.html:2:3$/)
    expect(error.id).toBe(normalizePath(join(root, 'app/a.html')))
    expect(error.loc).toMatchObject({ line: 2, column: 2 })
    expect(error.frame).toBe('1  |  <b>\n2  |    {{ a b }}</b>\n   |    ^')
  })
})

describe('a stylesheet that fails to compile', () => {
  it('is an error of the component until it is fixed', async () => {
    const { code, edit } = await start({
      'app/a.ts': component("styleUrl: './a.scss'"),
      'app/a.scss': '@use "./partial";',
      'app/_partial.scss': '.a { color: $nope }',
    })
    await expect(code('/a.ts')).rejects.toThrow('Undefined variable.')
    // Not cached.
    await expect(code('/a.ts')).rejects.toThrow('Undefined variable.')

    expect(await edit('app/_partial.scss', '.a { color: red }')).toContain('full-reload')
    expect(await code('/a.ts')).toContain('color: red')
  })

  it('reloads a page that shows the component', async () => {
    const { code, edit, update } = await start({
      'app/a.ts': component("styleUrl: './a.scss'"),
      'app/a.scss': '.a { color: red }',
    })
    expect(await code('/a.ts')).toContain('color: red')

    // The styles on the page stay, see 'an update that fails' in
    // dev-server-events.test.ts.
    expect(await edit('app/a.scss', '.a { color: $nope }')).toEqual(['angular:component-update'])
    expect(await update('app/a.ts@A')).toBe('')
    await expect(code('/a.ts')).rejects.toThrow('Undefined variable.')

    expect(await edit('app/a.scss', '.a { color: blue }')).toContain('full-reload')
    expect(await code('/a.ts')).toContain('color: blue')
  })
})

describe('inline styles', () => {
  it('update with the files they import', async () => {
    const { code, edit, update } = await start(
      {
        'app/a.ts': component(`styles: '@use "./partial"; .a { .b { color: partial.$c } }'`),
        'app/_partial.scss': '$c: red;',
      },
      { inlineStylesExtension: 'scss' },
    )
    expect(await code('/a.ts')).toContain('.b[_ngcontent-%COMP%] {\\n  color: red;')

    expect(await edit('app/_partial.scss', '$c: blue;')).toEqual(['angular:component-update'])
    expect(await update('app/a.ts@A')).toContain('.b[_ngcontent-%COMP%] {\\n  color: blue;')
    expect(await code('/a.ts')).toContain('color: blue')

    const source = component("styles: '.a { .c { color: green } }'")
    expect(await edit('app/a.ts', source)).toEqual(['angular:component-update'])
    expect(await update('app/a.ts@A')).toContain('.c[_ngcontent-%COMP%] {\\n  color: green;')
  })
})

describe('JIT', () => {
  it.each([
    ['in JIT mode', { jit: true }, ''],
    ['of a component with `jit: true`', {}, 'jit: true, '],
  ])('compiles styles %s, and again after an edit', async (_, options, metadata) => {
    const { code, edit, load } = await start(
      {
        'app/a.ts': component(`${metadata}styleUrl: './a.scss', styles: ['.i { .j { top: 0 } }']`),
        'app/a.scss': '@use "./partial"; .a { .b { color: partial.$c } }',
        'app/_partial.scss': '$c: red;',
      },
      { ...options, inlineStylesExtension: 'scss' },
    )
    const styleModules = async () => {
      const imports = (await code('/a.ts')).matchAll(/from "(\/@id\/[^"]*angular:jit:[^"]*)"/g)
      return Promise.all([...imports].map(([, url]) => load(url!)))
    }
    const styles = (await styleModules()).join()
    expect(styles).toContain('.a .b {\\n  color: red;')
    expect(styles).toContain('.i .j {\\n  top: 0;')
    expect(await edit('app/_partial.scss', '$c: blue;')).toContain('full-reload')
    expect((await styleModules()).join()).toContain('color: blue;')
    expect(await edit('app/a.scss', '.a { color: green }')).toContain('full-reload')
    expect((await styleModules()).join()).toContain('color: green')
  })
})

describe('url()', () => {
  it('is the URL the dev server serves the file at', async () => {
    const { root, code, edit, update } = await start(
      {
        'app/c/a.ts': component("styleUrl: './css/a.css'"),
        'app/c/css/a.css': '.a { background: url(./a.svg#id), url("../../../lib/b.png") }',
        'app/c/css/a.svg': '<svg/>',
        'lib/b.png': 'png',
      },
      {},
      { base: '/base/' },
    )
    const urls = [
      'url("/base/c/css/a.svg#id")',
      `url("/base/@fs${encodeURI(normalizePath(join(root, 'lib/b.png'))).replace(/^(?!\/)/, '/')}")`,
    ].map((url) => JSON.stringify(url).slice(1, -1))
    for (const url of urls) expect(await code('/c/a.ts')).toContain(url)

    await edit('app/c/css/a.css', '.a { top: 0; background: url(./a.svg#id) }')
    expect(await update('app/c/a.ts@A')).toContain(urls[0])
  })

  it('leads to a file of publicDir below the base', async () => {
    const files = {
      'app/a.ts': component("styleUrl: './a.css'"),
      'app/a.css': '.a { background: url(/a.svg#id), url(/nope.svg), url("//cdn.test/a.svg") }',
      'app/public/a.svg': '<svg/>',
    }
    const { code, load, edit, update } = await start(files, {}, { base: '/base/' })
    const styles = await code('/a.ts')
    for (const url of ['url(\\"/base/a.svg#id\\")', 'url(/nope.svg)', '//cdn.test/a.svg']) {
      expect(styles).toContain(url)
    }
    expect(await load('/base/a.svg')).toBe('<svg/>')
    await edit('app/a.css', '.a { top: 0; background: url(/a.svg) }')
    expect(await update('app/a.ts@A')).toContain('url(\\"/base/a.svg\\")')
    expect(await (await start(files)).code('/a.ts')).toContain('url(/a.svg#id)')
  })

  // The dev server does not serve such a file.
  it('has the file when there is a `#` in its path', async () => {
    const { code } = await start({
      'app/a.ts': component(`styleUrl: './c#/a.css'`),
      'app/c#/a.css': '.a { background: url("./a.svg#id") }',
      'app/c#/a.svg': '<svg/>',
    })
    expect(await code('/a.ts')).toContain('data:image/svg+xml;base64,PHN2Zy8+#id')
  })

  it('has an inlined file as it is after an edit', async () => {
    const inlined = (text: string) => `base64,${Buffer.from(text).toString('base64')}`
    const { code, edit, update } = await start({
      'app/a.ts': component(
        `styleUrl: './c#/a.css', styles: 'i { background: url("./c#/b.svg") }'`,
      ),
      'app/c#/a.css': '.a { background: url("./a.svg") }',
      'app/c#/a.svg': '<svg>1</svg>',
      'app/c#/b.svg': '<svg>2</svg>',
    })
    const both = async (js: Promise<string>, a: string, b: string) => {
      const text = await js
      expect(text).toContain(inlined(a))
      expect(text).toContain(inlined(b))
    }
    await both(code('/a.ts'), '<svg>1</svg>', '<svg>2</svg>')
    expect(await edit('app/c#/a.svg', '<svg>3</svg>')).toEqual(['angular:component-update'])
    await both(update('app/a.ts@A'), '<svg>3</svg>', '<svg>2</svg>')
    expect(await edit('app/c#/b.svg', '<svg>4</svg>')).toEqual(['angular:component-update'])
    await both(update('app/a.ts@A'), '<svg>3</svg>', '<svg>4</svg>')

    // One that the stylesheet has since an edit.
    await edit('app/c#/a.css', '.a { background: url("./b.svg") }')
    await both(update('app/a.ts@A'), '<svg>4</svg>', '<svg>4</svg>')
    expect(await edit('app/c#/b.svg', '<svg>5</svg>')).toEqual(['angular:component-update'])
    await both(update('app/a.ts@A'), '<svg>5</svg>', '<svg>5</svg>')
  })

  it('is relative to the imported stylesheet that has it', async () => {
    const { code, edit, update } = await start(
      {
        'app/a.ts': component(`styleUrl: './a.css', styles: ['@import "./theme/inline.css";']`),
        'app/a.css': '@import "./theme/theme.css"; .a { background: url(./own.png) }',
        'app/theme/theme.css': '.t { background: url(./own.png), url(only.png) }',
        'app/theme/inline.css': '.i { background: url("./only.png") }',
        'app/own.png': '1',
        'app/theme/own.png': '2',
        'app/theme/only.png': '3',
      },
      { emitClassMetadata: false },
    )
    const urls = async (js: Promise<string>) =>
      (await js).match(/url\([^)]*\)/g)!.map((url) => url.replaceAll('\\', ''))
    const [own, themeOwn, only] = ['/own.png', '/theme/own.png', '/theme/only.png'].map(
      (url) => `url("${url}")`,
    )
    expect(await urls(code('/a.ts'))).toEqual([themeOwn, only, own, only])

    await edit('app/theme/theme.css', '.t { background: url(only.png), url(./own.png) }')
    expect(await urls(update('app/a.ts@A'))).toEqual([only, themeOwn, own, only])
  })
})
