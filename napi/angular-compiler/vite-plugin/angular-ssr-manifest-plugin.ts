/**
 * Angular SSR Manifest Plugin
 *
 * Generates the Angular SSR manifests required by AngularNodeAppEngine.
 * Without these manifests, Angular throws:
 *   "Angular app engine manifest is not set."
 *
 * This plugin:
 * 1. Detects server builds (environments whose `consumer` is `server`, which
 *    includes the `ssr` environment `vite build --ssr` builds)
 * 2. Appends an import of the manifest setup to files that use AngularNodeAppEngine/AngularAppEngine
 * 3. Provides the client's built index.html as a server asset for SSR rendering
 * 4. Gives @angular/ssr the client's CSS for critical CSS inlining, and inlines it itself into the
 *    page that the browser renders (see critical-css.ts). Gives it the files of the client's lazy
 *    routes, too, to preload them (see angular-lazy-routes-plugin.ts)
 * 5. Adds the event dispatch contract to the server's page, for event replay (see contractInsertions)
 * 6. Prerenders the `RenderMode.Prerender` routes of a build (see angular-ssr-prerender.ts)
 * 7. Renders the pages of the dev server (see angular-ssr-dev.ts)
 *
 * @see https://github.com/voidzero-dev/oxc-angular-compiler/issues/60
 */

import { randomBytes } from 'node:crypto'
import { existsSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { readFile, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { basename, dirname, join, posix, relative, resolve } from 'node:path'

import type { Plugin, ResolvedConfig, Rolldown, ViteBuilder, ViteDevServer } from 'vite'
import { isRunnableDevEnvironment, normalizePath } from 'vite'

import { usesZoneJs } from './angular-async-downlevel-plugin.js'
import { type LazyEntryPoints, lazyEntryPoints } from './angular-lazy-routes-plugin.js'
import { hasVitestPlugin } from './angular-server-plugin.js'
import {
  devAllowedHosts,
  devManifestCode,
  devPage,
  devPolyfillsCode,
  ssrMiddleware,
} from './angular-ssr-dev.js'
import {
  addPrerendered,
  isPrerenderedPage,
  type OutputMode,
  type Page,
  PRERENDER_HOOK,
  prerender,
  PRERENDERED,
  type PrerenderResult,
  ServerLoadError,
  writePages,
} from './angular-ssr-prerender.js'
import {
  ASSETS_KEEP_MEDIA,
  type CriticalCssSupport,
  type CssFile,
  cssForLinkMedia,
  decodeAttributeValue,
  detectCriticalCss,
  escapeAttribute,
  findNonce,
  inlinedCss,
  linkedCssFiles,
  linkedCssMedia,
  type PageOptions,
  PLANS_KEEP_MEDIA,
  projectBeasties,
  rebaseCssUrls,
  withoutInlinedCss,
} from './critical-css.js'
import { bodyStartTag, forEachStartTag } from './html-body-tag.js'
import { installedAngularVersion } from './utils/angular-version.js'
import { insertAll, type Insertions } from './utils/insertions.js'
import { identitySourceMap, prependImport } from './utils/jit-compiler-import.js'
import { findPackageJson } from './utils/package-json.js'
import { readsSourcemap } from './utils/sourcemap.js'

/**
 * Unsafe characters that need escaping in template literals.
 */
const UNSAFE_CHAR_MAP: Record<string, string> = {
  '`': '\\`',
  $: '\\$',
  '\\': '\\\\',
}

function escapeUnsafeChars(str: string): string {
  return str.replace(/[$`\\]/g, (c) => UNSAFE_CHAR_MAP[c])
}

/**
 * The page as the body of a template literal. Its text never holds the prefix
 * of the watch placeholders (see PAGE_PREFIX): `\x5f` reads as the same `_`.
 */
function pageLiteralBody(page: string): string {
  return escapeUnsafeChars(page).replaceAll(PAGE_PREFIX, '\\x5f' + PAGE_PREFIX.slice(1))
}

/**
 * A value as JSON, which never holds the prefix of the watch placeholders: in
 * JSON a letter or `_` is only in a string, where `\u005f` reads as the same `_`.
 */
function guardedJson(value: unknown): string {
  return JSON.stringify(value).replaceAll(PAGE_PREFIX, '\\u005f' + PAGE_PREFIX.slice(1))
}

/** A value as a string literal in single quotes. */
function quoted(value: string): string {
  return `'${JSON.stringify(value).slice(1, -1).replaceAll("'", "\\'")}'`
}

/**
 * A Map of the object's entries that also has them as its own properties.
 *
 * @angular/ssr 19.0.0-19.0.2 read the app manifest's `assets` and the engine
 * manifest's `entryPoints` as Maps (`get`, `has`, `size`); 19.0.3+ read them as
 * objects (`assets[path]`, `Object.keys(entryPoints)`, `entryPoints[locale]`).
 * The installed @angular/ssr is resolved from the entry, maybe only at run
 * time, and its version need not match @angular/core's, so the manifest
 * serves both. Asset keys end in `.html` or `.css` (critical CSS files, see
 * critical-css.ts), so neither a lookup nor `Object.assign` hits a Map or
 * Object method or `__proto__`.
 */
function mapAndObject(object: string): string {
  return `((o) => Object.assign(new Map(Object.entries(o)), o))(${object})`
}

/**
 * Generate the code that calls ɵsetAngularAppManifest.
 *
 * This sets up the app-level manifest with bootstrap function and server assets.
 */
export function generateAppManifestCode(options: {
  ssrEntryImport: string
  baseHref: string
  indexHtmlContent: string
  /** The manifest's critical CSS fields and CSS assets (see criticalCssCode); default: none. */
  criticalCss?: CriticalCssCode
  /** The critical CSS of index.csr.html (see csrCriticalCss); default: none. */
  csrCss?: Insertions
  /** The text of `@angular/core/event-dispatch-contract.min.js` (see contractInsertions); default: none. */
  eventDispatchContract?: string
  /** The files of the client for its lazy routes (see lazyEntryPoints); default: none. */
  entryPoints?: LazyEntryPoints
}): string {
  const { ssrEntryImport, baseHref, indexHtmlContent, criticalCss = NO_CRITICAL_CSS } = options
  return appManifestCode(ssrEntryImport, baseHref, {
    page: `\`${pageLiteralBody(indexHtmlContent)}\``,
    size: String(pageSize(indexHtmlContent)),
    csr: insertionsCode(csrInsertions(indexHtmlContent, options.csrCss)),
    server: insertionsCode(contractInsertions(indexHtmlContent, options.eventDispatchContract)),
    criticalCss,
    entryPoints: entryPointsCode(options.entryPoints),
  })
}

/** What the app manifest takes from the client, as JavaScript expressions. */
interface PageCode {
  page: string
  /** The page's size (see pageSize). */
  size: string
  /** What index.csr.html adds to the page (see csrInsertions and insertionsCode). */
  csr: string
  /** What index.server.html adds to it (see contractInsertions). */
  server: string
  criticalCss: CriticalCssCode
  /** See entryPointsCode. */
  entryPoints: string
}

/** The critical CSS parts of the app manifest, as object literals of one line. */
export interface CriticalCssCode {
  /** `inlineCriticalCss`, and `criticalCssPlans` and `nonce` for @angular/ssr 22.2+. */
  fields: string
  /** The CSS files as server assets for @angular/ssr before 22.2, by bare file name. */
  assets: string
}

const NO_CRITICAL_CSS: CriticalCssCode = { fields: '{ inlineCriticalCss: false }', assets: '{}' }

/**
 * The critical CSS parts of the app manifest for the page and the client CSS,
 * as the Angular CLI writes them for the installed @angular/ssr (see
 * critical-css.ts). `support` undefined turns inlining off. `base` is Vite's
 * `base`, to find the CSS files that the page links. `warn` gets what the
 * runtime cannot inline.
 */
export function criticalCssCode(
  support: CriticalCssSupport | undefined,
  page: string,
  css: readonly CssFile[],
  base: string,
  warn: (message: string) => void,
): CriticalCssCode {
  if (!support || support.shape === 'none') return NO_CRITICAL_CSS

  // The runtime inlines a sheet without the `media` of its link, so the CSS of
  // a file the page links only with `media` goes in `@media` (see
  // cssForLinkMedia). The CLI links its CSS without `media`; Vite keeps the
  // `media` of a link in index.html.
  const media = linkedCssMedia(pageText(page), base)

  if (support.shape === 'plans') {
    // Like the CLI: a plan per CSS file, with the file's path as `href`. The
    // runtime matches a link whose href, without `./`, `/`, query and hash,
    // is that path or ends in `/` and it, so any Vite `base` works. The nonce
    // goes on the inlined <style> and the script that swaps `media`, which a
    // CSP would block without it.
    const plans: unknown[] = []
    for (const file of css) {
      const scoped = cssForLinkMedia(file.text, media.get(file.fileName), PLANS_KEEP_MEDIA)
      if (scoped.reason !== undefined) {
        // No plan, so the runtime leaves the link as it is (and logs that it
        // cannot find the sheet) instead of loading it for all media.
        warn(
          `${file.fileName} gets no critical CSS: ${scoped.reason}. @angular/ssr logs ` +
            '"Unable to locate stylesheet" for it on each render.',
        )
        continue
      }
      try {
        plans.push(support.compile(scoped.css, file.fileName))
      } catch (error) {
        warn(`could not compile ${file.fileName} for critical CSS: ${String(error)}`)
      }
    }
    const nonce = findNonce(pageText(page))
    const fields = ['inlineCriticalCss: true']
    if (plans.length) fields.push(`criticalCssPlans: ${guardedJson(plans)}`)
    if (nonce) fields.push(`nonce: ${guardedJson(nonce)}`)
    return { fields: `{ ${fields.join(', ')} }`, assets: '{}' }
  }

  // Before 22.2 the runtime reads a linked stylesheet as the asset named by
  // its last path segment, so two files of the same name cannot both be read.
  const assets: string[] = []
  const names = new Map<string, string>()
  for (const file of css) {
    const name = file.fileName.slice(file.fileName.lastIndexOf('/') + 1)
    const first = names.get(name)
    if (first !== undefined) {
      warn(
        `${file.fileName} and ${first} have the same file name, and @angular/ssr before 22.2 ` +
          `reads critical CSS by file name, so pages that link ${file.fileName} inline ${first}.`,
      )
      continue
    }
    names.set(name, file.fileName)
    const scoped = cssForLinkMedia(file.text, media.get(file.fileName), ASSETS_KEEP_MEDIA)
    // An empty asset, which the runtime leaves the link as it is for.
    if (scoped.reason !== undefined)
      warn(`${file.fileName} gets no critical CSS: ${scoped.reason}.`)
    const text = scoped.reason === undefined ? rebaseCssUrls(scoped.css, file.fileName) : ''
    assets.push(
      `${guardedJson(name)}: { size: ${Buffer.byteLength(text, 'utf-8')}, hash: '', ` +
        `text: () => Promise.resolve(${guardedJson(text)}) }`,
    )
  }
  return {
    fields: '{ inlineCriticalCss: true }',
    assets: assets.length ? `{ ${assets.join(', ')} }` : '{}',
  }
}

/** The text of the page in a template literal, which reads CRLF and CR as LF. */
function pageText(page: string): string {
  return page.replace(/\r\n?/g, '\n')
}

/**
 * The UTF-8 byte length of the text that `text()` returns, like the Angular
 * CLI, which subtracts one byte for each CRLF (@angular/build
 * src/utils/server-rendering/manifest.ts). A lone CR reads as LF, one byte too.
 */
function pageSize(page: string): number {
  return Buffer.byteLength(pageText(page), 'utf-8')
}

/**
 * Where index.csr.html adds ` ngcm=""` to the page, or -1 to add nothing.
 *
 * Like the Angular CLI's addNgcmAttribute (@angular/build
 * src/utils/index-file/ngcm-attribute.ts), the attribute goes after the
 * attributes of the first `<body>` start tag, unless that tag has `ngcm`
 * already. @angular/core skips its hydration warning (NG0505) on a page whose
 * body has `ngcm`. No `<body>` start tag, or one cut off at the end, adds nothing.
 *
 * The offset is in the text of the embedded template literal, which reads CRLF
 * and CR as LF. The page is read as parse5, which the CLI uses, tokenizes it
 * (see bodyStartTag), so a `<body` inside a comment, an attribute value, the
 * text of an element such as `<script>` or `<title>`, or a CDATA section in SVG
 * or MathML is not the tag.
 */
export function ngcmOffset(page: string): number {
  const tag = bodyStartTag(pageText(page))
  return !tag || tag.hasNgcm ? -1 : tag.attrsEnd
}

/** The attribute that index.csr.html adds to its `<body>` (see ngcmOffset). */
const NGCM = ' ngcm=""'

/** What index.csr.html adds to the page: its critical CSS (see csrCriticalCss) and `ngcm`. */
function csrInsertions(page: string, css: Insertions = []): Insertions {
  const at = ngcmOffset(page)
  return at < 0 ? css : [...css, [at, NGCM] as const].sort(([a], [b]) => a - b)
}

/** The page of a built index.html or index.csr.html, without what the build added to it. */
function originalPage(built: string): string {
  const html = withoutInlinedCss(built)
  const end = bodyStartTag(html)?.attrsEnd ?? 0
  return html.slice(0, end).endsWith(NGCM)
    ? html.slice(0, end - NGCM.length) + html.slice(end)
    : html
}

/** An array literal of one line with each offset, text and size. */
function insertionsCode(added: Insertions): string {
  const items = added.map(
    ([at, text]) => `[${at}, ${guardedJson(text)}, ${Buffer.byteLength(text)}]`,
  )
  return `[${items.join(', ')}]`
}

/**
 * The critical CSS of index.csr.html, which the Angular CLI inlines when it builds the page, too,
 * with the beasties of @angular/ssr.
 */
async function csrCriticalCss(
  support: CriticalCssSupport | undefined,
  page: string,
  css: readonly CssFile[],
  options: PageOptions,
  warn: (message: string) => void,
): Promise<Insertions> {
  if (!support || support.shape === 'none' || !support.beasties) return []
  try {
    return await inlinedCss(pageText(page), css, options, support.beasties, warn)
  } catch (error) {
    warn(`could not inline the critical CSS of index.csr.html: ${String(error)}`)
    return []
  }
}

/** The path of the page's `<base href>`, as @angular/ssr reads it. */
function documentBase(page: string): string {
  let href = ''
  forEachStartTag(pageText(page), (tag) => {
    if (tag.name !== 'base' || !tag.attrs.has('href')) return false
    href = decodeAttributeValue(tag.attrs.get('href')!)
    return true
  })
  try {
    return new URL(href, 'http://localhost').pathname
  } catch {
    return '/'
  }
}

/**
 * What index.server.html adds to the page.
 *
 * Like the Angular CLI's addEventDispatchContract (@angular/build
 * src/utils/index-file/add-event-dispatch-contract.ts), a script with `contract`
 * goes after the first `<body>` start tag: it records the events before the
 * app hydrates. @angular/platform-server fills it in when the app uses event
 * replay or incremental hydration (`hydrate on interaction` and `hover` need it)
 * and removes it otherwise, and it does neither without the script. The CLI's
 * addNonce then gives the script the page's nonce. No `<body>` start tag adds
 * nothing.
 */
function contractInsertions(page: string, contract: string | undefined): Insertions {
  const html = pageText(page)
  const tag = contract === undefined ? undefined : bodyStartTag(html)
  if (!tag) return []
  const nonce = findNonce(html)
  const script =
    '<script type="text/javascript" id="ng-event-dispatch-contract"' +
    `${nonce ? ` nonce="${escapeAttribute(nonce)}"` : ''}>${contract}</script>`
  return [[tag.end, script]]
}

/**
 * The files to preload for each lazy route, on one line. @angular/ssr 19.1 to 20.0.3 reads the
 * `path` of each file, and later versions want a string. It is both, and one object for each file,
 * as they leave out the duplicates. Older versions preload nothing.
 */
function entryPointsCode(entryPoints: LazyEntryPoints = {}): string {
  const files = new Map<string, number>()
  const modules: string[] = []
  for (const [name, paths] of Object.entries(entryPoints)) {
    const list = paths.map((path) => {
      if (!files.has(path)) files.set(path, files.size)
      return `files[${files.get(path)}]`
    })
    modules.push(`${guardedJson(name)}: [${list.join(', ')}]`)
  }
  if (!modules.length) return 'undefined'
  return (
    `((files) => ({ ${modules.join(', ')} }))` +
    `(${guardedJson([...files.keys()])}.map((path) => Object.assign(new String(path), { path })))`
  )
}

/** The app manifest for the page. */
function appManifestCode(ssrEntryImport: string, baseHref: string, page: PageCode): string {
  // Like the Angular CLI in server output mode, ship the page as both assets.
  // `index.server.html` is rendered on the server. `index.csr.html` is served
  // as is: for `RenderMode.Client` routes, and by
  // `AngularServerApp.serveClientSidePage` (19.2.21+, 20.3.17+, 21.1.5+, 21.2;
  // gone in 22) when a request fails header validation with no `allowedHosts`
  // (as here); later patches also fail any untrusted X-Forwarded-* header.
  // The page is embedded once; index.csr.html adds its critical CSS and the
  // CLI's `ngcm` attribute (see csrInsertions), and index.server.html the CLI's
  // event dispatch contract (see contractInsertions). @angular/ssr only calls
  // `text()` of these two assets, never reads `size` or `hash`.
  // Like the CLI, the manifest gives @angular/ssr the client CSS, so rendered
  // pages get critical CSS: CSS server assets and `inlineCriticalCss` before
  // 22.2, `criticalCssPlans` and `nonce` in 22.2+ (see criticalCssCode).
  return `
import { ɵsetAngularAppManifest as __oxc_setAppManifest } from '@angular/ssr';

const __oxc_page = {
  size: ${page.size},
  hash: '',
  text: () => Promise.resolve(${page.page}),
};
const __oxc_pageWith = (added) => ({
  size: added.reduce((sum, [, , size]) => sum + size, __oxc_page.size),
  hash: '',
  text: () => __oxc_page.text().then((html) =>
    added.reduceRight((page, [at, text]) => page.slice(0, at) + text + page.slice(at), html)),
});

const __oxc_indexCsrHtml = __oxc_pageWith(${page.csr});
const __oxc_indexHtml = __oxc_pageWith(${page.server});

const __oxc_prerendered = typeof ${PRERENDERED} === 'function' ? ${PRERENDERED}() : undefined;
const __oxc_appManifest = {
  bootstrap: () => import(${quoted(ssrEntryImport)}).then(m => m.default),
  ...${page.criticalCss.fields},
  baseHref: ${quoted(baseHref)},
  locale: undefined,
  routes: __oxc_prerendered?.routes,
  entryPointToBrowserMapping: ${page.entryPoints},
  assets: ${mapAndObject(`{
    'index.csr.html': __oxc_indexCsrHtml,
    'index.server.html': __oxc_indexHtml,
    ...${page.criticalCss.assets},
    ...__oxc_prerendered?.assets,
  }`)},
};
__oxc_setAppManifest(__oxc_appManifest);
`
}

/**
 * Generate the code that calls ɵsetAngularAppEngineManifest.
 *
 * This sets up the engine-level manifest with entry points and locale support.
 */
export function generateAppEngineManifestCode(options: {
  basePath: string
  /** Hosts that the engine answers besides those of its own options (default: none). */
  allowedHosts?: string[]
}): string {
  let { basePath, allowedHosts = [] } = options

  // Remove trailing slash but retain leading slash (matching Angular behavior)
  if (basePath.length > 1 && basePath.at(-1) === '/') {
    basePath = basePath.slice(0, -1)
  }

  // A prerender route without a page (an unknown URL that `**` matches) is a 404
  // in a prerendered server, as in the CLI's. A server that was not prerendered
  // renders its prerender routes on request, as `ng serve` does: @angular/ssr
  // would answer none of them.
  return `
import {
  ɵsetAngularAppEngineManifest as __oxc_setEngineManifest,
  ɵgetOrCreateAngularServerApp as __oxc_getOrCreateAngularServerApp,
  ɵdestroyAngularServerApp as __oxc_destroyAngularServerApp,
  ɵextractRoutesAndCreateRouteTree as __oxc_extractRoutesAndCreateRouteTree,
} from '@angular/ssr';

__oxc_setEngineManifest({
  basePath: ${quoted(basePath)},
  allowedHosts: ${JSON.stringify(allowedHosts)},
  supportedLocales: { '': '' },
  entryPoints: ${mapAndObject(`{
    '': () => Promise.resolve({
      ɵgetOrCreateAngularServerApp: (options) =>
        __oxc_getOrCreateAngularServerApp(
          __oxc_prerendered ? options : { ...options, allowStaticRouteRender: true },
        ),
      ɵdestroyAngularServerApp: __oxc_destroyAngularServerApp,
      ɵextractRoutesAndCreateRouteTree: __oxc_extractRoutesAndCreateRouteTree,
    }),
  }`)},
});

globalThis.${PRERENDER_HOOK}?.({
  manifest: __oxc_appManifest,
  getOrCreateAngularServerApp: __oxc_getOrCreateAngularServerApp,
  destroyAngularServerApp: __oxc_destroyAngularServerApp,
  extractRoutesAndCreateRouteTree: __oxc_extractRoutesAndCreateRouteTree,
});
`
}

export interface SsrManifestPluginOptions {
  /** Path to main.server.ts (the Angular SSR bootstrap file). Auto-detected if not specified. */
  ssrEntry?: string
  /**
   * Give @angular/ssr the client CSS, so it inlines the critical CSS of each
   * rendered page (default: true, as the Angular CLI's production builds).
   * `true` also inlines it into the pages of an app without a server, with the
   * beasties of the project.
   */
  inlineCriticalCss?: boolean
  /**
   * What the build prerenders, as the Angular CLI's `outputMode` (default: the
   * `RenderMode.Prerender` routes of the app's server routes, as `server`).
   */
  outputMode?: OutputMode
  /** Set to false to render the prerender routes on request (default: true). */
  prerender?: boolean
  /** Whether the app runs without zone.js (default: whether zone.js is not installed). */
  zoneless?: boolean
}

// In `vite build --app --watch`, the server's manifest holds free identifiers
// that start with this until its renderChunk fills in the page of the client
// round. Each plugin instance adds a random part (see ssrManifestPlugin), so
// user code cannot hold them, and an embedded page never holds the prefix.
const PAGE_PREFIX = '__oxc_angular_index_html'

// The entry imports its manifest module as `./<entry file>?oxc-angular-ssr-manifest`,
// which resolves to `<entry path>?oxc-angular-ssr-manifest`. Neither looks like a
// bare import, so `external` rules for bare imports do not catch them.
const MANIFEST_QUERY = '?oxc-angular-ssr-manifest'
// The same for the module with what the server needs before it runs any code of the app.
const POLYFILLS_QUERY = '?oxc-angular-ssr-polyfills'
const MODULE_FILTER = /\?oxc-angular-ssr-(?:manifest|polyfills)$/

// The classes of @angular/ssr that render pages. The `CommonEngine` takes no manifests.
const APP_ENGINE = /\bAngular(?:Node)?AppEngine\b/
const COMMON_ENGINE = /\bCommonEngine\b/

// `renderMode: RenderMode.Prerender` in the server routes of an app.
const PRERENDER_MODE = /\bPrerender\b/

const MINIMAL_PAGE = '<!DOCTYPE html><html><head></head><body><app-root></app-root></body></html>'

/**
 * What the CLI's `polyfills.server.mjs` loads: zone.js, for an app that uses it, and the DOM types
 * (`HTMLElement`), which `@angular/platform-server` itself sets no sooner than for the first page.
 */
function serverPolyfills(zoneJs: boolean, platform: string): string[] {
  return [
    ...(zoneJs ? [platform === 'node' ? 'zone.js/node' : 'zone.js'] : []),
    '@angular/platform-server/init',
  ]
}

/** Whether Node.js finds the package of `source` from `importer`. */
function isInstalled(source: string, importer: string): boolean {
  try {
    createRequire(importer).resolve(source)
  } catch (error) {
    return (error as NodeJS.ErrnoException).code !== 'MODULE_NOT_FOUND'
  }
  return true
}

type Environment = NonNullable<Rolldown.PluginContext['environment']>
type EnvironmentConfig = Environment['config']

/** One build of the `client` environment, while the server may wait for its page. */
interface ClientRound {
  promise: Promise<void>
  resolve: () => void
  /** The round ended with an error, so it built no page. */
  failed?: boolean
}

/** What the build of a server environment needs to know to prerender its routes. */
interface ServerBuild {
  /** The entry and the manifest module it imports, once load made the manifests. */
  manifest?: { entry: string; id: string }
  /** Whether indexHtmlContent is the page of a client build, not a fallback. */
  clientPage: boolean
  /** The critical CSS of index.csr.html (see csrCriticalCss). */
  csrCss?: Insertions
  /** Whether a module of the app names `RenderMode.Prerender`. */
  prerenderRoutes: boolean
}

/** What a watched server environment embedded, to know when it must rebuild. */
interface ServerState {
  /** The page and CSS its last round embedded (see clientKey). */
  page?: string
  /** Its renderChunk calls that wait for a client round. */
  waiting: number
  /**
   * It is between buildStart and the point where renderChunk takes the page.
   * Such a build takes the newest client page by itself, so it needs no rebuild.
   */
  building: boolean
  /** It gave the warning of this round. */
  warned: boolean
}

// The dirs of the files below, removed when the process exits normally. Vite
// sets no signal handler for `vite build --watch`, so a watch stopped with
// Ctrl+C leaves its empty dir to the system's temp cleanup. A signal handler
// here would change how the process exits, so there is none.
const stampDirs: string[] = []

/**
 * Makes a file that a watched build watches, to start another round. It lives
 * in a new private dir (mode 0700), so no other user can plant a link there or
 * make it read-only.
 * The dir is in the temp dir, by its real path: rolldown does not watch files
 * in node_modules (Vite's cacheDir), and on macOS it missed changes to a file
 * under the /var symlink of the temp dir.
 */
export function createStampFile(): string {
  const dir = mkdtempSync(join(realpathSync(tmpdir()), 'oxc-angular-ssr-'))
  if (stampDirs.length === 0) {
    process.once('exit', () =>
      stampDirs.forEach((path) => rmSync(path, { recursive: true, force: true })),
    )
  }
  stampDirs.push(dir)
  const path = join(dir, 'client.stamp')
  writeFileSync(path, '', { flag: 'wx' })
  return path
}

/** The files that {@link createStampFile} makes. */
export const STAMP_FILE = /[\\/]oxc-angular-ssr-[^\\/]+[\\/]client\.stamp$/

function newClientRound(): ClientRound {
  let resolve!: () => void
  const promise = new Promise<void>((r) => (resolve = r))
  return { promise, resolve }
}

function sourceText(source: string | Uint8Array): string {
  return typeof source === 'string' ? source : Buffer.from(source).toString()
}

/** The HTML files of a client bundle. */
function bundlePages(bundle: Rolldown.OutputBundle): Rolldown.OutputAsset[] {
  return Object.values(bundle).filter(
    (output) => output.type === 'asset' && output.fileName.endsWith('.html'),
  ) as Rolldown.OutputAsset[]
}

/** All CSS files of a client bundle, as the Angular CLI takes all of its CSS output files. */
function bundleCss(bundle: Rolldown.OutputBundle): CssFile[] {
  const files: CssFile[] = []
  for (const output of Object.values(bundle)) {
    if (output.type === 'asset' && output.fileName.endsWith('.css')) {
      files.push({ fileName: output.fileName, text: sourceText(output.source) })
    }
  }
  return files
}

/**
 * The text of `@angular/core/event-dispatch-contract.min.js`, which the Angular
 * CLI reads too, from the @angular/core that one of the files imports.
 */
async function readEventDispatchContract(fromFiles: string[]): Promise<string> {
  for (const file of fromFiles) {
    const core = findPackageJson('@angular/core', dirname(file))
    if (core) return readFile(join(dirname(core), 'event-dispatch-contract.min.js'), 'utf-8')
  }
  throw new Error('@angular/core not found')
}

/**
 * The chunk with the manifest module, and the entry chunk to load it through:
 * the one of the file that imports the manifest, else one that imports the chunk.
 */
function serverChunks(
  bundle: Rolldown.OutputBundle,
  manifest: { entry: string; id: string },
): { entry?: string; manifestChunk?: string } {
  const chunks = Object.values(bundle).filter((output) => output.type === 'chunk')
  const manifestChunk = chunks.find((chunk) => chunk.moduleIds.includes(manifest.id))?.fileName
  if (!manifestChunk) return {}
  const loads = (fileName: string, seen = new Set<string>()): boolean => {
    if (fileName === manifestChunk) return true
    if (seen.has(fileName)) return false
    seen.add(fileName)
    const chunk = bundle[fileName]
    return chunk?.type === 'chunk' && chunk.imports.some((name) => loads(name, seen))
  }
  const entries = chunks.filter((chunk) => chunk.isEntry)
  const entry =
    entries.find(
      ({ facadeModuleId }) => facadeModuleId && normalizePath(facadeModuleId) === manifest.entry,
    ) ?? entries.find((chunk) => loads(chunk.fileName))
  return { entry: entry?.fileName, manifestChunk }
}

/** What a server embeds from a client round, to compare rounds. */
function clientKey(page: string, css: readonly CssFile[], entryPoints?: LazyEntryPoints): string {
  return JSON.stringify([page, css, entryPoints])
}

function isBuilder(environment: Environment): boolean {
  return !!environment.getTopLevelConfig?.().builder
}

function isWatch(environment: Environment, meta: Rolldown.PluginContextMeta | undefined): boolean {
  return !!(meta?.watchMode || environment.config.build?.watch)
}

/**
 * A server environment of `vite build --app --watch`. The client and server
 * environments build at the same time, so its page is filled in at render time.
 */
function isAppWatchServer(
  environment: Environment,
  meta: Rolldown.PluginContextMeta | undefined,
): boolean {
  return (
    environment.config.consumer === 'server' &&
    isWatch(environment, meta) &&
    isBuilder(environment) &&
    !!environment.config.environments?.client
  )
}

/** The `client` environment of `vite build --app`, the one whose page the server embeds. */
function isAppClient(environment: Environment): boolean {
  return (
    environment.name === 'client' &&
    environment.config.consumer === 'client' &&
    isBuilder(environment)
  )
}

function clientOutDir(config: EnvironmentConfig): string | undefined {
  const outDir = config.environments?.client?.build?.outDir
  return outDir && resolve(config.root, outDir)
}

type ClientConfig = Pick<ResolvedConfig, 'root' | 'environments'>
type Input = Rolldown.InputOption

/** The HTML files that the client is built from, by the path that Vite gives them in its outDir. */
function htmlInputs({ root, environments }: ClientConfig): string[] {
  const client = environments?.client
  // Vite 8.3+ has an `input` of the environment, too.
  const input = client?.build?.rolldownOptions?.input ?? (client as { input?: Input })?.input
  return (typeof input === 'string' ? [input] : Object.values(input ?? {}))
    .filter((file) => file.endsWith('.html'))
    .map((file) => {
      // Vite looks for `/index.html` in the root first.
      const inRoot = join(root, file)
      const path = file.startsWith('/') && existsSync(inRoot) ? inRoot : resolve(root, file)
      return normalizePath(relative(root, path))
    })
}

/**
 * The page of the app: the only HTML input of the client, or the only one with the name
 * `index.html`, else that of the root, which Vite takes.
 */
function clientPageFile(config: ClientConfig): string {
  const inputs = htmlInputs(config)
  if (inputs.length === 1) return inputs[0]
  const named = inputs.filter((file) => posix.basename(file) === 'index.html')
  return named.length === 1 ? named[0] : 'index.html'
}

/** Says which pages the client has, when none of them is known to be the one of the app. */
function manyPages(config: ClientConfig, built: string[]): string {
  const pages = built.length ? built : htmlInputs(config)
  return pages.length > 1 && !pages.includes('index.html')
    ? ` The client has the pages ${pages.join(', ')}: name only the one of the app index.html.`
    : ''
}

/**
 * Fills in the `%NAME%` of index.html in the dev server, as Vite does for each page (its
 * `htmlEnvHook`): @angular/ssr reads the routes of the app before that, with the
 * `<base href="%BASE_URL%">` of the page.
 */
function fillInEnv(page: string, { env, define }: ResolvedConfig): string {
  const values: Record<string, unknown> = { ...env }
  for (const [key, value] of Object.entries(define ?? {})) {
    if (!key.startsWith('import.meta.env.')) continue
    let text = typeof value === 'string' ? value : JSON.stringify(value)
    try {
      const parsed: unknown = JSON.parse(text)
      if (typeof parsed === 'string') text = parsed
    } catch {
      // An expression.
    }
    values[key.slice('import.meta.env.'.length)] = text
  }
  return page.replace(/%(\S+?)%/g, (match, name) => (name in values ? String(values[name]) : match))
}

/**
 * The page to embed when the client built none in this run: the page in the
 * client's outDir from an earlier run, the source page, or a minimal page.
 * `warning` says why the page may be wrong. `css` (with `base`, Vite's `base`)
 * also reads the CSS files that the built page links; the other pages link no
 * built CSS. `built`: the pages that the client built, when it is none of them.
 */
async function fallbackPage(
  config: EnvironmentConfig,
  builder: boolean,
  advice: string,
  built: string[],
  css?: { base: string },
): Promise<{ page: string; warning?: string; css: CssFile[]; built?: boolean }> {
  // A client built by an earlier run. buildStart runs before Vite empties outDir.
  const clientDir = clientOutDir(config)
  const file = clientPageFile(config)
  const builtPath = clientDir && join(clientDir, file)
  if (clientDir) {
    // An earlier server build may have prerendered `/` into index.html or removed it. It then moved
    // the client's page to index.csr.html, unless the app shell is there.
    for (const name of new Set([file, 'index.html', 'index.csr.html'])) {
      const path = join(clientDir, name)
      // Undefined: not built yet.
      const text = await readFile(path, 'utf-8').catch(() => undefined)
      if (text === undefined || isPrerenderedPage(text)) continue
      const page = originalPage(text)
      return {
        page,
        built: true,
        warning: builder
          ? `${path} comes from an earlier client build and may be stale.` + advice
          : undefined,
        css: css ? await linkedCssFiles(pageText(page), clientDir, css.base) : [],
      }
    }
  }

  const many = manyPages(config, built)
  const sourcePath = resolve(config.root, file)
  try {
    const page = await readFile(sourcePath, 'utf-8')
    return {
      page,
      css: [],
      warning:
        `built client ${file} not found${builtPath ? ` at ${builtPath}` : ''}; ` +
        `embedding the source ${sourcePath}, so server- and client-rendered pages will load the source entry.` +
        many +
        (builder
          ? advice
          : ' Build the client first (`vite build --app`) or set ' +
            '`environments.client.build.outDir`.'),
    }
  } catch {
    // No page at all: one with only the root element.
    return {
      page: MINIMAL_PAGE,
      css: [],
      warning:
        `no ${file} found at ${builtPath ? `${builtPath} or ` : ''}${sourcePath}; ` +
        'embedding a minimal page with no app scripts, so server-rendered pages do not hydrate ' +
        'and client-rendered pages stay blank.' +
        many +
        (builder
          ? advice
          : ' Build the client first (`vite build --app`), add an index.html, or set ' +
            '`environments.client.build.outDir`.'),
    }
  }
}

/**
 * Vite plugin that generates Angular SSR manifests for AngularNodeAppEngine.
 */
export function ssrManifestPlugin(options: SsrManifestPluginOptions): Plugin {
  const nonce = randomBytes(8).toString('hex')
  const PAGE_TOKEN = `${PAGE_PREFIX}_${nonce}__`
  const PAGE_SIZE_TOKEN = `${PAGE_PREFIX}_size_${nonce}__`
  // The array literals of csrInsertions and contractInsertions.
  const CSR_TOKEN = `${PAGE_PREFIX}_csr_${nonce}__`
  const CONTRACT_TOKEN = `${PAGE_PREFIX}_contract_${nonce}__`
  // Object literals of the critical CSS fields and the CSS assets (see criticalCssCode).
  const CSS_FIELDS_TOKEN = `${PAGE_PREFIX}_css_fields_${nonce}__`
  const CSS_ASSETS_TOKEN = `${PAGE_PREFIX}_css_assets_${nonce}__`
  // The expression of entryPointsCode.
  const ENTRY_POINTS_TOKEN = `${PAGE_PREFIX}_entry_points_${nonce}__`
  const inlineCriticalCss = options.inlineCriticalCss !== false

  let resolvedConfig: ResolvedConfig
  let ssrEntryPath: string
  let devServer: ViteDevServer | undefined
  /** Whether the config sets `server.cors`. */
  let hasOwnCors = false
  // The global variable with the dev server, for the module of the manifests.
  // That runs in the module runner of a server environment, in this process.
  const DEV_SERVER = `__oxc_angular_dev_server_${nonce}`
  const globals = globalThis as Record<string, unknown>
  let indexHtmlContent: string | undefined
  // The client CSS for critical CSS, from the same build as indexHtmlContent.
  let indexCss: CssFile[] = []
  // The client environment's built page, when it was built first in this run.
  let clientIndexHtml: Rolldown.OutputAsset | undefined
  // The HTML files that it built instead, when none is known to be the page of the app.
  let clientOtherPages: string[] = []
  // The CSS files of that client bundle.
  let clientIndexCss: CssFile[] = []
  // The files of the lazy routes of the client that was built last in this run.
  let clientEntryPoints: LazyEntryPoints | undefined
  // The files that the client environment wrote in this run.
  const clientFiles: string[] = []
  // What each server environment that is not watched may prerender.
  const serverBuilds = new Map<string, ServerBuild>()
  // The fallback warning of each server environment, emitted once it injects the manifest.
  const fallbackWarnings = new Map<string | undefined, string>()

  // `vite build --app --watch` (#705). Like the Angular CLI, each server round
  // must embed the page of the same client round, but the two environments
  // build at the same time. So the server waits for that round in renderChunk.

  // The page the `client` environment built last in this run, and its CSS files.
  let clientPage: string | undefined
  let clientPageCss: CssFile[] = []
  // The client round in progress.
  let clientRound: ClientRound | undefined
  // The first client round ended (with or without a page).
  let firstRoundDone = false
  const firstRound = newClientRound()
  let appBuilder: ViteBuilder | undefined
  // `builder.build` was called for the client, so its first round will come.
  let clientBuildStarted = false
  // A file each watched server environment watches. Rolldown has no call that
  // starts a rebuild, so the client writes this file when a server needs its page.
  let stampPath: string | undefined
  // Making the file failed once, so do not try (and warn) again.
  let stampFailed = false
  const servers = new Map<string, ServerState>()

  // How the @angular/ssr of each server entry inlines critical CSS, and the
  // entry of each watched server environment (its renderChunk needs it).
  const criticalCssSupport = new Map<string, Promise<CriticalCssSupport>>()
  const watchEntries = new Map<string, string>()
  const warnedCriticalCss = new Set<string>()
  const detectSupport = async (
    entry: string,
    warn: (message: string) => void,
  ): Promise<CriticalCssSupport | undefined> => {
    if (!inlineCriticalCss) return undefined
    let support = criticalCssSupport.get(entry)
    if (!support) criticalCssSupport.set(entry, (support = detectCriticalCss(entry)))
    const result = await support
    // Once per plugin instance, also across entries and watch rounds.
    if (result.warning && !warnedCriticalCss.has(result.shape)) {
      warnedCriticalCss.add(result.shape)
      warn(result.warning)
    }
    return result
  }

  const pageOptions = (page?: string): PageOptions => ({
    base: resolvedConfig.base,
    page,
    cspNonce: resolvedConfig.html?.cspNonce,
  })
  /**
   * Whether the app has a server, in this build or another one. Its pages have their critical CSS
   * from there.
   */
  const hasServer = () =>
    existsSync(ssrEntryPath) ||
    Object.values(resolvedConfig.environments).some(({ consumer }) => consumer === 'server')

  // The event dispatch contract of the @angular/core of each server entry.
  const eventDispatchContracts = new Map<string, Promise<string | undefined>>()
  const eventDispatchContract = (entry: string, warn: (message: string) => void) => {
    let contract = eventDispatchContracts.get(entry)
    if (!contract) {
      contract = readEventDispatchContract([entry, ssrEntryPath]).catch((error: unknown) => {
        // Once per entry, also across watch rounds.
        warn(
          `could not read @angular/core/event-dispatch-contract.min.js from ${entry} ` +
            `(${String(error)}), so rendered pages do not replay the events before hydration, ` +
            'and `@defer` blocks with `hydrate on interaction` or `hydrate on hover` do not hydrate.',
        )
        return undefined
      })
      eventDispatchContracts.set(entry, contract)
    }
    return contract
  }

  const serverState = (name: string): ServerState => {
    let state = servers.get(name)
    if (!state) servers.set(name, (state = { waiting: 0, building: false, warned: false }))
    return state
  }

  const endClientRound = (failed: boolean) => {
    if (clientRound) {
      clientRound.failed = failed
      clientRound.resolve()
      clientRound = undefined
    }
    if (!firstRoundDone) {
      firstRoundDone = true
      firstRound.resolve()
    }
  }

  return {
    name: '@oxc-angular/vite-ssr-manifest',
    // Vitest runs the tests in server environments: a test of the server sets
    // up its own manifests.
    apply: ({ plugins }, { command }) => command === 'build' || !hasVitestPlugin(plugins),
    // One instance for all environments (`vite build --app`), so the server
    // build sees the client's index.html.
    sharedDuringBuild: true,

    config: {
      // After the plugins that set it.
      order: 'post',
      handler({ server }) {
        hasOwnCors = server?.cors !== undefined
      },
    },

    configResolved(config) {
      resolvedConfig = config

      const workspaceRoot = config.root

      // Determine the SSR bootstrap entry (main.server.ts)
      ssrEntryPath = options.ssrEntry
        ? resolve(workspaceRoot, options.ssrEntry)
        : resolve(workspaceRoot, 'src/main.server.ts')
    },

    configureServer: {
      // After the servers of other plugins, which answer first.
      order: 'post',
      handler(server) {
        devServer = server
        globals[DEV_SERVER] = server
        // A server in middleware mode does the rendering itself.
        if (server.config.server.middlewareMode) return
        return ssrMiddleware(server, hasOwnCors)
      },
    },

    buildApp: {
      order: 'pre',
      async handler(builder) {
        appBuilder = builder
        // In watch mode `build` returns the client's watcher. A round that fails
        // in a hook this plugin does not see (another plugin's generateBundle)
        // only shows up as an ERROR event, and the server must not wait forever.
        const build = builder.build.bind(builder)
        builder.build = async (environment) => {
          const client = environment.name === 'client'
          if (client) clientBuildStarted = true
          const output = await build(environment)
          if (client && output && 'on' in output && typeof output.on === 'function') {
            output.on('event', (event) => {
              if (event.code === 'ERROR') endClientRound(true)
            })
          }
          return output
        }
      },
    },

    generateBundle: {
      // 'post': vite:build-html adds index.html to the bundle in its own generateBundle.
      order: 'post',
      async handler(_, bundle) {
        const environment = this.environment
        if (environment?.config.consumer === 'server') {
          // A build with no manifest to fill in has no renderChunk that takes the page.
          const server = servers.get(environment.name)
          if (server) server.building = false
          return
        }
        if (environment?.config.consumer !== 'client') return
        if (options.inlineCriticalCss === true && !hasServer()) {
          const css = bundleCss(bundle)
          for (const page of bundlePages(bundle)) {
            const html = pageText(sourceText(page.source))
            const added = await inlinedCss(
              html,
              css,
              pageOptions(page.fileName),
              () => projectBeasties(resolvedConfig.root),
              (message) => this.warn(message),
            )
            if (added.length) page.source = insertAll(html, added)
          }
          return
        }
        const isApp = isAppClient(environment)
        let asset = bundle['index.html'] ?? bundle[clientPageFile(environment.config)]
        if (!asset && isApp) {
          const pages = bundlePages(bundle)
          if (pages.length === 1) asset = pages[0]
          clientOtherPages = pages.length > 1 ? pages.map(({ fileName }) => fileName) : []
        }
        const css = asset?.type === 'asset' && inlineCriticalCss ? bundleCss(bundle) : []
        if (asset?.type === 'asset') {
          clientIndexHtml = asset
          clientIndexCss = css
        }
        if (!isApp) return

        clientEntryPoints = lazyEntryPoints(bundle, resolvedConfig, asset?.fileName ?? 'index.html')
        if (asset?.type === 'asset') {
          clientPage = sourceText(asset.source)
          clientPageCss = css
        }
        // A watched server that embedded another page or CSS, and is not building
        // now (a build in progress takes this page in renderChunk), must rebuild.
        const key =
          clientPage === undefined
            ? undefined
            : clientKey(clientPage, clientPageCss, clientEntryPoints)
        const rebuild =
          key !== undefined &&
          [...servers.values()].some(
            (server) =>
              server.page !== undefined &&
              !server.building &&
              server.waiting === 0 &&
              server.page !== key,
          )
        endClientRound(false)
        if (rebuild && stampPath) {
          try {
            await writeFile(stampPath, `${Date.now()}\n`)
          } catch (error) {
            this.warn(
              `could not write ${stampPath}, so the server does not rebuild: ${String(error)}`,
            )
          }
        }
      },
    },

    buildEnd(error) {
      if (resolvedConfig?.command === 'serve') {
        // The dev server closes. One that a restart made has replaced it already.
        const server = globals[DEV_SERVER] as ViteDevServer | undefined
        if (Object.values(server?.environments ?? {}).some((env) => env === this.environment)) {
          delete globals[DEV_SERVER]
        }
        return
      }
      if (!error || !this.environment) return
      if (isAppClient(this.environment)) endClientRound(true)
      // A failed server build takes no page, so a client change must rebuild it.
      const server = servers.get(this.environment.name)
      if (server) server.building = false
    },

    renderError() {
      if (!this.environment) return
      if (isAppClient(this.environment)) endClientRound(true)
      const server = servers.get(this.environment.name)
      if (server) server.building = false
    },

    closeBundle() {
      // Outside watch mode, a failed generateBundle still closes the bundle. In
      // watch mode the watcher's ERROR event ends the round.
      const environment = this.environment
      if (environment && isAppClient(environment) && !isWatch(environment, this.meta)) {
        endClientRound(true)
      }
    },

    buildStart: {
      // 'pre': open the client round before slower buildStart hooks run.
      order: 'pre',
      async handler() {
        // `environment` is only set by Vite, not by plain rolldown / tsdown. In
        // dev, load reads the page.
        if (!this.environment || resolvedConfig?.command === 'serve') return
        const config = this.environment.config
        if (config.consumer === 'client') {
          if (isAppClient(this.environment) && !clientRound) clientRound = newClientRound()
          // A watch round must not reuse the page of the previous round.
          if (isWatch(this.environment, this.meta)) {
            clientIndexHtml = undefined
            clientIndexCss = []
          }
          return
        }
        if (config.consumer !== 'server') return
        const name = this.environment.name
        fallbackWarnings.delete(name)

        if (isAppWatchServer(this.environment, this.meta)) {
          // The page comes in renderChunk. Watch a file that exists before this
          // build ends (rolldown never watches a path that was missing then),
          // so a client-only change can rebuild the server.
          const server = serverState(name)
          server.warned = false
          server.building = true
          if (!stampPath && !stampFailed) {
            try {
              stampPath = createStampFile()
            } catch (error) {
              stampFailed = true
              this.warn(
                `could not make a file in ${tmpdir()}, so client-only changes do not rebuild the server: ${String(error)}`,
              )
            }
          }
          if (stampPath) this.addWatchFile(stampPath)
          return
        }

        // `vite build --app` builds the environments in `environments` order.
        const builder = isBuilder(this.environment)
        const names = Object.keys(config.environments ?? {})
        const clientFirst = names.indexOf('client') < names.indexOf(name)
        const advice = builder && !clientFirst ? ' List `client` first in `environments`.' : ''

        const serverBuild: ServerBuild = { clientPage: false, prerenderRoutes: false }
        serverBuilds.set(name, serverBuild)

        // Like the Angular CLI, serve the built browser page, which loads the
        // hashed bundles, not the source one (@angular/build
        // src/utils/index-file/index-html-generator.ts builds index.csr.html and
        // index.server.html from the augmented page).
        if (clientIndexHtml) {
          indexHtmlContent = sourceText(clientIndexHtml.source)
          indexCss = clientIndexCss
          serverBuild.clientPage = true
          return
        }

        const fallback = await fallbackPage(
          config,
          builder,
          advice,
          clientOtherPages,
          inlineCriticalCss ? { base: resolvedConfig.base } : undefined,
        )
        indexHtmlContent = fallback.page
        indexCss = fallback.css
        // In `vite build --app` that page is stale, and the client build that
        // comes later would remove the prerendered files.
        serverBuild.clientPage = !!fallback.built && !builder
        if (fallback.warning) fallbackWarnings.set(name, fallback.warning)
      },
    },

    transform: {
      // The bundler tests the filter itself, so it does not hand each module of
      // the build over to JavaScript. The same for `resolveId` and `load`.
      filter: {
        id: { exclude: [/node_modules/, /^\0/] },
        code: [APP_ENGINE, COMMON_ENGINE, PRERENDER_MODE],
      },
      handler(code, id) {
        if (this.environment?.config.consumer !== 'server') return

        if (PRERENDER_MODE.test(code)) {
          const serverBuild = serverBuilds.get(this.environment.name)
          if (serverBuild) serverBuild.prerenderRoutes = true
        }

        // Inject manifest setup into files that use AngularNodeAppEngine or AngularAppEngine
        // These are the SSR entry points that need the manifest before constructing the engine.
        // Code that already sets the manifest is skipped: a server environment can bundle
        // the output of another one (Nitro builds the `ssr` service, then bundles it).
        if (
          !id.includes('node_modules') &&
          !id.startsWith('\0') &&
          (APP_ENGINE.test(code) || COMMON_ENGINE.test(code)) &&
          !code.includes('ɵsetAngularAppManifest') &&
          !code.includes(POLYFILLS_QUERY)
        ) {
          const map = readsSourcemap(this) ? identitySourceMap(code, id) : null
          const importOf = (query: string) =>
            `import ${JSON.stringify(`./${basename(id)}${query}`)};`
          const entry = prependImport(importOf(POLYFILLS_QUERY), code, map)
          if (!APP_ENGINE.test(code)) return entry

          // Only warn about the page when a manifest embeds it, once per build.
          const warning = fallbackWarnings.get(this.environment.name)
          if (warning) {
            fallbackWarnings.delete(this.environment.name)
            this.warn(warning)
          }

          return {
            // ESM evaluates this last dependency after the user's imports (including
            // @angular/compiler), but before the entry constructs its app engine.
            code: `${entry.code}\n${importOf(MANIFEST_QUERY)}\n`,
            map: entry.map,
          }
        }
      },
    },

    resolveId: {
      // Before Vite's resolver, which marks the modules of a `"sideEffects": false`
      // package as free of side effects. These export nothing, so they would go.
      order: 'pre',
      filter: { id: MODULE_FILTER },
      handler(source, importer) {
        if (!importer || this.environment?.config.consumer !== 'server') return
        const query = MODULE_FILTER.exec(source)?.[0]
        if (!query) return
        const entry = resolve(dirname(importer), source.slice(0, -query.length))
        return { id: normalizePath(entry) + query, moduleSideEffects: true }
      },
    },

    load: {
      filter: { id: MODULE_FILTER },
      async handler(id) {
        if (this.environment?.config.consumer !== 'server') return
        if (id.endsWith(POLYFILLS_QUERY)) {
          const entry = id.slice(0, -POLYFILLS_QUERY.length)
          const { root, ssr } = resolvedConfig
          const { name, config } = this.environment
          const platform =
            config.build.rolldownOptions.platform ??
            (name === 'ssr' && ssr?.target === 'webworker' ? 'browser' : 'node')
          const files: string[] = []
          for (const file of serverPolyfills(usesZoneJs(options.zoneless, root), platform)) {
            const resolved = await this.resolve(file, entry)
            // An `external` option may name a package that is not installed.
            if (!resolved || (resolved.external && !isInstalled(file, entry))) continue
            files.push(file)
          }
          return devServer && isRunnableDevEnvironment(devServer.environments[name])
            ? devPolyfillsCode(files)
            : files.map((file) => `import '${file}';\n`).join('')
        }
        if (!id.endsWith(MANIFEST_QUERY)) return
        const baseHref = resolvedConfig.base || '/'
        const entry = id.slice(0, -MANIFEST_QUERY.length)

        // Import main.server.ts relative to the entry, the directory of this module.
        const fileDir = dirname(id)
        let ssrEntryImport = normalizePath(relative(fileDir, ssrEntryPath)).replace(/\.ts$/, '')
        if (!ssrEntryImport.startsWith('.')) {
          ssrEntryImport = './' + ssrEntryImport
        }

        const warn = (message: string) => this.warn(message)
        if (devServer) {
          const name = clientPageFile(resolvedConfig)
          const url = `/${encodeURI(name)}`
          const file = resolve(resolvedConfig.root, name)
          this.addWatchFile(normalizePath(file))
          let page = MINIMAL_PAGE
          try {
            page = devPage(fillInEnv(await readFile(file, 'utf-8'), resolvedConfig), file, url)
          } catch {
            warn(
              `no ${name} found at ${file}; rendering into a minimal page with no app scripts.` +
                manyPages(resolvedConfig, []),
            )
          }
          // Another process or thread runs the server, so the hook of
          // devManifestCode does not reach Vite.
          if (!isRunnableDevEnvironment(devServer.environments[this.environment.name])) {
            page = await devServer.transformIndexHtml(url, page)
          }
          return (
            generateAppManifestCode({
              ssrEntryImport,
              baseHref,
              indexHtmlContent: page,
              eventDispatchContract: await eventDispatchContract(entry, warn),
            }) +
            generateAppEngineManifestCode({
              basePath: baseHref,
              allowedHosts: devAllowedHosts(devServer),
            }) +
            devManifestCode(DEV_SERVER, devServer, url)
          )
        }

        // In `vite build --app --watch`, renderChunk fills in the page and its CSS.
        let appManifest: string
        if (isAppWatchServer(this.environment, this.meta)) {
          watchEntries.set(this.environment.name, entry)
          appManifest = appManifestCode(ssrEntryImport, baseHref, {
            page: PAGE_TOKEN,
            size: PAGE_SIZE_TOKEN,
            csr: CSR_TOKEN,
            server: CONTRACT_TOKEN,
            criticalCss: { fields: CSS_FIELDS_TOKEN, assets: CSS_ASSETS_TOKEN },
            entryPoints: ENTRY_POINTS_TOKEN,
          })
        } else {
          const serverBuild = serverBuilds.get(this.environment.name)
          if (serverBuild) serverBuild.manifest = { entry, id }
          const page = indexHtmlContent || ''
          const support = await detectSupport(entry, warn)
          const csrCss = await csrCriticalCss(support, page, indexCss, pageOptions(), warn)
          if (serverBuild) serverBuild.csrCss = csrCss
          appManifest = generateAppManifestCode({
            ssrEntryImport,
            baseHref,
            indexHtmlContent: page,
            criticalCss: criticalCssCode(support, page, indexCss, resolvedConfig.base, warn),
            csrCss,
            eventDispatchContract: await eventDispatchContract(entry, warn),
            entryPoints: clientEntryPoints,
          })
        }

        const engineManifest = generateAppEngineManifestCode({
          basePath: baseHref,
        })

        return appManifest + engineManifest
      },
    },

    writeBundle: {
      async handler(output, bundle) {
        const environment = this.environment
        if (!environment) return
        const serverBuild = serverBuilds.get(environment.name)
        const isClient = isAppClient(environment)
        if ((!serverBuild?.manifest && !isClient) || isWatch(environment, this.meta)) return
        const dir = resolve(environment.config.root, output.dir ?? dirname(output.file ?? ''))
        const files = Object.keys(bundle).map((fileName) => join(dir, fileName))
        if (isClient) clientFiles.push(...files)
        if (!serverBuild?.manifest) return
        const { outputMode } = options
        // The CLI says so for each app with a server, also without such routes.
        const logPages = ({ length }: { length: number }) =>
          resolvedConfig.logger.info(
            `Prerendered ${length} static route${length === 1 ? '' : 's'}.`,
          )
        if (!outputMode && (options.prerender === false || !serverBuild.prerenderRoutes)) {
          return logPages([])
        }

        // Without `outputMode`, a server that cannot be prerendered still
        // answers: it renders its prerender routes on request.
        const giveUp = (reason: string): void => {
          if (outputMode) this.error(`cannot prerender the routes of the app: ${reason}`)
          this.warn(
            'the server renders the prerender routes of the app on request, and the build writes ' +
              `no pages for them (set \`prerender: false\` if that is intended): ${reason}`,
          )
        }
        const written = [...clientFiles, ...files]
        try {
          const clientDir = clientOutDir(environment.config)
          if (!serverBuild.clientPage || !clientDir) {
            return giveUp(
              `it found no page of a client build${clientDir ? ` in ${clientDir}` : ''}. Build the ` +
                'client first (`vite build --app`, with `client` first in `environments`), or set ' +
                '`environments.client.build.outDir`.' +
                manyPages(environment.config, clientOtherPages),
            )
          }
          if (output.format !== 'es') {
            return giveUp(`the server is built as \`${output.format}\`, not as an ES module.`)
          }
          const { entry, manifestChunk } = serverChunks(bundle, serverBuild.manifest)
          if (!manifestChunk) return

          const page = indexHtmlContent!
          let result: PrerenderResult
          try {
            result = await prerender({
              outputMode: outputMode ?? 'server',
              entry: join(dir, entry ?? manifestChunk),
              manifestChunk: join(dir, manifestChunk),
              clientDir,
              documentBase: documentBase(page),
              baseHref: resolvedConfig.base || '/',
              sourcemap: !!output.sourcemap,
              needsAllPages: () => {
                const version = installedAngularVersion(environment.config.root)
                return (
                  !version || version.major > 22 || (version.major === 22 && version.minor >= 2)
                )
              },
            })
          } catch (error) {
            if (!(error instanceof ServerLoadError)) throw error
            return giveUp(
              `Node.js cannot load ${join(dir, entry ?? manifestChunk)}. ${error.message}`,
            )
          }
          if (result.errors.length) this.error(result.errors.join('\n\n'))
          for (const route of result.missing) {
            this.warn(`there is no page for the route '${route}': the content returned was empty.`)
          }

          await addPrerendered(join(dir, manifestChunk), result)
          const { pages } = result
          logPages(pages)
          if (!pages.length && !outputMode) return
          // Like the CLI, the client's page is index.csr.html, since a prerendered
          // `/` takes the place of index.html. An app shell has its place.
          const clientPages: Pick<Page, 'file' | 'content'>[] = [...pages]
          if (!pages.some(({ file }) => file === 'index.csr.html')) {
            clientPages.push({
              file: 'index.csr.html',
              content: insertAll(pageText(page), csrInsertions(page, serverBuild.csrCss)),
            })
          }
          written.push(...clientPages.map(({ file }) => join(clientDir, file)))
          await writePages(clientDir, clientPages)
          // A static host in front of the server would serve the page that is not rendered.
          if (outputMode === 'server' && !pages.some(({ file }) => file === 'index.html')) {
            await rm(join(clientDir, 'index.html'), { force: true })
          }
        } catch (error) {
          // The CLI writes no files then. A server or a client without the prerendered pages must
          // not look like a build that can be deployed.
          await Promise.all(
            written.map((file) =>
              rm(file, { force: true, maxRetries: 5 }).catch((reason: unknown) =>
                this.warn(`could not remove ${file} of the failed build: ${String(reason)}`),
              ),
            ),
          )
          throw error
        }
      },
    },

    renderChunk: {
      // Without this, the code of every chunk of every build is handed to the
      // main thread.
      filter: { code: PAGE_TOKEN },
      async handler(code) {
        const environment = this.environment
        // Only the builds whose load emitted the placeholders.
        if (
          !environment ||
          !isAppWatchServer(environment, this.meta) ||
          !code.includes(PAGE_TOKEN)
        ) {
          return null
        }
        const server = serverState(environment.name)

        // Wait for the client round in progress, or for the first one when the
        // client watcher has started but its first round has not begun yet.
        let round: ClientRound | undefined
        server.waiting++
        try {
          if (clientRound) {
            round = clientRound
            await round.promise
          } else if (
            !firstRoundDone &&
            (clientBuildStarted || appBuilder?.environments.client?.isBuilt)
          ) {
            await firstRound.promise
          }
        } finally {
          server.waiting--
        }

        server.building = false
        let page = clientPage
        let css = clientPageCss
        let warning: string | undefined
        if (page === undefined) {
          ;({ page, warning, css } = await fallbackPage(
            environment.config,
            true,
            '',
            clientOtherPages,
            inlineCriticalCss ? { base: resolvedConfig.base } : undefined,
          ))
        } else if (round?.failed) {
          warning =
            'the client build failed, so the embedded index.html (served as index.server.html and ' +
            'index.csr.html) comes from the previous client build and may be stale.'
        }
        server.page = clientKey(page, css, clientEntryPoints)
        if (warning && !server.warned) {
          server.warned = true
          this.warn(warning)
        }

        const warn = (message: string) => this.warn(message)
        const entry = watchEntries.get(environment.name)
        const support = entry === undefined ? undefined : await detectSupport(entry, warn)
        // One line each (see CriticalCssCode), and the CSS file count may change between rounds.
        const criticalCss = criticalCssCode(support, page, css, resolvedConfig.base, warn)
        const csrCss = await csrCriticalCss(support, page, css, pageOptions(), warn)
        const csr = insertionsCode(csrInsertions(page, csrCss))
        const contract = insertionsCode(
          contractInsertions(
            page,
            entry === undefined ? undefined : await eventDispatchContract(entry, warn),
          ),
        )
        const entryPoints = entryPointsCode(clientEntryPoints)

        // One line, so the code after it keeps its line in the source map. A
        // template literal reads CRLF and CR as LF, so the text is the same as
        // the multi-line literal outside watch mode.
        const literal = '`' + pageLiteralBody(page).replace(/\r\n?|\n/g, '\\n') + '`'
        return {
          code: code
            .replaceAll(PAGE_SIZE_TOKEN, String(pageSize(page)))
            .replaceAll(CSR_TOKEN, () => csr)
            .replaceAll(CSS_FIELDS_TOKEN, () => criticalCss.fields)
            .replaceAll(CSS_ASSETS_TOKEN, () => criticalCss.assets)
            .replaceAll(CONTRACT_TOKEN, () => contract)
            .replaceAll(ENTRY_POINTS_TOKEN, () => entryPoints)
            .replaceAll(PAGE_TOKEN, () => literal),
          map: null,
        }
      },
    },
  }
}
