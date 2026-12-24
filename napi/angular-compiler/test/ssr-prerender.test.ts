/**
 * Prerendering in the SSR manifest plugin, with a small stand-in for
 * `@angular/ssr`: the build renders the `RenderMode.Prerender` routes to files,
 * and gives them to the server, as `ng build` with an `outputMode` does
 * (@angular/build src/utils/server-rendering/prerender.ts).
 */
import { execFileSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { createBuilder, createLogger } from 'vite'
import { describe, expect, it, onTestFinished } from 'vitest'

import {
  ssrManifestPlugin,
  type SsrManifestPluginOptions,
} from '../vite-plugin/angular-ssr-manifest-plugin.js'

/**
 * `@angular/ssr`, as far as prerendering uses it. The app is the default export
 * of main.server.ts: `routes`, or `extract(options)` for all that the
 * extraction gives, and `render(path, request)`.
 */
const SSR = `
  let manifest, engine, serverApp
  export function ɵsetAngularAppManifest(value) { manifest = value }
  export function ɵsetAngularAppEngineManifest(value) { engine = value }
  export const RenderMode = { Server: 0, Client: 1, Prerender: 2 }

  export async function ɵextractRoutesAndCreateRouteTree(options) {
    const app = await options.manifest.bootstrap()
    const extracted = await (app.extract?.(options) ?? { routes: app.routes })
    return { errors: [], ...extracted, routeTree: { toObject: () => extracted.routes ?? [] } }
  }

  class AngularServerApp {
    constructor(options) { this.allowStaticRouteRender = options?.allowStaticRouteRender ?? false }
    async handle(request) {
      const app = await manifest.bootstrap()
      const path = decodeURIComponent(new URL(request.url).pathname)
      const routes = manifest.routes ?? app.routes
      const route = routes.find((r) => r.route === path) ?? routes.find((r) => r.route === '/**')
      if (!route) return null
      if (route.redirectTo) return new Response(null, { status: 302, headers: { Location: route.redirectTo } })
      if (route.renderMode === 2) {
        let name = path.replace(/\\/$/, '') + '/index.html'
        if (manifest.baseHref.length > 1 && name.startsWith(manifest.baseHref)) name = name.slice(manifest.baseHref.length)
        const asset = manifest.assets[name.replace(/^\\//, '')]
        if (asset) return new Response(await asset.text(), { headers: { 'x-size': asset.size, 'x-hash': asset.hash } })
        if (!this.allowStaticRouteRender) return null
      }
      return new Response(await app.render(path, request))
    }
  }
  export function ɵgetOrCreateAngularServerApp(options) { return (serverApp ??= new AngularServerApp(options)) }
  export function ɵdestroyAngularServerApp() { serverApp = undefined }
  export class AngularAppEngine {
    async handle(request) {
      const { ɵgetOrCreateAngularServerApp } = await engine.entryPoints['']()
      return ɵgetOrCreateAngularServerApp({ allowStaticRouteRender: false }).handle(request)
    }
  }
`

const PAGE =
  '<html><head><base href="/"></head><body class="b"><app-root></app-root><script type="module" src="/main.js"></script></body></html>'

const SERVER = `
  import { AngularAppEngine } from '@angular/ssr'
  const engine = new AngularAppEngine()
  export const handle = (request) => engine.handle(request)
`

/** main.server.ts with these routes, whose pages show their path. */
const app = (routes: string, more = '') => `
  import { RenderMode } from '@angular/ssr'
  export default {
    routes: [${routes}],
    render: (path) => \`<app-root ng-server-context="ssg">page \${path}</app-root>\`,
    ${more}
  }
`
const rendered = (path: string) => `<app-root ng-server-context="ssg">page ${path}</app-root>`

const PRERENDER_ALL = app(`
  { route: '/', renderMode: RenderMode.Prerender },
  { route: '/item/3', renderMode: RenderMode.Prerender, headers: { a: 'b' } },
  { route: '/item/*', renderMode: RenderMode.Server },
  { route: '/old', renderMode: RenderMode.Prerender, redirectTo: '/item/3' },
  { route: '/**', renderMode: RenderMode.Prerender },
`)

function project(files: Record<string, string>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-ssg-')))
  onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  const all: Record<string, string> = {
    'package.json': '{ "type": "module" }',
    'index.html': PAGE,
    'main.js': 'document.title = "client"',
    'node_modules/@angular/ssr/package.json':
      '{ "name": "@angular/ssr", "type": "module", "exports": "./index.mjs" }',
    'node_modules/@angular/ssr/index.mjs': SSR,
    'node_modules/@angular/core/package.json': '{ "name": "@angular/core" }',
    'node_modules/@angular/core/event-dispatch-contract.min.js': 'contract()',
    'src/server.ts': SERVER,
    ...files,
  }
  for (const [file, content] of Object.entries(all)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return root
}

interface BuildOptions extends SsrManifestPluginOptions {
  /** The environments to build, in this order. */
  build?: ('client' | 'ssr')[]
  base?: string
  /** Build in watch mode, for one round. */
  watch?: boolean
}

/** Builds the environments, as `vite build --app` or a build of each does. */
async function build(
  root: string,
  { build = ['client', 'ssr'], base, watch, ...options }: BuildOptions,
) {
  const messages: string[] = []
  const customLogger = createLogger('silent')
  customLogger.info = (message) => {
    if (message.startsWith('Prerendered')) messages.push(message)
  }
  customLogger.warn = (message) => void messages.push(message)
  const builder = await createBuilder({
    configFile: false,
    root,
    base,
    logLevel: 'silent',
    customLogger,
    plugins: [ssrManifestPlugin({ inlineCriticalCss: false, ...options })],
    builder: build.length > 1 ? {} : undefined,
    build: { watch: watch ? {} : null },
    environments: {
      client: { build: { outDir: 'dist/browser' } },
      ssr: {
        build: {
          outDir: 'dist/server',
          emptyOutDir: true,
          sourcemap: true,
          rolldownOptions: {
            input: join(root, 'src/server.ts'),
            output: { entryFileNames: 'server.mjs' },
          },
        },
      },
    },
  })
  for (const name of build) {
    const watcher = await builder.build(builder.environments[name])
    if (!('on' in watcher)) continue
    await new Promise<void>((done) => {
      watcher.on('event', (event) => {
        if (event.code === 'END') done()
      })
    })
    await watcher.close()
  }
  return messages
}

/** What the built server answers, by path: the text, or null for no response. */
function ask(root: string, paths: string[]): Record<string, string | null> {
  writeFileSync(
    join(root, 'ask.mjs'),
    `import { handle } from './dist/server/server.mjs'
     const answers = {}
     for (const path of ${JSON.stringify(paths)}) {
       const response = await handle(new Request('http://localhost' + path))
       answers[path] = response && (response.headers.get('location') ?? (await response.text()))
     }
     console.log(JSON.stringify(answers))`,
  )
  return JSON.parse(execFileSync(process.execPath, [join(root, 'ask.mjs')], { encoding: 'utf-8' }))
}

const html = (root: string) =>
  existsSync(join(root, 'dist/browser'))
    ? readdirSync(join(root, 'dist/browser'), { recursive: true, encoding: 'utf-8' })
        .map((path) => path.replaceAll('\\', '/'))
        .filter((path) => path.endsWith('.html'))
        .sort()
    : []
const read = (root: string, path: string) => readFileSync(join(root, 'dist', path), 'utf-8')

describe('prerendering', () => {
  it('writes the pages of the prerender routes and gives them to the server', async () => {
    const root = project({ 'src/main.server.ts': PRERENDER_ALL })
    const messages = await build(root, {})
    expect(messages).toEqual(['Prerendered 2 static routes.'])

    expect(html(root)).toEqual(['index.csr.html', 'index.html', 'item/3/index.html'])
    expect(read(root, 'browser/index.html')).toBe(rendered('/'))
    expect(read(root, 'browser/item/3/index.html')).toBe(rendered('/item/3'))
    // The client's page, as the CLI writes it.
    expect(read(root, 'browser/index.csr.html')).toMatch(
      /<script type="module" crossorigin src="\/assets\/.*<body class="b" ngcm="">/s,
    )

    expect(ask(root, ['/', '/item/3', '/item/*', '/old', '/unknown'])).toEqual({
      '/': rendered('/'),
      '/item/3': rendered('/item/3'),
      '/item/*': rendered('/item/*'),
      '/old': '/item/3',
      // A `**` route has no page for other URLs, so it is a 404 as in the CLI's server.
      '/unknown': null,
    })

    // The routes are in the server, so it does not extract them again.
    const server = read(root, 'server/server.mjs')
    expect(server).toContain('"route":"/item/3","renderMode":2,"headers":{"a":"b"}')
    expect(server).toMatch(/\n\/\/# sourceMappingURL=server\.mjs\.map\s*$/)
    expect(server).toContain(
      `"item/3/index.html": { size: ${Buffer.byteLength(rendered('/item/3'))}, hash: '`,
    )
  })

  it('leaves a server without prerender routes as it is', async () => {
    const root = project({
      'src/main.server.ts': app(`{ route: '/**', renderMode: RenderMode.Server }`),
    })
    expect(await build(root, {})).toEqual([])
    expect(html(root)).toEqual(['index.html'])
    expect(ask(root, ['/a'])).toEqual({ '/a': rendered('/a') })
  })

  it('renders on request with `prerender: false`', async () => {
    const root = project({ 'src/main.server.ts': PRERENDER_ALL })
    expect(await build(root, { prerender: false })).toEqual([])
    expect(html(root)).toEqual(['index.html'])
    expect(ask(root, ['/', '/unknown'])).toEqual({
      '/': rendered('/'),
      '/unknown': rendered('/unknown'),
    })
  })

  it('renders on request in watch mode', async () => {
    const root = project({ 'src/main.server.ts': PRERENDER_ALL })
    expect(await build(root, { build: ['client'] })).toEqual([])
    expect(await build(root, { build: ['ssr'], watch: true, outputMode: 'server' })).toEqual([])
    expect(html(root)).toEqual(['index.html'])
    expect(ask(root, ['/', '/unknown'])).toEqual({
      '/': rendered('/'),
      '/unknown': rendered('/unknown'),
    })
  })

  it('renders on request, with a warning, when it cannot prerender', async () => {
    const unloadable = project({
      'src/main.server.ts': PRERENDER_ALL,
      'src/server.ts': `if (globalThis.__oxc_ssrPrerender__) throw new Error('needs a database')\n${SERVER}`,
    })
    const [warning, ...rest] = await build(unloadable, {})
    expect(rest).toEqual([])
    expect(warning).toContain('the server renders the prerender routes of the app on request')
    expect(warning).toContain(`Node.js cannot load ${join(unloadable, 'dist/server/server.mjs')}`)
    expect(warning).toContain('needs a database')
    expect(html(unloadable)).toEqual(['index.html'])
    expect(ask(unloadable, ['/'])).toEqual({ '/': rendered('/') })

    // The page of a client that was not built would be the source page.
    const serverOnly = project({ 'src/main.server.ts': PRERENDER_ALL })
    const messages = await build(serverOnly, { build: ['ssr'] })
    expect(messages).toHaveLength(2)
    expect(messages[0]).toContain('built client index.html not found')
    expect(messages[1]).toContain(
      `it found no page of a client build in ${join(serverOnly, 'dist/browser')}`,
    )
    expect(html(serverOnly)).toEqual([])
    expect(ask(serverOnly, ['/'])).toEqual({ '/': rendered('/') })

    // Asked for with `outputMode`, that is an error.
    await expect(build(unloadable, { outputMode: 'server' })).rejects.toThrow(
      /cannot prerender the routes of the app: Node\.js cannot load .*needs a database/s,
    )
    await expect(build(serverOnly, { build: ['ssr'], outputMode: 'static' })).rejects.toThrow(
      'cannot prerender the routes of the app: it found no page of a client build',
    )
  })

  it('fails the build with the messages of the CLI', async () => {
    const extraction = project({
      'src/main.server.ts': app(
        '',
        `extract: () => ({ errors: ['no params', 'RenderMode.Prerender'] })`,
      ),
    })
    await expect(build(extraction, {})).rejects.toThrow('no params\n\nRenderMode.Prerender')

    const throws = project({
      'src/main.server.ts': app(
        `{ route: '/', renderMode: RenderMode.Prerender }`,
        `extract() { throw new Error('no router') }`,
      ),
    })
    await expect(build(throws, {})).rejects.toThrow(
      /An error occurred while extracting routes\.\n\nError: no router/,
    )

    const pages = project({
      'src/main.server.ts': app(
        `{ route: '/a', renderMode: RenderMode.Prerender },
         { route: '/b', renderMode: RenderMode.Prerender }`,
        `render(path) { throw new Error('no ' + path) }`,
      ),
    })
    const error: Error = await build(pages, {}).then(
      () => new Error('built'),
      (e: Error) => e,
    )
    for (const path of ['/a', '/b']) {
      expect(error.message).toContain(
        `An error occurred while prerendering route '${path}'.\n\nError: no ${path}`,
      )
    }
    expect(html(pages)).toEqual(['index.html'])

    // An error that nothing catches ends the worker.
    const crashes = project({
      'src/main.server.ts': app(
        `{ route: '/a', renderMode: RenderMode.Prerender }`,
        `render: () => new Promise(() => setTimeout(() => { throw new Error('late') }))`,
      ),
    })
    await expect(build(crashes, {})).rejects.toThrow(
      /An error occurred while prerendering route '\/a'\.\n\nError: late/,
    )
  })

  it('renders every route with `outputMode: static`', async () => {
    const root = project({
      'src/main.server.ts': app(
        `{ route: '/', renderMode: RenderMode.Prerender, redirectTo: '/a?b=1&c' },
         { route: '/a', renderMode: RenderMode.Prerender },
         { route: '/c', renderMode: RenderMode.Client }`,
        `extract(options) {
          // No route that needs a server.
          if (options.includePrerenderFallbackRoutes || !options.invokeGetPrerenderParams) throw new Error('options')
          return { routes: this.routes }
        },`,
      ),
    })
    expect(await build(root, { outputMode: 'static' })).toEqual(['Prerendered 2 static routes.'])
    expect(html(root)).toEqual(['a/index.html', 'index.csr.html', 'index.html'])
    expect(read(root, 'browser/a/index.html')).toBe(rendered('/a'))
    // @angular/build src/utils/server-rendering/utils.ts generateRedirectStaticPage.
    expect(read(root, 'browser/index.html')).toBe(`<!DOCTYPE html>
<html>
  <head>
    <meta charset="utf-8">
    <title>Redirecting</title>
    <meta http-equiv="refresh" content="0; url=/a?b=1&amp;c">
  </head>
  <body>
    <pre>Redirecting to <a href="/a?b=1&amp;c">/a?b=1&amp;c</a></pre>
  </body>
</html>`)

    const server = project({
      'src/main.server.ts': app(`{ route: '/s', renderMode: RenderMode.Server }`),
    })
    await expect(build(server, { outputMode: 'static' })).rejects.toThrow(
      "Route '/s' is configured with server render mode, but the build 'outputMode' is set to 'static'.",
    )
  })

  it('writes the app shell as the page of client-rendered routes', async () => {
    const files = {
      'src/main.server.ts': app(
        `{ route: '/shell', renderMode: RenderMode.Prerender },
         { route: '/**', renderMode: RenderMode.Client }`,
        `extract() { return { routes: this.routes, appShellRoute: 'shell' } },`,
      ),
    }
    const server = project(files)
    await build(server, {})
    expect(html(server)).toEqual(['index.csr.html', 'index.html'])
    expect(read(server, 'browser/index.csr.html')).toBe(rendered('/shell'))
    expect(read(server, 'browser/index.html')).toContain('src="/assets/')
    expect(read(server, 'server/server.mjs')).toContain('"index.csr.html": { size:')

    const site = project(files)
    await build(site, { outputMode: 'static' })
    expect(read(site, 'browser/index.html')).toBe(rendered('/shell'))
    expect(read(site, 'browser/index.csr.html')).toContain('ngcm=""')
  })

  it('serves the app while it renders, and the files of the client', async () => {
    // As the CLI: `reqHandler` on a free port, and `fetch` of a public file.
    const root = project({
      'public/data.json': '{ "from": "a file" }',
      'src/main.server.ts': app(
        `{ route: '/', renderMode: RenderMode.Prerender }`,
        `async render(path, request) {
          const get = (url) => fetch(new URL(url, request.url))
          const file = await get('/data.json')
          return JSON.stringify({
            file: [file.headers.get('content-type'), await file.json()],
            api: await (await get('/api/hello')).json(),
            hosts: process.env.NG_ALLOWED_HOSTS,
            origin: new URL(request.url).hostname,
          })
        }`,
      ),
      'src/server.ts': `${SERVER}
        export const reqHandler = (req, res) => {
          res.setHeader('content-type', 'application/json')
          res.end(JSON.stringify({ url: req.url }))
        }
        reqHandler.__ng_node_request_handler__ = true`,
    })
    await build(root, {})
    expect(JSON.parse(read(root, 'browser/index.html'))).toEqual({
      file: ['application/json', { from: 'a file' }],
      api: { url: '/api/hello' },
      hosts: 'localhost',
      origin: 'localhost',
    })

    // createRequestHandler of @angular/ssr: a web request and response.
    writeFileSync(
      join(root, 'src/server.ts'),
      `${SERVER}
        export const reqHandler = async (request) =>
          Response.json({ url: new URL(request.url).pathname })
        reqHandler.__ng_request_handler__ = true`,
    )
    await build(root, {})
    expect(JSON.parse(read(root, 'browser/index.html')).api).toEqual({ url: '/api/hello' })
  })

  it('writes the files relative to the base href', async () => {
    const root = project({
      'index.html': PAGE.replace('href="/"', 'href="/app/"'),
      'src/main.server.ts': app(
        `{ route: '/app', renderMode: RenderMode.Prerender },
         { route: '/app/a b/é', renderMode: RenderMode.Prerender }`,
      ),
    })
    for (const base of ['/app/', './']) {
      await build(root, { base })
      expect(html(root)).toEqual(['a b/é/index.html', 'index.csr.html', 'index.html'])
      expect(ask(root, ['/app', '/app/', '/app/a%20b/%C3%A9', '/app/x'])).toEqual({
        '/app': rendered('/app'),
        '/app/': null,
        '/app/a%20b/%C3%A9': rendered('/app/a b/é'),
        '/app/x': null,
      })
    }
  })

  it('embeds the page of the client in a later build of the server alone', async () => {
    const root = project({ 'src/main.server.ts': PRERENDER_ALL })
    await build(root, {})
    const client = read(root, 'browser/index.csr.html')
    for (let i = 0; i < 2; i++) {
      expect(await build(root, { build: ['ssr'] })).toEqual(['Prerendered 2 static routes.'])
      expect(read(root, 'browser/index.csr.html')).toBe(client)
      expect(read(root, 'browser/index.html')).toBe(rendered('/'))
    }

    // An app shell took the place of the client's page as well.
    writeFileSync(join(root, 'dist/browser/index.csr.html'), rendered('/shell'))
    const messages = await build(root, { build: ['ssr'] })
    expect(messages[0]).toContain('built client index.html not found')
  })

  it('renders many routes in more than one worker thread', async () => {
    const paths = Array.from({ length: 45 }, (_, i) => `/p/${i}`)
    const root = project({
      'src/main.server.ts': app(
        // Names that are one file name with a naive replacement of `/`.
        [...paths, '/p_1', '/P/1x', '/p/1X']
          .map((route) => `{ route: '${route}', renderMode: RenderMode.Prerender }`)
          .join(),
      ),
    })
    expect(await build(root, {})).toEqual(['Prerendered 48 static routes.'])
    const asked = [...paths, '/p_1', '/P/1x', '/p/1X']
    expect(ask(root, asked)).toEqual(
      Object.fromEntries(asked.map((path) => [path, rendered(path)])),
    )
  })
})
