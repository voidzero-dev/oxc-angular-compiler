/**
 * The dev server part of the Angular SSR manifest plugin.
 *
 * `vite` renders the pages of the app with the `reqHandler` of its server entry
 * (`src/server.ts`), as `ng serve` does (@angular/build
 * src/tools/vite/middlewares/ssr-middleware.ts). Each page goes through
 * `transformIndexHtml`, so it has Vite's client and what plugins add.
 */

import { readFile } from 'node:fs/promises'
import type { IncomingMessage, ServerResponse } from 'node:http'
import { relative, resolve } from 'node:path'

import {
  type Connect,
  type DevEnvironment,
  isRunnableDevEnvironment,
  normalizePath,
  type RunnableDevEnvironment,
  type ViteDevServer,
} from 'vite'

type Next = (error?: unknown) => void
type NodeHandler = (req: IncomingMessage, res: ServerResponse, next: Next) => unknown
type WebHandler = (request: Request) => Promise<Response | null> | Response | null

/** What the web handler needs of `@angular/ssr/node`, which only the app has. */
interface AngularSsrNode {
  createWebRequestFromNodeRequest: (req: IncomingMessage) => Request
  writeResponseToNodeResponse: (response: Response, res: ServerResponse) => Promise<void>
}

/** The JavaScript that the manifest module runs in the dev server, after it sets the manifests. */
export function devManifestCode(serverKey: string, { config }: ViteDevServer): string {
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
  (await globalThis.${serverKey}?.transformIndexHtml('/index.html', html, url.pathname + url.search)) ?? html;
`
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
 * The middleware that has the `reqHandler` of the server entry answer what Vite
 * did not, instead of the page of the client. Undefined without a server entry.
 */
export function ssrMiddleware(server: ViteDevServer): Connect.NextHandleFunction | undefined {
  const { config } = server
  const entries = serverEntries(server)
  if (!entries.length) return undefined
  let warned = false

  async function handle(req: Connect.IncomingMessage, res: ServerResponse, next: Next) {
    // Vite's htmlFallbackMiddleware made it the path of an HTML file: another
    // page of the project, or index.html.
    const page = config.appType !== 'custom' && /^[^?#]*\.html(?:[?#]|$)/.test(req.url ?? '')
    if (res.writableEnded || (page && !/^\/index\.html(?:[?#]|$)/.test(req.url!))) return next()
    const entry = await findEntry(entries)
    if (!entry) return next()

    const { runner } = entry.environment
    const { reqHandler } = await runner.import<{ reqHandler?: unknown }>(entry.file)
    const has = (mark: string) => typeof reqHandler === 'function' && mark in reqHandler
    const isNodeHandler = has('__ng_node_request_handler__')
    if (!isNodeHandler && !has('__ng_request_handler__')) {
      if (!warned) {
        warned = true
        config.logger.warn(
          `The 'reqHandler' export of ${normalizePath(relative(config.root, entry.file))} is not a ` +
            'request handler of @angular/ssr (see `createNodeRequestHandler` and ' +
            '`createRequestHandler`), so the dev server does not render on the server.',
        )
      }
      return next()
    }

    // The URL before htmlFallbackMiddleware, without the base, as in `ng serve`.
    // What the server does not answer is a 404 then, not the client's page.
    const url = req.originalUrl ?? req.url ?? '/'
    req.url = url.startsWith(config.base) ? `/${url.slice(config.base.length)}` : url
    for (const [name, value] of Object.entries(config.server.headers ?? {})) {
      if (value !== undefined) res.setHeader(name, value)
    }
    if (isNodeHandler) {
      await (reqHandler as NodeHandler)(req, res, next)
      return
    }
    const { createWebRequestFromNodeRequest, writeResponseToNodeResponse } =
      await runner.import<AngularSsrNode>('@angular/ssr/node')
    const response = await (reqHandler as WebHandler)(createWebRequestFromNodeRequest(req))
    if (!response) return next()
    await writeResponseToNodeResponse(response, res)
  }

  return function angularSsrMiddleware(req, res, next) {
    handle(req, res, next).catch(next)
  }
}
