/**
 * The dev server part of the Angular SSR manifest plugin.
 *
 * `vite` renders the pages of the app with the `reqHandler` of its server entry
 * (`src/server.ts`), as `ng serve` does (@angular/build
 * src/tools/vite/middlewares/ssr-middleware.ts). Each page goes through
 * `transformIndexHtml`, so it has Vite's client and what plugins add.
 */

import { existsSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import type { IncomingMessage, ServerResponse } from 'node:http'
import { dirname, relative, resolve } from 'node:path'

import {
  type Connect,
  type DevEnvironment,
  isRunnableDevEnvironment,
  normalizePath,
  type RunnableDevEnvironment,
  type ViteDevServer,
} from 'vite'

import { forEachStartTag } from './html-body-tag.js'

type Next = (error?: unknown) => void
type NodeHandler = (req: IncomingMessage, res: ServerResponse, next: Next) => unknown
type WebHandler = (request: Request) => Promise<Response | null> | Response | null

/** What the web handler needs of `@angular/ssr/node`, which only the app has. */
interface AngularSsrNode {
  createWebRequestFromNodeRequest: (req: IncomingMessage) => Request
  writeResponseToNodeResponse: (response: Response, res: ServerResponse) => Promise<void>
}

/**
 * The page of `file`, which has the URL `url`, to be shown at every route. The URLs of the files
 * next to a page in a directory such as `src/` are relative to it, as in the build. Vite sees to
 * those of `/index.html`.
 */
export function devPage(page: string, file: string, url: string): string {
  const directory = url.slice(0, url.lastIndexOf('/') + 1)
  if (directory === '/') return page
  const html = page.replace(/\r\n?/g, '\n')
  let result = ''
  let end = 0
  forEachStartTag(html, (tag) => {
    if (tag.name === 'base' || tag.name === 'a') return
    const text = html
      .slice(tag.start, tag.end)
      .replace(/(\s(?:src|href)\s*=\s*["']?)([^\s"'>]+)/gi, (attribute, name, value: string) =>
        !/^(?:[a-z][a-z\d+.-]*:|[/#?])/i.test(value) &&
        existsSync(resolve(dirname(file), value.split(/[?#]/, 1)[0]))
          ? name + directory + value
          : attribute,
      )
    result += html.slice(end, tag.start) + text
    end = tag.end
  })
  return result + html.slice(end)
}

/** The JavaScript that the manifest module runs in the dev server, after it sets the manifests. */
export function devManifestCode(
  serverKey: string,
  { config }: ViteDevServer,
  pageUrl: string,
): string {
  // The manifest module runs again when the app or its page changes, and
  // @angular/ssr may not (an external package): it keeps the app it created, and
  // its hooks.
  return `
import { AngularAppEngine as __oxc_AngularAppEngine } from '@angular/ssr';

__oxc_destroyAngularServerApp();
__oxc_AngularAppEngine.ɵdisableAllowedHostsCheck = ${config.server.allowedHosts === true};
const __oxc_hooks = __oxc_AngularAppEngine.ɵhooks;
if (!__oxc_hooks.__oxc_transform) {
  __oxc_hooks.on('html:transform:pre', (context) => __oxc_hooks.__oxc_transform(context));
}
__oxc_hooks.__oxc_transform = async ({ html, url }) =>
  (await globalThis.${serverKey}?.transformIndexHtml(${JSON.stringify(pageUrl)}, html, url.pathname + url.search)) ?? html;
`
}

/**
 * Runs in the dev server right after zone.js, whose `Promise` takes the place of the native one in
 * the whole process. Rolldown 1.3 (Vite 8.4) and later hands what `then` of the global `Promise`
 * returns to its native code, which takes no object there that the native `Promise` did not make:
 * its builds, such as the one of a new dependency, would fail with "Missing field `id`".
 *
 * So outside of zones, where Rolldown calls the hooks of plugins, the promises that `then`, `catch`
 * and `finally` of zone.js return are also native ones. It makes them with the `Symbol.species`,
 * and settles them by two fields.
 *
 * And native promises, as those of `async` functions, are an `instanceof Promise` there: Sass asks
 * that about what the importers of Vite return, and would take a promise for the URL.
 */
function makeZonePromisesNative(): void {
  const { Promise: ZonePromise, Zone } = globalThis as unknown as {
    Promise: PromiseConstructor
    Zone: { current: { parent: unknown }; __symbol__: (name: string) => string }
  }
  if (Object.hasOwn(ZonePromise, Symbol.species)) return
  const symbol = Zone.__symbol__
  const NativePromise = (globalThis as any)[symbol('Promise')] as PromiseConstructor
  const nativeThen = (NativePromise.prototype as any)[symbol('then')] as Promise<unknown>['then']
  const settled = NativePromise.resolve()
  const state = symbol('state')

  function ChainedPromise(executor: (resolve: unknown, reject: unknown) => void) {
    // The native `then` asks for it, too, and settles the promise with the executor.
    if (executor.length) return new ZonePromise(executor)
    let settle!: [resolve: (value: unknown) => void, reject: (reason: unknown) => void]
    const promise = new NativePromise((...functions) => {
      settle = functions
    })
    // zone.js itself reports a rejection that nothing handles.
    void nativeThen.call(promise, undefined, () => {})
    let value: unknown = []
    return Object.defineProperties(Object.setPrototypeOf(promise, ZonePromise.prototype), {
      [state]: { value: null, writable: true },
      [symbol('value')]: {
        get: () => value,
        set(result) {
          value = result
          // `finally` sets both fields again.
          void nativeThen.call(settled, () => settle[(promise as any)[state] ? 0 : 1](value))
        },
      },
    })
  }
  Object.defineProperty(ZonePromise, Symbol.species, {
    configurable: true,
    get(this: unknown) {
      return this === ZonePromise && !Zone.current.parent ? ChainedPromise : undefined
    },
  })
  const isInstance = Function.prototype[Symbol.hasInstance]
  Object.defineProperty(ZonePromise, Symbol.hasInstance, {
    configurable: true,
    value(this: unknown, value: unknown) {
      return (
        isInstance.call(this, value) ||
        (this === ZonePromise && !Zone.current.parent && value instanceof NativePromise)
      )
    },
  })
  // `resolve` of zone.js asks for that alone, and would return them for a class that extends it.
  const resolve = (ZonePromise as any).resolve as (this: unknown, value: unknown) => unknown
  ZonePromise.resolve = function (this: PromiseConstructor, value: unknown) {
    return this !== ZonePromise && value instanceof NativePromise && !(value instanceof this)
      ? new this((settle) => settle(value))
      : resolve.call(this, value)
  } as PromiseConstructor['resolve']
}

/** The JavaScript that loads what the server needs before the app, in this order, in the dev server. */
export function devPolyfillsCode(files: string[]): string {
  // Nothing else may run between zone.js and the function, so it is no module of its own.
  return files
    .map((file) => {
      const load = `await import(${JSON.stringify(file)});\n`
      return /^zone\.js\b/.test(file) ? `${load}(${makeZonePromisesNative.toString()})();\n` : load
    })
    .join('')
}

/**
 * The hosts that the engine answers: those of Vite's `server.allowedHosts`, and
 * the ones of the dev server, as in `ng serve`. Vite checks the host before that.
 */
export function devAllowedHosts({ config, resolvedUrls }: ViteDevServer): string[] {
  const { allowedHosts, host } = config.server
  const urls = [...(resolvedUrls?.local ?? []), ...(resolvedUrls?.network ?? [])]
  return [
    ...new Set([
      // `.example.com` is `*.example.com` in @angular/ssr.
      ...(Array.isArray(allowedHosts)
        ? allowedHosts.map((name) => (name.startsWith('.') ? `*${name}` : name))
        : []),
      ...(typeof host === 'string' ? [host] : []),
      ...urls.map((url) => new URL(url).hostname),
      'localhost',
    ]),
  ]
}

interface ServerEntry {
  environment: RunnableDevEnvironment
  file: string
}

/** The export of the server entry, and how to call it. */
interface Handler {
  reqHandler: unknown
  handle: NodeHandler
}

/** The entry files of the servers that Vite can run in this process. */
function serverEntries({ config, environments }: ViteDevServer): ServerEntry[] {
  const entries: ServerEntry[] = []
  for (const environment of Object.values<DevEnvironment>(environments)) {
    if (environment.config.consumer !== 'server' || !isRunnableDevEnvironment(environment)) continue
    const { ssr, rolldownOptions } = environment.config.build
    const input = typeof ssr === 'string' ? ssr : (rolldownOptions?.input ?? [])
    for (const file of typeof input === 'string' ? [input] : Object.values(input)) {
      entries.push({ environment, file: normalizePath(resolve(config.root, file)) })
    }
  }
  return entries
}

/** The entry that names a `reqHandler`: another file may start a server when it is loaded. */
async function findEntry(entries: ServerEntry[]): Promise<ServerEntry | undefined> {
  for (const entry of entries) {
    const code = await readFile(entry.file, 'utf-8').catch(() => '')
    if (/\breqHandler\b/.test(code)) return entry
  }
  return undefined
}

/**
 * Has the `reqHandler` of the server entry answer what Vite did not, instead of
 * the page of the client. Undefined without a server entry, else what adds the
 * middleware after the ones of Vite that serve files. `hasOwnCors`: the project
 * has set `server.cors`.
 */
export async function ssrMiddleware(
  server: ViteDevServer,
  hasOwnCors: boolean,
): Promise<(() => void) | undefined> {
  const { config, middlewares } = server
  const entries = serverEntries(server)
  if (!entries.length) return undefined
  let warned = false

  // Vite answers each OPTIONS request itself, but the server may have routes for
  // them, so `ng serve` sets this. Vite's middleware is there already: it reads
  // the options for each request.
  const { cors } = config.server
  if (!hasOwnCors && typeof cors === 'object' && (await findEntry(entries))) {
    cors.preflightContinue ??= true
  }

  /** What answers a request, if the server entry has a request handler. */
  async function loadHandler(): Promise<Handler | undefined> {
    const entry = await findEntry(entries)
    if (!entry) return undefined
    const { pluginContainer, runner } = entry.environment
    const { reqHandler } = await runner.import<{ reqHandler?: unknown }>(entry.file)
    const has = (mark: string) => typeof reqHandler === 'function' && mark in reqHandler
    if (has('__ng_node_request_handler__')) {
      return { reqHandler, handle: reqHandler as NodeHandler }
    }
    if (has('__ng_request_handler__')) {
      const handle: NodeHandler = async (req, res, next) => {
        // By its file: Vite loads it again by the URL that it had, which is no name of an export.
        const node = await pluginContainer.resolveId('@angular/ssr/node', entry.file)
        const { createWebRequestFromNodeRequest, writeResponseToNodeResponse } =
          await runner.import<AngularSsrNode>(node!.id)
        const response = await (reqHandler as WebHandler)(createWebRequestFromNodeRequest(req))
        if (!response) return next()
        await writeResponseToNodeResponse(response, res)
      }
      return { reqHandler, handle }
    }
    if (!warned) {
      warned = true
      config.logger.warn(
        `The 'reqHandler' export of ${normalizePath(relative(config.root, entry.file))} is not a ` +
          'request handler of @angular/ssr (see `createNodeRequestHandler` and ' +
          '`createRequestHandler`), so the dev server does not render on the server.',
      )
    }
    return undefined
  }

  async function handle(req: Connect.IncomingMessage, res: ServerResponse, next: Next) {
    // Vite's htmlFallbackMiddleware made it the path of an HTML file: another
    // page of the project, or index.html.
    const page = config.appType !== 'custom' && /^[^?#]*\.html(?:[?#]|$)/.test(req.url ?? '')
    if (res.writableEnded || (page && !/^\/index\.html(?:[?#]|$)/.test(req.url!))) return next()
    await render(req, res, next)
  }

  /** Has the server answer, once more if it was loaded again meanwhile. */
  async function render(req: Connect.IncomingMessage, res: ServerResponse, next: Next) {
    const handler = await loadHandler()
    if (!handler) return next()

    // The URL before htmlFallbackMiddleware, without the base, as in `ng serve`.
    // What the server does not answer is a 404 then, not the client's page.
    const url = req.originalUrl ?? req.url ?? '/'
    req.url = url.startsWith(config.base) ? `/${url.slice(config.base.length)}` : url
    for (const [name, value] of Object.entries(config.server.headers ?? {})) {
      if (value !== undefined) res.setHeader(name, value)
    }

    // When files change, Vite unloads the server. A page that it still renders then loads the rest of
    // the app anew, with a second copy of Angular, and fails. That error would stay in the browser,
    // which Vite has told to reload before.
    const fail = async (error: unknown): Promise<void> => {
      if (!res.headersSent && !res.destroyed && /^(?:GET|HEAD)$/.test(req.method ?? '')) {
        const current = await loadHandler()
        if (current && current.reqHandler !== handler.reqHandler) return render(req, res, next)
      }
      next(error)
    }
    try {
      await handler.handle(req, res, (error) => (error ? void fail(error).catch(next) : next()))
    } catch (error) {
      await fail(error)
    }
  }

  /**
   * Vite answers what is outside the base itself: a 404, or for the root, the way
   * to the base. The server may have routes there, so the Angular CLI leaves only
   * the root to Vite's middleware (`patchBaseMiddleware` of @angular/build).
   */
  function leaveBaseToServer(): void {
    const layer = middlewares.stack.find(
      ({ handle }) => typeof handle === 'function' && handle.name === 'viteBaseMiddleware',
    )
    if (!layer) return
    const viteBase = layer.handle as Connect.NextHandleFunction
    layer.handle = function angularBaseMiddleware(req, res, next) {
      const url = req.url ?? '/'
      if (url.startsWith(config.base) || /^\/(?:index\.html)?(?:[?#]|$)/.test(url)) {
        viteBase(req, res, next)
        return
      }
      loadHandler().then((handler) => (handler ? next() : viteBase(req, res, next)), next)
    } satisfies Connect.NextHandleFunction
  }

  return () => {
    leaveBaseToServer()
    middlewares.use(function angularSsrMiddleware(req, res, next) {
      const done: Next = (error) => {
        // Of a request that the browser aborted, Vite would show the error over all open pages.
        if (error && res.destroyed && !res.writableFinished) return
        next(error)
      }
      handle(req, res, done).catch(done)
    })
  }
}
