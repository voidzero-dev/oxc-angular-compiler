/**
 * Prerendering for the Angular SSR manifest plugin.
 *
 * Renders the `RenderMode.Prerender` routes of a built server bundle to HTML
 * files, as the Angular CLI does after each `ng build` with an `outputMode`
 * (@angular/build src/utils/server-rendering/prerender.ts):
 *
 * ```text
 * written server bundle ──▶ worker thread: import it, serve its `reqHandler`
 *                                │
 *                                ▼
 *                  ɵextractRoutesAndCreateRouteTree (getPrerenderParams)
 *                                │ prerender routes
 *                                ▼
 *                  AngularServerApp.handle(route) ──▶ HTML of each route
 *                                │
 *              ┌─────────────────┴─────────────────┐
 *              ▼                                   ▼
 *   <client outDir>/<route>/index.html   the server manifest's `routes` and `assets`
 * ```
 *
 * The bundle is imported from disk, so its external packages resolve as they do
 * when the server runs. A worker thread keeps the app's globals, its open
 * handles and a `process.exit()` away from Vite.
 */

import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { availableParallelism } from 'node:os'
import { dirname, extname, join, posix } from 'node:path'
import { pathToFileURL } from 'node:url'
import { Worker } from 'node:worker_threads'

/**
 * The function that addPrerendered declares in the chunk of the manifests. It is
 * not declared in a server that was not prerendered, so the manifest code reads
 * it with `typeof`. A fixed name: it is in the output, which must be the same
 * for the same input.
 */
export const PRERENDERED = '__oxc_ssrPrerendered__'

/** The global function through which the manifest code hands its app to the worker. */
export const PRERENDER_HOOK = '__oxc_ssrPrerender__'

/** As in the Angular CLI: `static` renders every route at build time. */
export type OutputMode = 'server' | 'static'

export interface PrerenderOptions {
  outputMode: OutputMode
  /** The written entry chunk of the server, which may export `reqHandler`. */
  entry: string
  /** The written chunk with the manifests, for an entry that does not load it by itself. */
  manifestChunk: string
  /** The directory of the client build, whose files the app can fetch while it renders. */
  clientDir: string
  /** The path of the page's `<base href>`, where the client's directory is served. */
  documentBase: string
  /** The manifest's `baseHref`. */
  baseHref: string
  /** Whether the bundle has source maps. */
  sourcemap: boolean
  /**
   * Whether a route for which @angular/ssr gives no page is an error, as since
   * version 22.2 of the CLI. Older versions leave the page out.
   */
  needsAllPages: () => boolean
}

/** A route of the server routing configuration, as `routeTree.toObject()` gives it. */
interface RouteMetadata {
  route: string
  /** @angular/ssr's RenderMode. */
  renderMode?: number
  redirectTo?: string
  headers?: Record<string, string>
}

/** The HTML of a route. */
export interface Page {
  /** Its path in the client's directory, such as `item/3/index.html`. */
  file: string
  /** The name of the server asset that @angular/ssr looks up for the route. */
  asset: string
  content: string
}

export interface PrerenderResult {
  /** What went wrong, in the words of the Angular CLI; the rest is empty then. */
  errors: string[]
  /** The routes of the app, for the manifest. */
  routes: RouteMetadata[]
  pages: Page[]
  /** The routes without a page, when that is not an error. */
  missing: string[]
}

/** The server bundle could not be loaded, so nothing of the app has run. */
export class ServerLoadError extends Error {}

const RENDER_MODE_SERVER = 0
const RENDER_MODE_PRERENDER = 2

/** What the worker thread gets as `workerData`. */
interface WorkerData {
  entry: string
  manifestChunk: string
  clientDir: string
  documentBase: string
  sourcemap: boolean
}

type WorkerRequest =
  | { type: 'extract'; includeFallback: boolean }
  | { type: 'render'; routes: RouteMetadata[]; urls: string[] }

interface ExtractedRoutes {
  errors: string[]
  appShellRoute?: string
  routes: RouteMetadata[]
}

type RenderedPage = { url: string; content: string | null } | { url: string; error: string }

/**
 * The code of the worker thread. It runs as text, so it uses only its
 * parameters and globals.
 *
 * Like the CLI's workers (@angular/build src/utils/server-rendering/
 * routes-extractor-worker.ts, render-worker.ts, launch-server.ts and
 * fetch-patch.ts): it serves the `reqHandler` of the server entry on a free
 * port, so the app can fetch its own API routes while it renders, and lets
 * `fetch` read the files of the client build.
 */
/* oxlint-disable typescript/no-explicit-any -- the app's own @angular/ssr */
async function prerenderWorker(
  load: (url: string) => Promise<any>,
  { parentPort, workerData }: typeof import('node:worker_threads'),
  http: typeof import('node:http'),
  fs: typeof import('node:fs'),
  path: typeof import('node:path'),
  hookName: string,
): Promise<void> {
  const { entry, manifestChunk, clientDir, documentBase, sourcemap } = workerData as WorkerData
  if (sourcemap) process.setSourceMapsEnabled(true)

  let app: any
  ;(globalThis as any)[hookName] = (registered: unknown) => (app = registered)
  const { reqHandler } = await load(entry)
  if (!app) await load(manifestChunk)
  if (!app) throw new Error('the server sets no manifest')

  // The CLI's launchServer. Without a `reqHandler` the app has only this URL.
  let serverUrl = new URL('http://ng-localhost/')
  const nodeHandler =
    typeof reqHandler === 'function' && '__ng_node_request_handler__' in reqHandler
  const webHandler = typeof reqHandler === 'function' && '__ng_request_handler__' in reqHandler
  if (nodeHandler || webHandler) {
    const handle = async (
      req: import('node:http').IncomingMessage,
      res: import('node:http').ServerResponse,
    ) => {
      if (nodeHandler) {
        await reqHandler(req, res, (error: unknown) => {
          throw error ?? new Error(`Unable to handle request: '${req.url}'.`)
        })
        return
      }
      const headers = new Headers()
      for (let i = 0; i < req.rawHeaders.length; i += 2) {
        headers.append(req.rawHeaders[i], req.rawHeaders[i + 1])
      }
      const body = req.method === 'GET' || req.method === 'HEAD' ? undefined : (req as any)
      const response: Response | null = await reqHandler(
        new Request(new URL(req.url ?? '/', serverUrl), {
          method: req.method,
          headers,
          body,
          duplex: 'half',
        } as RequestInit),
      )
      if (!response) {
        res.writeHead(501).end('Not Implemented.')
        return
      }
      const responseHeaders: Record<string, string | string[]> = Object.fromEntries(
        response.headers,
      )
      const cookies = response.headers.getSetCookie()
      if (cookies.length) responseHeaders['set-cookie'] = cookies
      res.writeHead(response.status, responseHeaders)
      res.end(Buffer.from(await response.arrayBuffer()))
    }
    const server = http.createServer((req, res) => {
      handle(req, res).catch((error) => {
        res.statusCode = 500
        res.end('Internal Server Error.')
        console.error(error)
      })
    })
    server.unref()
    await new Promise<void>((resolve) => server.listen(0, 'localhost', resolve))
    const { port } = server.address() as import('node:net').AddressInfo
    serverUrl = new URL(`http://localhost:${port}/`)
  }

  // The CLI's patchFetchToLoadInMemoryAssets: relative requests for a file.
  const types: Record<string, string> = {
    '.css': 'text/css',
    '.html': 'text/html',
    '.js': 'text/javascript',
    '.json': 'application/json',
    '.md': 'text/markdown',
    '.svg': 'image/svg+xml',
    '.txt': 'text/plain',
    '.xml': 'text/xml',
  }
  const originalFetch = globalThis.fetch
  globalThis.fetch = async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : input, serverUrl)
    if (url.hostname === serverUrl.hostname) {
      let pathname = url.pathname
      try {
        pathname = decodeURIComponent(pathname)
      } catch {
        // Not a file of the client.
      }
      if (pathname.startsWith(documentBase)) pathname = pathname.slice(documentBase.length)
      const file = path.join(clientDir, pathname)
      if (
        file.startsWith(clientDir + path.sep) &&
        fs.statSync(file, { throwIfNoEntry: false })?.isFile()
      ) {
        const type = types[path.extname(file).toLowerCase()]
        return new Response(fs.readFileSync(file), {
          headers: type ? { 'Content-Type': type } : undefined,
        })
      }
    }
    return originalFetch(input, init)
  }

  const extract = async (includeFallback: boolean): Promise<ExtractedRoutes> => {
    const options = {
      url: serverUrl,
      manifest: app.manifest,
      invokeGetPrerenderParams: true,
      includePrerenderFallbackRoutes: includeFallback,
      signal: AbortSignal.timeout(30_000),
    }
    // @angular/ssr 19.0.0 took these as positional parameters, the URL first.
    const { errors, appShellRoute, routeTree } = await app.extractRoutesAndCreateRouteTree(
      Object.assign(new URL(serverUrl), options),
      app.manifest,
      true,
      includeFallback,
    )
    // As the manifest will hold them, without functions and `undefined`.
    return JSON.parse(JSON.stringify({ errors, appShellRoute, routes: routeTree.toObject() }))
  }

  let serverApp: any
  const render = async (routes: RouteMetadata[], urls: string[]): Promise<RenderedPage[]> => {
    if (!serverApp) {
      // Not an app that a request made while the routes were extracted.
      app.destroyAngularServerApp()
      app.manifest.routes = routes
      serverApp = app.getOrCreateAngularServerApp({ allowStaticRouteRender: true })
    }
    const pages: RenderedPage[] = []
    for (const url of urls) {
      try {
        const signal = AbortSignal.timeout(30_000)
        const response = await serverApp.handle(new Request(new URL(url, serverUrl), { signal }))
        if (!response) {
          pages.push({ url, content: null })
          continue
        }
        const location = response.headers.get('Location')
        pages.push({ url, content: location ? redirectPage(location) : await response.text() })
      } catch (error: any) {
        pages.push({ url, error: `${error?.stack ?? error?.message ?? error}` })
      }
    }
    return pages
  }

  // The CLI's generateRedirectStaticPage.
  const redirectPage = (location: string) => {
    const escapes: Record<string, string> = {
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      '"': '&quot;',
      "'": '&#39;',
    }
    const url = location.replace(/[&<>"']/g, (c) => escapes[c])
    return `<!DOCTYPE html>
<html>
  <head>
    <meta charset="utf-8">
    <title>Redirecting</title>
    <meta http-equiv="refresh" content="0; url=${url}">
  </head>
  <body>
    <pre>Redirecting to <a href="${url}">${url}</a></pre>
  </body>
</html>`
  }

  parentPort!.on('message', async (request: WorkerRequest) => {
    parentPort!.postMessage(
      request.type === 'extract'
        ? await extract(request.includeFallback)
        : await render(request.routes, request.urls),
    )
  })
  parentPort!.postMessage('ready')
}
/* oxlint-enable typescript/no-explicit-any */

const WORKER_CODE = `(${prerenderWorker.toString()})(
  (url) => import(url),
  require('node:worker_threads'),
  require('node:http'),
  require('node:fs'),
  require('node:path'),
  ${JSON.stringify(PRERENDER_HOOK)},
)`

/** A worker thread that has loaded the server bundle, and answers one request at a time. */
class PrerenderWorker {
  readonly ready: Promise<unknown>
  private readonly worker: Worker
  private failure: Error | undefined
  private pending: { resolve: (value: never) => void; reject: (error: Error) => void } | undefined

  constructor(data: WorkerData) {
    // As the CLI: the app may answer requests for `localhost`, whatever hosts it allows.
    const env = { ...process.env, NG_ALLOWED_HOSTS: 'localhost' }
    this.worker = new Worker(WORKER_CODE, { eval: true, workerData: data, env })
    this.ready = this.next()
    // A worker that is stopped before it was needed.
    this.ready.catch(() => {})
    const fail = (error: Error) => {
      this.failure ??= error
      this.pending?.reject(this.failure)
    }
    this.worker.on('message', (message) => this.pending?.resolve(message as never))
    this.worker.on('error', (error) =>
      fail(error instanceof Error ? error : new Error(String(error))),
    )
    this.worker.on('exit', (code) => fail(new Error(`the server exited with code ${code}`)))
  }

  request<T>(request: WorkerRequest): Promise<T> {
    const answer = this.next<T>()
    this.worker.postMessage(request)
    return answer
  }

  async stop(): Promise<void> {
    await this.worker.terminate()
  }

  private next<T>(): Promise<T> {
    if (this.failure) return Promise.reject(this.failure)
    return new Promise<T>((resolve, reject) => {
      this.pending = { resolve, reject }
    })
  }
}

/** Renders the prerender routes of a written server bundle. */
export async function prerender(options: PrerenderOptions): Promise<PrerenderResult> {
  const { outputMode } = options
  const data: WorkerData = {
    entry: pathToFileURL(options.entry).href,
    manifestChunk: pathToFileURL(options.manifestChunk).href,
    clientDir: options.clientDir,
    documentBase: options.documentBase,
    sourcemap: options.sourcemap,
  }
  const failed = (errors: string[]): PrerenderResult => ({
    errors,
    routes: [],
    pages: [],
    missing: [],
  })

  const workers = [new PrerenderWorker(data)]
  try {
    try {
      await workers[0].ready
    } catch (error) {
      throw new ServerLoadError(errorText(error))
    }

    let extracted: ExtractedRoutes
    try {
      extracted = await workers[0].request<ExtractedRoutes>({
        type: 'extract',
        includeFallback: outputMode === 'server',
      })
    } catch (error) {
      return failed([`An error occurred while extracting routes.\n\n${errorText(error)}`])
    }
    const { routes, appShellRoute } = extracted
    const errors = [...extracted.errors]

    // The CLI's prerenderPages.
    const prerenderRoutes: RouteMetadata[] = []
    for (const route of routes) {
      if (outputMode !== 'static' && route.redirectTo) continue
      // A `**` route without getPrerenderParams.
      if (route.route.includes('*')) continue
      if (route.renderMode === RENDER_MODE_PRERENDER) {
        prerenderRoutes.push(route)
      } else if (route.renderMode === RENDER_MODE_SERVER && outputMode === 'static') {
        errors.push(
          `Route '${route.route}' is configured with server render mode, ` +
            `but the build 'outputMode' is set to 'static'.`,
        )
      }
    }
    if (errors.length) return failed(errors)

    const urls = prerenderRoutes.map(({ route }) => route)
    const contents = new Map<string, string>()
    const missing: string[] = []
    const batches: string[][] = []
    const threads = workerCount(urls.length)
    const size = Math.max(1, Math.min(50, Math.ceil(urls.length / (threads * 4))))
    for (let i = 0; i < urls.length; i += size) batches.push(urls.slice(i, i + size))
    while (workers.length < threads) workers.push(new PrerenderWorker(data))
    await Promise.all(
      workers.map(async (worker) => {
        for (let batch = batches.shift(); batch; batch = batches.shift()) {
          try {
            await worker.ready
            const pages = await worker.request<RenderedPage[]>({
              type: 'render',
              routes: prerenderRoutes,
              urls: batch,
            })
            for (const page of pages) {
              if ('error' in page) errors.push(renderError(page.url, page.error))
              else if (page.content !== null) contents.set(page.url, page.content)
              else if (!options.needsAllPages()) missing.push(page.url)
              else errors.push(renderError(page.url, 'Error: The content returned was empty.'))
            }
          } catch (error) {
            // The worker thread is gone, with what it was rendering.
            errors.push(...batch.map((url) => renderError(url, errorText(error))))
          }
        }
      }),
    )
    if (errors.length) return failed(errors)

    const pages = urls
      .filter((url) => contents.has(url))
      .map((url): Page => ({
        file: routeFile(url, options.documentBase),
        asset: routeAsset(url, options.baseHref),
        content: contents.get(url)!,
      }))
    // `ng-app-shell`, without a slash and without the base href of the routes.
    const shell =
      appShellRoute === undefined
        ? -1
        : pages.findIndex(({ file }) => file === routeFile(posix.join('/', appShellRoute), '/'))
    if (shell >= 0) {
      // The app shell is not a page of its own: it is what a server gives for
      // client-rendered routes, or the `index.html` of a static site. The CLI
      // writes it there with the page of `/` too, and the last one stays; the
      // page of `/` is what its comment there wants.
      const [{ content }] = pages.splice(shell, 1)
      const file = outputMode === 'static' ? 'index.html' : 'index.csr.html'
      if (!pages.some((page) => page.file === file)) pages.push({ file, asset: file, content })
    }
    return { errors: [], routes, pages, missing }
  } finally {
    await Promise.all(workers.map((worker) => worker.stop()))
  }
}

function renderError(url: string, error: string): string {
  return `An error occurred while prerendering route '${url}'.\n\n${error}`
}

function errorText(error: unknown): string {
  return error instanceof Error ? (error.stack ?? error.message) : String(error)
}

// A worker thread loads the whole server bundle first, which takes about as
// long as it takes to render this many simple pages.
const ROUTES_PER_WORKER = 20

/** How many worker threads render `routes`, up to the CLI's limit (`NG_BUILD_MAX_WORKERS`). */
function workerCount(routes: number): number {
  const limit = Number(process.env.NG_BUILD_MAX_WORKERS) || availableParallelism() - 1
  return Math.max(1, Math.min(limit, Math.ceil(routes / ROUTES_PER_WORKER)))
}

/** The CLI's getRouteOutPath: the file of a route, without the base href. */
function routeFile(route: string, documentBase: string): string {
  const path = `${route}/`.startsWith(documentBase) ? route.slice(documentBase.length) : route
  return posix.join('/', path, 'index.html').slice(1)
}

/** What AngularServerApp.buildServerAssetPathFromRequest makes of the URL of a route. */
function routeAsset(route: string, baseHref: string): string {
  let path = `${route.replace(/\/$/, '')}/index.html`
  if (baseHref.length > 1 && path.startsWith(baseHref)) path = path.slice(baseHref.length)
  return path.replace(/^\//, '')
}

/** Writes the pages into the directory of the client build. */
export async function writePages(
  clientDir: string,
  pages: readonly Pick<Page, 'file' | 'content'>[],
): Promise<void> {
  for (const { file, content } of pages) {
    const path = join(clientDir, file)
    await mkdir(dirname(path), { recursive: true })
    await writeFile(path, content)
  }
}

/**
 * Whether the HTML is a page that prerendering wrote, not the page of the
 * client build: @angular/platform-server marks the root of each page it
 * renders, and a redirect is the page of redirectPage.
 */
export function isPrerenderedPage(html: string): boolean {
  return html.includes('ng-server-context="') || html.startsWith(REDIRECT_PAGE_START)
}

const REDIRECT_PAGE_START = `<!DOCTYPE html>
<html>
  <head>
    <meta charset="utf-8">
    <title>Redirecting</title>`

/**
 * Adds the routes and pages to the written chunk of the manifests, as the CLI
 * regenerates its manifest: each page is a module of its own in `assets-chunks`,
 * loaded when it is requested.
 *
 * The code goes to the end of the chunk, where a function declaration is
 * hoisted, so the source map of the chunk stays right and a later bundler of
 * the output (Nitro) follows the imports.
 */
export async function addPrerendered(
  chunk: string,
  { routes, pages }: Pick<PrerenderResult, 'routes' | 'pages'>,
): Promise<void> {
  const extension = extname(chunk)
  const assets: string[] = []
  const names = new Set<string>()
  if (pages.length) await mkdir(join(dirname(chunk), 'assets-chunks'), { recursive: true })
  for (const { asset, content } of pages) {
    // A name for any route, also where file names have no letter case.
    const base = asset.replace(/[^\w-]+/g, '_')
    let name = base
    for (let i = 2; names.has(name.toLowerCase()); i++) name = `${base}_${i}`
    names.add(name.toLowerCase())
    const specifier = `./assets-chunks/${name}${extension}`
    await writeFile(join(dirname(chunk), specifier), `export default ${JSON.stringify(content)};\n`)
    const hash = createHash('sha256').update(content).digest('hex')
    assets.push(
      `      ${JSON.stringify(asset)}: { size: ${Buffer.byteLength(content)}, hash: '${hash}', ` +
        `text: () => import('${specifier}').then((m) => m.default) },\n`,
    )
  }

  const code = await readFile(chunk, 'utf-8')
  // The last line, which is where a comment for the source map is.
  const comment = /\n\/\/# sourceMappingURL=[^\n]*\s*$/.exec(code)
  const end = comment ? comment.index + 1 : code.length
  await writeFile(
    chunk,
    `${code.slice(0, end)}${comment || code.endsWith('\n') ? '' : '\n'}` +
      `function ${PRERENDERED}() {\n  return {\n    routes: ${JSON.stringify(routes)},\n` +
      `    assets: {\n${assets.join('')}    },\n  };\n}\n${code.slice(end)}`,
  )
}
