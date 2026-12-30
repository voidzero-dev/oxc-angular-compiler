/**
 * `src/server.ts` in the dev server, with a small stand-in for `@angular/ssr`:
 * `vite` renders pages with its `reqHandler`, as `ng serve` does
 * (@angular/build src/tools/vite/middlewares/ssr-middleware.ts).
 */
import { readFileSync, writeFileSync } from 'node:fs'
import { createServer as createHttpServer, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import {
  createLogger,
  createServer,
  type HotPayload,
  type InlineConfig,
  normalizePath,
  type Plugin,
  type RunnableDevEnvironment,
} from 'vite'
import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { ssrManifestPlugin } from '../vite-plugin/angular-ssr-manifest-plugin.js'
import { angular } from '../vite-plugin/index.js'
import { app, PAGE, project } from './fixtures/angular-ssr.js'

// The builds and servers of one test can take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

/** src/server.ts as `ng new --ssr` writes it, without express. */
const SERVER = `
  import { AngularNodeAppEngine, createNodeRequestHandler, writeResponseToNodeResponse, createWebRequestFromNodeRequest } from '@angular/ssr/node'
  const engine = new AngularNodeAppEngine()
  export const reqHandler = createNodeRequestHandler((req, res, next) => {
    if (req.url.startsWith('/api/')) return res.end('api ' + req.url)
    if (req.url === '/hosts') return res.end(JSON.stringify(AngularNodeAppEngine.hosts))
    engine.handle(createWebRequestFromNodeRequest(req))
      .then((response) => (response ? writeResponseToNodeResponse(response, res) : next()))
      .catch(next)
  })
`

const WEB_SERVER = `
  import { AngularAppEngine, createRequestHandler } from '@angular/ssr'
  const engine = new AngularAppEngine()
  export const reqHandler = createRequestHandler((request) => engine.handle(request))
`

/** main.server.ts whose pages are the page of the server with their path in the root. */
const MAIN = app(
  `{ route: '/', renderMode: RenderMode.Prerender },
   { route: '/created', renderMode: RenderMode.Server, status: 201 },
   { route: '/client', renderMode: RenderMode.Client },
   { route: '/broken', renderMode: RenderMode.Server },
   { route: '/app/sub', renderMode: RenderMode.Prerender }`,
  `async render(path, request, page) {
    if (path === '/broken') throw new Error('cannot render')
    return (await page()).replace('<app-root>', '<app-root>server ' + path)
  }`,
)

const FILES = { 'src/server.ts': SERVER, 'src/main.server.ts': MAIN }

async function start(root: string, { plugins, server, ...config }: InlineConfig = {}) {
  const warnings: string[] = []
  const customLogger = createLogger('silent')
  customLogger.warn = customLogger.warnOnce = (message) => void warnings.push(message)
  const vite = await createServer({
    configFile: false,
    root,
    customLogger,
    plugins: plugins ?? [ssrManifestPlugin({})],
    environments: {
      ssr: { build: { rolldownOptions: { input: { server: 'src/server.ts' } } } },
    },
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { port: 0, host: 'localhost', watch: null, ...server },
    ...config,
  })
  onTestFinished(() => vite.close())
  if (!vite.httpServer) return { vite, warnings, url: '' }
  await vite.listen()
  const { port } = vite.httpServer.address() as AddressInfo
  return { vite, warnings, url: `http://localhost:${port}` }
}

async function get(url: string, init?: RequestInit) {
  const response = await fetch(url, init)
  return { status: response.status, headers: response.headers, text: await response.text() }
}

describe('src/server.ts in the dev server', () => {
  it('renders the pages, with what Vite and its plugins add to them', async () => {
    const root = project({ ...FILES, 'other.html': '<html><body>other page</body></html>' })
    const seen: unknown[] = []
    const { url, warnings } = await start(root, {
      plugins: [
        ssrManifestPlugin({}),
        {
          name: 'html',
          transformIndexHtml(html, { path, originalUrl, server }) {
            seen.push([path, originalUrl, !!server])
            return html.replace('</head>', '<meta name="plugin"></head>')
          },
        },
      ],
      server: { headers: { 'x-dev': 'yes' } },
    })

    // A prerender route is rendered on request, as in `ng serve`.
    const home = await get(url)
    expect(home.status).toBe(200)
    expect(home.headers.get('x-dev')).toBe('yes')
    expect(home.text).toContain('<app-root>server /</app-root>')
    expect(home.text).toContain('<script type="module" src="/@vite/client"></script>')
    expect(home.text).toContain('<meta name="plugin">')
    expect(home.text).toContain('id="ng-event-dispatch-contract">contract()</script>')
    expect(home.text).toContain('src="/main.js"')

    const created = await get(`${url}/created?a=1`)
    expect(created.status).toBe(201)
    expect(created.text).toContain('<app-root>server /created</app-root>')
    // The paths that Vite gives for its own page.
    expect(seen).toEqual([
      ['/index.html', '/', true],
      ['/index.html', '/created?a=1', true],
    ])

    const client = await get(`${url}/client`)
    expect(client.text).toContain('<body class="b" ngcm=""><app-root></app-root>')
    expect(client.text).toContain('/@vite/client')

    // The routes of the server, whatever the request accepts.
    expect((await get(`${url}/api/a?b=1`)).text).toBe('api /api/a?b=1')
    expect((await get(`${url}/api/a`, { method: 'POST' })).text).toBe('api /api/a')

    // What the server does not answer is not the page of the client.
    expect((await get(`${url}/unknown`)).status).toBe(404)
    // Vite serves its own files.
    expect((await get(`${url}/main.js`)).text).toContain('document.title = "client"')
    expect((await get(`${url}/other.html`)).text).toContain('other page')
    expect((await get(`${url}/other`)).text).toContain('other page')

    const broken = await get(`${url}/broken`)
    expect(broken.status).toBe(500)
    expect(broken.text).toContain('cannot render')
    expect(warnings).toEqual([])
  })

  it('renders into the HTML input of the client', async () => {
    const root = project({
      ...FILES,
      'index.html': '<html><body>another page</body></html>',
      'src/index.oxc.html': PAGE.replace('src="/main.js"', 'src="./main.js"').replace(
        '</head>',
        '<link rel="icon" href="favicon.ico"><meta name="mode" content="%MODE%"></head>',
      ),
      'src/main.js': '',
    })
    const { url, vite, warnings } = await start(root, {
      environments: {
        client: { build: { rolldownOptions: { input: 'src/index.oxc.html' } } },
        ssr: { build: { rolldownOptions: { input: { server: 'src/server.ts' } } } },
      },
    })
    for (const path of ['/', '/created']) {
      const { text } = await get(url + path)
      expect(text).toContain(`<app-root>server ${path}</app-root>`)
      // The file next to the page, and the one that is not there but may be in `public`.
      expect(text).toContain('src="/src/main.js"')
      expect(text).toContain('href="favicon.ico"')
      expect(text).toContain('<base href="/">')
      expect(text).toContain('/@vite/client')
    }
    expect(warnings).toEqual([])

    const page = join(root, 'src/index.oxc.html')
    writeFileSync(page, readFileSync(page, 'utf-8').replace('class="b"', 'class="changed"'))
    vite.watcher.emit('change', normalizePath(page))
    await vi.waitFor(async () => expect((await get(url)).text).toContain('class="changed"'), 10_000)
  })

  it('finds an HTML input that starts at the root, as Vite does', async () => {
    const root = project({
      ...FILES,
      'src/app.html': PAGE.replace('class="b"', 'class="app"'),
    })
    const absolute = normalizePath(join(root, 'src/app.html'))
    for (const [input, text] of [
      ['/index.html', 'class="b"'],
      [{ main: '/src/app.html' }, 'class="app"'],
      [absolute, 'class="app"'],
    ] as const) {
      const { url, warnings } = await start(root, {
        environments: {
          client: { build: { rolldownOptions: { input } } },
          ssr: { build: { rolldownOptions: { input: { server: 'src/server.ts' } } } },
        },
      })
      const { text: page } = await get(url)
      expect(page).toContain(text)
      expect(page).toContain('src="/main.js"')
      expect(warnings).toEqual([])
    }
    // The `input` of an environment, since Vite 8.3.
    const { url, vite } = await start(root, {
      environments: {
        client: { input: 'src/app.html' } as object,
        ssr: { build: { rolldownOptions: { input: { server: 'src/server.ts' } } } },
      },
    })
    if (!('input' in vite.environments.client.config)) return
    expect((await get(url)).text).toContain('class="app"')
  })

  it('renders with the changed files', async () => {
    const root = project(FILES)
    const { url, vite } = await start(root)
    const change = (file: string, from: string, to: string) => {
      const path = join(root, file)
      writeFileSync(path, readFileSync(path, 'utf-8').replace(from, to))
      vite.watcher.emit('change', normalizePath(path))
    }
    const expectPage = (text: string) =>
      vi.waitFor(async () => expect((await get(url)).text).toContain(text), 10_000)

    await expectPage('<app-root>server /')
    change('index.html', 'class="b"', 'class="changed"')
    await expectPage('class="changed"')
    change('src/main.server.ts', "'<app-root>server '", "'<app-root>new '")
    await expectPage('<app-root>new /')
    const { text } = await get(url)
    expect(text.match(/@vite\/client/g)).toHaveLength(1)

    change('src/server.ts', "'api '", "'new api '")
    await vi.waitFor(
      async () => expect((await get(`${url}/api/a`)).text).toBe('new api /api/a'),
      10_000,
    )
  })

  it('renders a component that the open page is updated of', async () => {
    const component = (name: string, metadata: string) => `
      @Component({ selector: 'app-${name.toLowerCase()}', ${metadata} }) export class ${name} {}`
    const cmp = (b: string) => `import { Component } from '@angular/core'
      import { TITLE } from './title.js'
      ${component('A', "templateUrl: './a.html', styleUrl: './a.css', host: { title: TITLE }")}
      ${component('B', `template: '${b}'`)}`
    const root = project({
      'src/server.ts': SERVER,
      'src/a.html': 'html-1',
      'src/a.css': 'a { left: 1px }',
      'src/title.ts': "export const TITLE = 'title-1'",
      'src/cmp.ts': cmp('b-1'),
      'src/main.server.ts': app(
        `{ route: '/', renderMode: RenderMode.Server }`,
        `async render(path, request, page) {
          const { A, B } = await import('./cmp')
          const text = [A, B].map(({ ɵcmp }) => [ɵcmp.template, ɵcmp.styles, ɵcmp.hostAttrs].join())
          return (await page()).replace('<app-root>', () => '<app-root>' + text)
        }`,
      ),
    })
    const core = pathToFileURL(fileURLToPath(import.meta.resolve('@angular/core'))).href
    const { url, vite } = await start(root, {
      plugins: [
        {
          name: 'installed-core',
          enforce: 'pre',
          resolveId: (id) => (id === '@angular/core' ? { id: core, external: true } : null),
        },
        angular({ zoneless: true, workspaceRoot: root }),
      ],
    })
    const sent = vi.spyOn(vite.environments.client.hot, 'send')
    /** The components that the open page loads an update of, or that it reloads. */
    const change = async (file: string, content: string) => {
      sent.mockClear()
      writeFileSync(join(root, file), content)
      vite.watcher.emit('change', normalizePath(join(root, file)))
      const messages = await vi.waitFor(() => {
        const messages = sent.mock.calls.map(([message]) => message as unknown as HotPayload)
        expect(messages.map(({ type }) => type)).toEqual(
          expect.arrayContaining([expect.stringMatching(/^(?:custom|full-reload)$/)]),
        )
        return messages
      }, 10_000)
      if (messages.some(({ type }) => type === 'full-reload')) return 'reload'
      const updated: string[] = []
      for (const message of messages) {
        if (message.type !== 'custom') continue
        const { id, timestamp } = message.data
        updated.push(decodeURIComponent(id).split('@')[1]!)
        expect((await get(`${url}/@ng/component?c=${id}&t=${timestamp}`)).text).not.toBe('')
      }
      return updated.join()
    }
    const expectPage = async (...texts: string[]) => {
      const { text } = await get(url)
      for (const expected of texts) expect(text).toContain(expected)
    }

    await expectPage('html-1', 'left: 1px', 'title-1', 'b-1')
    // What a browser loads.
    await vite.environments.client.transformRequest('/src/cmp.ts')
    expect(await change('src/a.html', 'html-2')).toBe('A')
    await expectPage('html-2', 'left: 1px', 'title-1', 'b-1')
    expect(await change('src/a.css', 'a { left: 2px }')).toBe('A')
    await expectPage('html-2', 'left: 2px', 'title-1', 'b-1')
    expect(await change('src/cmp.ts', cmp('b-2'))).toBe('B')
    await expectPage('html-2', 'left: 2px', 'title-1', 'b-2')
    // A value of another file is no template or style.
    expect(await change('src/title.ts', "export const TITLE = 'title-2'")).toBe('reload')
    await expectPage('html-2', 'left: 2px', 'title-2', 'b-2')
  })

  it('renders after a restart, and leaves nothing behind when it closes', async () => {
    const globals = () => Object.keys(globalThis).filter((name) => name.startsWith('__oxc_'))
    const root = project(FILES)
    const { url, vite } = await start(root)
    expect((await get(url)).text).toContain('/@vite/client')
    expect(globals()).toHaveLength(1)
    await vite.restart()
    const { text } = await get(url)
    expect(text).toContain('<app-root>server /')
    expect(text.match(/@vite\/client/g)).toHaveLength(1)
    expect(globals()).toHaveLength(1)
    await vite.close()
    expect(globals()).toEqual([])
  })

  it('renders with a web request handler', async () => {
    const { url, vite } = await start(project({ ...FILES, 'src/server.ts': WEB_SERVER }))
    const created = await get(`${url}/created`)
    expect(created.status).toBe(201)
    expect(created.text).toContain('<app-root>server /created</app-root>')
    expect(created.text).toContain('/@vite/client')
    expect((await get(`${url}/unknown`)).status).toBe(404)

    // Vite loads the server anew, with all that was loaded for it.
    const ssr = vite.environments.ssr as RunnableDevEnvironment
    const loaded = vi.spyOn(ssr.runner, 'import')
    const logged = vi.spyOn(vite.config.logger, 'error')
    ssr.hot.send({ type: 'full-reload' })
    await vi.waitFor(() => expect(loaded).toHaveBeenCalledTimes(2), 10_000)
    await Promise.allSettled(loaded.mock.results.map(({ value }) => value))
    expect((await get(`${url}/created`)).status).toBe(201)
    expect(logged).not.toHaveBeenCalled()
  })

  it.each([
    ['node', SERVER],
    ['web', WEB_SERVER],
  ])('renders again what fails because files changed meanwhile: %s', async (_, server) => {
    // What the old server loads after the change comes with a second copy of Angular.
    let fail = (_error: Error) => {}
    const failure = new Promise<never>((_resolve, reject) => (fail = reject))
    const [render, load] = [vi.fn(() => failure), vi.fn()]
    vi.stubGlobal('__test', { render, load })
    onTestFinished(() => void vi.unstubAllGlobals())
    const root = project({
      'src/server.ts': `${server}\n__test.load()`,
      'src/main.server.ts': app(
        "{ route: '/', renderMode: RenderMode.Server }",
        'render: () => __test.render()',
      ),
    })
    const { url, vite } = await start(root)
    const page = get(url)
    const posted = get(url, { method: 'POST' })
    await vi.waitFor(() => expect(render).toHaveBeenCalledTimes(2), 10_000)

    const file = join(root, 'src/main.server.ts')
    writeFileSync(file, MAIN)
    vite.watcher.emit('change', normalizePath(file))
    await vi.waitFor(() => expect(load).toHaveBeenCalledTimes(2), 10_000)
    fail(new Error('No provider found'))
    expect(await page).toMatchObject({
      status: 200,
      text: expect.stringContaining('<app-root>server /</app-root>'),
    })
    // Its body has been read.
    expect((await posted).status).toBe(500)
  })

  it('shows no error of a request that the browser aborted', async () => {
    const handle = vi.fn((res: ServerResponse, next: (error: Error) => void) => {
      res.once('close', () => next(new Error('This operation was aborted')))
    })
    vi.stubGlobal('__handle', handle)
    onTestFinished(() => void vi.unstubAllGlobals())
    const server = SERVER.replace(
      'engine.handle',
      "if (req.url === '/slow') return __handle(res, next)\n    engine.handle",
    )
    const { url, vite } = await start(project({ ...FILES, 'src/server.ts': server }))
    const shown = vi.spyOn(vite.environments.client.hot, 'send')
    const abort = new AbortController()
    const slow = get(`${url}/slow`, { signal: abort.signal })
    await vi.waitFor(() => expect(handle).toHaveBeenCalled(), 10_000)
    const closed = new Promise((resolve) => handle.mock.calls[0]![0].once('close', resolve))
    abort.abort()
    await expect(slow).rejects.toThrow()
    await closed
    expect((await get(url)).status).toBe(200)
    expect(shown).not.toHaveBeenCalledWith(expect.objectContaining({ type: 'error' }))
  })

  it('serves the app at the base', async () => {
    const root = project({ ...FILES, 'index.html': PAGE.replace('href="/"', 'href="/app/"') })
    const { url } = await start(root, { base: '/app/' })
    const page = await get(`${url}/app/sub`)
    expect(page.text).toContain('<app-root>server /app/sub</app-root>')
    expect(page.text).toContain('src="/app/@vite/client"')
    // As in `ng serve`: without the base, like the other middleware of Vite.
    expect((await get(`${url}/app/api/a`)).text).toBe('api /api/a')
  })

  it('fills in the variables of index.html', async () => {
    const root = project({
      ...FILES,
      '.env': 'VITE_TITLE=a title',
      'index.html': PAGE.replace(
        '<base href="/">',
        '<base href="%BASE_URL%"><meta content="%MODE%, %VITE_TITLE%, %DEFINED%, %OTHER%, 10%">',
      ),
    })
    const { url } = await start(root, {
      base: '/app/',
      define: { 'import.meta.env.DEFINED': '"defined"' },
    })
    const page = await get(`${url}/app/sub`)
    expect(page.status).toBe(200)
    expect(page.text).toContain('<base href="/app/">')
    expect(page.text).toContain('content="development, a title, defined, %OTHER%, 10%"')
  })

  it('answers requests outside the base with the server', async () => {
    const files = { 'index.html': PAGE.replace('href="/"', 'href="/app/"') }
    const { url } = await start(project({ ...FILES, ...files }), { base: '/app/' })
    const accept = 'text/html'
    expect((await get(`${url}/api/a?b=1`)).text).toBe('api /api/a?b=1')
    expect((await get(`${url}/api/a`, { method: 'POST' })).text).toBe('api /api/a')
    expect((await get(`${url}/api/a`, { headers: { accept } })).text).toBe('api /api/a')
    // Only the root goes to the app.
    for (const path of ['/', '/index.html?a=1']) {
      const response = await fetch(url + path, { redirect: 'manual' })
      expect(response.status).toBe(302)
      expect(response.headers.get('location')).toBe(path === '/' ? '/app/' : '/app/?a=1')
    }
    expect((await get(`${url}/unknown`)).text).not.toContain('did you mean to visit')

    // Without a server, Vite says what the base is.
    const client = await start(project(files), { base: '/app/', environments: {} })
    const server = await start(
      project({ ...files, 'src/main.server.ts': MAIN, 'src/server.ts': 'export {}' }),
      { base: '/app/' },
    )
    for (const { url } of [client, server]) {
      const { status, text } = await get(`${url}/api/a`)
      expect(status).toBe(404)
      expect(text).toContain('did you mean to visit /app/api/a')
    }
  })

  it('leaves OPTIONS requests to the server', async () => {
    const options = async (root: string, config: InlineConfig = {}, path = '/api/a') => {
      const { url } = await start(root, config)
      const { status, headers, text } = await get(url + path, { method: 'OPTIONS' })
      expect(headers.has('access-control-allow-methods')).toBe(config.server?.cors !== false)
      return [status, text]
    }
    const root = project(FILES)
    expect(await options(root)).toEqual([200, 'api /api/a'])
    expect(await options(root, { base: '/app/' })).toEqual([200, 'api /api/a'])
    expect(await options(root, { base: '/app/' }, '/app/api/a')).toEqual([200, 'api /api/a'])

    // Vite answers them if the project says how, or if there is no such server.
    const vite = [204, '']
    expect(await options(root, { server: { cors: true } })).toEqual(vite)
    expect(await options(root, { server: { cors: { origin: '*' } } })).toEqual(vite)
    expect(await options(root, { server: { cors: false } })).toEqual([200, 'api /api/a'])
    const cors = (order?: 'post'): Plugin => ({
      name: 'cors',
      config: { order, handler: () => ({ server: { cors: { origin: '*' } } }) },
    })
    for (const plugin of [cors(), cors('post')]) {
      expect(await options(root, { plugins: [plugin, ssrManifestPlugin({})] })).toEqual(vite)
    }
    expect(await options(root, { environments: {} })).toEqual(vite)
    const other = { 'src/main.server.ts': MAIN, 'src/server.ts': 'export {}' }
    expect(await options(project(other))).toEqual(vite)
  })

  it('allows the hosts of the dev server', async () => {
    const root = project(FILES)
    const hosts = async (server: InlineConfig['server']) => {
      const { url } = await start(root, { server })
      return JSON.parse((await get(`${url}/hosts`)).text)
    }
    expect(await hosts({ allowedHosts: ['a.test', '.b.test'] })).toEqual([
      'a.test',
      '*.b.test',
      'localhost',
    ])
    expect(await hosts({ allowedHosts: true })).toBe(true)
  })

  it('leaves the pages to the client without a `reqHandler`', async () => {
    // Loading a server that does not say that it handles requests could start it.
    const starts = project({
      'src/main.server.ts': MAIN,
      'src/server.ts': `globalThis.__started = true`,
    })
    const page = await start(starts)
    expect((await get(`${page.url}/any`)).text).toContain('<app-root></app-root>')
    expect('__started' in globalThis).toBe(false)
    expect(page.warnings).toEqual([])

    const unknown = project({
      'src/main.server.ts': MAIN,
      'src/server.ts': `export const reqHandler = () => {}`,
    })
    const { url, warnings } = await start(unknown)
    for (let i = 0; i < 2; i++) {
      const { status, text } = await get(`${url}/any`)
      expect(status).toBe(200)
      expect(text).toContain('<app-root></app-root>')
    }
    expect(warnings).toEqual([expect.stringContaining("The 'reqHandler' export of src/server.ts")])

    // No server at all.
    const client = await start(project({}), { environments: {} })
    expect((await get(`${client.url}/any`)).text).toContain('<app-root></app-root>')
  })

  it('leaves the requests to a server or plugin that renders itself', async () => {
    const root = project(FILES)

    // A plugin, before or after this one.
    const own: Plugin = {
      name: 'own-ssr',
      configureServer: (server) => () => {
        server.middlewares.use((req, res) => res.end(`own ${req.originalUrl}`))
      },
    }
    for (const plugins of [
      [own, ssrManifestPlugin({})],
      [ssrManifestPlugin({}), own],
    ]) {
      const { url } = await start(root, { plugins })
      expect((await get(`${url}/created`)).text).toBe('own /created')
    }

    // Middleware mode, with the handler of src/server.ts.
    const http = createHttpServer()
    const { vite } = await start(root, {
      appType: 'custom',
      plugins: [angular({ zoneless: true, workspaceRoot: root })],
      server: { middlewareMode: true, ws: false },
    })
    http.on('request', (req, res) => {
      vite.middlewares(req, res, async () => {
        if (req.url === '/own') return res.end('own')
        const { reqHandler } = await vite.ssrLoadModule('/src/server.ts')
        reqHandler(req, res, () => {
          res.statusCode = 404
          res.end('own 404')
        })
      })
    })
    await new Promise<void>((resolve) => http.listen(0, 'localhost', resolve))
    onTestFinished(() => void http.close())
    const url = `http://localhost:${(http.address() as AddressInfo).port}`
    expect((await get(`${url}/own`)).text).toBe('own')
    expect((await get(`${url}/own`, { method: 'OPTIONS' })).status).toBe(204)
    expect((await get(`${url}/unknown`)).text).toBe('own 404')
    const page = await get(`${url}/created`)
    expect(page.status).toBe(201)
    expect(page.text).toContain('<app-root>server /created</app-root>')
    expect(page.text).toContain('/@vite/client')
  })
})
