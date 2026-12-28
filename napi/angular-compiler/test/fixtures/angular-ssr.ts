/**
 * A project with a small stand-in for `@angular/ssr`, for the tests of the SSR
 * manifest plugin.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { onTestFinished } from 'vitest'

/**
 * `@angular/ssr`, as far as prerendering and the dev server use it. The app is
 * the default export of main.server.ts: `routes`, or `extract(options)` for all
 * that the extraction gives, and `render(path, request, page)`, where `page()`
 * is the text of the page to render into.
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

  class Hooks {
    handlers = []
    on(name, handler) { if (name === 'html:transform:pre') this.handlers.push(handler) }
    has() { return this.handlers.length > 0 }
    async run(name, context) {
      for (const handler of this.handlers) context = { ...context, html: await handler(context) }
      return context.html
    }
  }

  class AngularServerApp {
    constructor(options) {
      this.allowStaticRouteRender = options?.allowStaticRouteRender ?? false
      this.hooks = options?.hooks ?? new Hooks()
    }
    async handle(request) {
      const app = (this.app ??= await manifest.bootstrap())
      // It reads the routes of the app with the base of the page.
      const [, base] = /<base href="([^"]*)"/.exec(await manifest.assets['index.server.html'].text()) ?? []
      if (base) decodeURIComponent(base)
      const url = new URL(request.url)
      const path = decodeURIComponent(url.pathname)
      const page = async (name) => {
        const html = await manifest.assets[name].text()
        return this.hooks.has('html:transform:pre') ? this.hooks.run('html:transform:pre', { html, url }) : html
      }
      const routes = manifest.routes ?? app.routes
      const route = routes.find((r) => r.route === path) ?? routes.find((r) => r.route === '/**')
      if (!route) return null
      if (route.redirectTo) return new Response(null, { status: 302, headers: { Location: route.redirectTo } })
      if (route.renderMode === 1) return new Response(await page('index.csr.html'))
      if (route.renderMode === 2) {
        let name = path.replace(/\\/$/, '') + '/index.html'
        if (manifest.baseHref.length > 1 && name.startsWith(manifest.baseHref)) name = name.slice(manifest.baseHref.length)
        const asset = manifest.assets[name.replace(/^\\//, '')]
        if (asset) return new Response(await asset.text(), { headers: { 'x-size': asset.size, 'x-hash': asset.hash } })
        if (!this.allowStaticRouteRender) return null
      }
      const html = await app.render(path, request, () => page('index.server.html'))
      // What @angular/ssr does after an error of the router.
      if (html === null) return null
      return new Response(html, { status: route.status, headers: { 'content-type': 'text/html' } })
    }
  }
  export function ɵgetOrCreateAngularServerApp(options) { return (serverApp ??= new AngularServerApp(options)) }
  export function ɵdestroyAngularServerApp() { serverApp = undefined }
  export class AngularAppEngine {
    static ɵallowStaticRouteRender = false
    static ɵdisableAllowedHostsCheck = false
    static ɵhooks = new Hooks()
    static get hosts() { return AngularAppEngine.ɵdisableAllowedHostsCheck || engine.allowedHosts }
    async handle(request) {
      const { ɵgetOrCreateAngularServerApp } = await engine.entryPoints['']()
      const { ɵallowStaticRouteRender: allowStaticRouteRender, ɵhooks: hooks } = AngularAppEngine
      return ɵgetOrCreateAngularServerApp({ allowStaticRouteRender, hooks }).handle(request)
    }
  }
  export function createRequestHandler(handler) {
    handler.__ng_request_handler__ = true
    return handler
  }
`

/** `@angular/ssr/node` for the dev server. */
const SSR_NODE = `
  export { AngularAppEngine as AngularNodeAppEngine } from '@angular/ssr'
  export function createWebRequestFromNodeRequest(req) {
    return new Request(new URL(req.originalUrl ?? req.url, 'http://localhost'), { method: req.method })
  }
  export async function writeResponseToNodeResponse(response, res) {
    res.statusCode = response.status
    response.headers.forEach((value, name) => res.setHeader(name, value))
    res.end(await response.text())
  }
  export function createNodeRequestHandler(handler) {
    handler.__ng_node_request_handler__ = true
    return handler
  }
`

export const PAGE =
  '<html><head><base href="/"></head><body class="b"><app-root></app-root><script type="module" src="/main.js"></script></body></html>'

export const SERVER = `
  import { AngularAppEngine } from '@angular/ssr'
  const engine = new AngularAppEngine()
  export const handle = (request) => engine.handle(request)
`

/** main.server.ts with these routes, whose pages show their path. */
export const app = (routes: string, more = '') => `
  import { RenderMode } from '@angular/ssr'
  export default {
    routes: [${routes}],
    render: (path) => \`<app-root ng-server-context="ssg">page \${path}</app-root>\`,
    ${more}
  }
`
export const rendered = (path: string) =>
  `<app-root ng-server-context="ssg">page ${path}</app-root>`

export const PRERENDER_ALL = app(`
  { route: '/', renderMode: RenderMode.Prerender },
  { route: '/item/3', renderMode: RenderMode.Prerender, headers: { a: 'b' } },
  { route: '/item/*', renderMode: RenderMode.Server },
  { route: '/old', renderMode: RenderMode.Prerender, redirectTo: '/item/3' },
  { route: '/**', renderMode: RenderMode.Prerender },
`)

/** Writes `files` and the rest of the project into a new directory. */
export function project(files: Record<string, string>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-ssr-app-')))
  onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  const all: Record<string, string> = {
    'package.json': '{ "type": "module" }',
    'index.html': PAGE,
    'main.js': 'document.title = "client"',
    'node_modules/@angular/ssr/package.json':
      '{ "name": "@angular/ssr", "type": "module", "exports": { ".": "./index.mjs", "./node": "./node.mjs" } }',
    'node_modules/@angular/ssr/index.mjs': SSR,
    'node_modules/@angular/ssr/node.mjs': SSR_NODE,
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
