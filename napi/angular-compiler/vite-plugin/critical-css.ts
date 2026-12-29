/**
 * Critical CSS, as the Angular CLI inlines it: what @angular/ssr needs in the SSR
 * manifest to do it for each page that it renders, and the one of a page that
 * the browser renders, which the build itself inlines (see inlinedCss).
 *
 * - @angular/ssr 19.0 to 22.2.0-next.6 read `inlineCriticalCss` and load each
 *   stylesheet the page links as the server asset named by the last segment of
 *   its path (`path.split('/').pop()`). Their beasties does not rewrite relative
 *   `url()`s, so the asset text has them relative to the page (see
 *   rebaseCssUrls).
 * - 22.2.0-next.7+ read `criticalCssPlans`, each the beasties `encodePlan` of
 *   `compileSheet(css, { href })`, and `nonce`. The plans must come from the
 *   beasties that @angular/ssr depends on (see detectCriticalCss).
 */

import { realpathSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { dirname, isAbsolute, join, posix, relative, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

import { forEachStartTag } from './html-body-tag.js'
import { insertAll, type Insertions } from './utils/insertions.js'
import { findPackageJson } from './utils/package-json.js'

/** A CSS file of the client build, by its path in the client outDir. */
export interface CssFile {
  /** The path in the client outDir, with `/` separators (`assets/index-HASH.css`). */
  fileName: string
  text: string
}

/** The class that `beasties` exports. */
interface Beasties {
  new (options: object): { process(html: string): Promise<string> }
}

/** How the installed @angular/ssr inlines critical CSS. */
export type CriticalCssSupport =
  /** 22.2.0-next.7+: `criticalCssPlans` and `nonce`. */
  | {
      shape: 'plans'
      compile: (css: string, href: string) => unknown
      /** Loads the beasties of @angular/ssr. */
      beasties: () => Promise<Beasties>
      warning?: undefined
    }
  /** 19.0 to 22.2.0-next.6: CSS files as server assets and `inlineCriticalCss`. */
  | { shape: 'assets'; beasties?: () => Promise<Beasties>; warning?: string }
  /** 22.2.0-next.7+ whose beasties compiler could not be loaded. */
  | { shape: 'none'; warning: string }

/**
 * How the @angular/ssr that `fromFile` imports inlines critical CSS.
 *
 * Not by version: 22.2.0-next.7 added `criticalCssPlans` and its `beasties`
 * dependency together. The compiler is the one @angular/ssr depends on, since
 * a plan is read by its own beasties runtime. When @angular/ssr cannot be
 * resolved at build time, the CSS files are listed as for the older versions.
 */
export async function detectCriticalCss(fromFile: string): Promise<CriticalCssSupport> {
  let ssrPackage: string | undefined
  let dependencies: Record<string, unknown> | undefined
  let error: unknown = 'not found'
  try {
    const installed = findPackageJson('@angular/ssr', dirname(fromFile))
    if (installed) {
      // pnpm has the dependencies of a package next to its real path.
      ssrPackage = realpathSync(installed)
      dependencies = JSON.parse(await readFile(ssrPackage, 'utf-8')).dependencies
    }
  } catch (e) {
    error = e
    ssrPackage = undefined
  }
  if (!ssrPackage) {
    return {
      shape: 'assets',
      warning:
        `could not read @angular/ssr/package.json from ${fromFile} (${String(error)}), so the ` +
        'manifest lists the CSS files for the critical CSS of @angular/ssr before 22.2. ' +
        '@angular/ssr 22.2+ inlines no critical CSS with it.',
    }
  }
  if (!dependencies?.beasties) {
    // They have their own copy.
    const bundled = join(dirname(ssrPackage), 'third_party/beasties/index.js')
    return { shape: 'assets', beasties: () => importBeasties(bundled) }
  }

  try {
    // Its own `exports`, through a self-reference from its package.json.
    const beasties = findPackageJson('beasties', dirname(ssrPackage))
    if (!beasties) throw new Error('beasties not found')
    const compilerPath = createRequire(beasties).resolve('beasties/compiler')
    const compiler = (await import(pathToFileURL(compilerPath).href)) as {
      compileSheet?: (css: string, options: { href: string }) => unknown
      encodePlan?: (sheet: unknown) => unknown
    }
    const { compileSheet, encodePlan } = compiler
    if (typeof compileSheet !== 'function' || typeof encodePlan !== 'function') {
      throw new Error(`${compilerPath} exports no compileSheet and encodePlan`)
    }
    return {
      shape: 'plans',
      compile: (css, href) => encodePlan(compileSheet(css, { href })),
      beasties: () => loadBeasties(beasties),
    }
  } catch (error) {
    return {
      shape: 'none',
      warning:
        `could not load beasties/compiler next to ${ssrPackage} (${String(error)}), so ` +
        'rendered pages get no critical CSS.',
    }
  }
}

async function importBeasties(file: string): Promise<Beasties> {
  const { default: loaded } = (await import(pathToFileURL(file).href)) as {
    default: Beasties | { default: Beasties }
  }
  // Its CommonJS file.
  return 'default' in loaded ? loaded.default : loaded
}

/** The class of the beasties that the package with this package.json gets, or of itself. */
function loadBeasties(packageJson: string): Promise<Beasties> {
  return importBeasties(createRequire(packageJson).resolve('beasties'))
}

/** Loads the beasties of the project, for the pages of an app without a server. */
export async function projectBeasties(root: string): Promise<Beasties> {
  // Yarn's Plug'n'Play has no `node_modules`, and says itself what is missing.
  const packageJson = process.versions['pnp']
    ? join(root, 'package.json')
    : findPackageJson('beasties', root)
  if (packageJson) return loadBeasties(packageJson)
  throw new Error(
    '`inlineCriticalCss: true` needs the package `beasties` for an app without a server, and it is ' +
      `not installed in ${root}. Install it, for example with \`npm install --save-dev beasties\`, ` +
      'or remove the option.',
  )
}

/** The attribute and script with which beasties 0.5.4 and later loads a stylesheet that waits. */
const DEFERRED = 'data-beasties-media'
const DEFERRED_LINK = `<link media="print" ${DEFERRED}="`
const DEFERRED_SCRIPT =
  `document.querySelectorAll('link[${DEFERRED}]').forEach(function(l){` +
  `l.media=l.getAttribute('${DEFERRED}');l.removeAttribute('${DEFERRED}')})`

export interface PageOptions {
  /** Vite's `base`. */
  base: string
  /** The path at which the page is served (default: `index.html`). */
  page?: string
  /** Vite's `html.cspNonce`, for a page without `ngCspNonce`. */
  cspNonce?: string
}

/**
 * What to insert into a page that the browser renders, so that it has its critical CSS and does not
 * wait for its stylesheets: the result of the CLI's `inlineCriticalCss`
 * (@angular/build src/utils/index-file/inline-critical-css.ts). Empty for a page that links none of
 * the CSS files. `html` has CR and CRLF read as LF.
 *
 * beasties would write the whole page anew. A later build of the server alone needs the page as it
 * was (see withoutInlinedCss), so beasties only says which CSS is critical.
 */
export async function inlinedCss(
  html: string,
  css: readonly CssFile[],
  { base, page = 'index.html', cspNonce }: PageOptions,
  beasties: () => Promise<Beasties>,
  warn: (message: string) => void,
): Promise<Insertions> {
  const files = new Map(css.map((file) => [file.fileName, file.text]))
  const links: { start: number; end: number; media: string; css: string }[] = []
  forEachStartTag(html, ({ name, attrs, start, end }) => {
    const rel = decodeAttributeValue(attrs.get('rel') ?? '').trim()
    if (name !== 'link' || rel.toLowerCase() !== 'stylesheet' || attrs.has('data-beasties-skip')) {
      return
    }
    const media = decodeAttributeValue(attrs.get('media') ?? '').trim() || 'all'
    // The page does not wait for these, and a script of its own may load them: the CSS of a
    // disabled theme must not show, and `onload` may set `media` before the script below does.
    if (/^print$/i.test(media) || attrs.has('disabled') || attrs.has('onload')) return
    const fileName = outDirFileName(decodeAttributeValue(attrs.get('href') ?? ''), base)
    const text = fileName && files.get(fileName)
    // Neither `<LINK` nor one that would end its `<noscript>`.
    const tag = html.slice(start, end)
    if (!text || !tag.startsWith('<link') || /<\/noscript/i.test(tag)) return
    const scoped = cssForLinkMedia(
      text,
      media.toLowerCase() === 'all' ? undefined : [media],
      /^[^{}<;]+$/,
    )
    // Its link stays as it is.
    if (scoped.reason !== undefined) return
    const rebased = rebaseCssUrls(scoped.css, posix.relative(posix.dirname(page), fileName))
    // Nothing that looks like a tag of its element: `\/` and `\s` are `/` and `s` in CSS.
    links.push({ start, end, media, css: rebased.replace(/<(?=\/?style)/gi, '<\\') })
  })
  if (!links.length) return []

  // Each stylesheet as an element, which beasties reduces to the rules that match the page.
  const marker = (index: number) => `<!--oxc-critical-css-${index}-->`
  const marked = insertAll(
    html,
    links.map(({ start, css }, i) => [start, `${marker(i)}<style>${css}</style>`]),
  )
  const Beasties = await beasties()
  const reduced = await new Beasties({
    external: false,
    mergeStylesheets: false,
    inlineFonts: true,
    logLevel: 'warn',
    logger: { warn, error: warn, info() {}, debug() {}, trace() {} },
  }).process(marked)

  const nonce = findNonce(html) ?? cspNonce
  const attribute = nonce ? ` nonce="${escapeAttribute(nonce)}"` : ''
  const added = links.flatMap(({ start, end, media }, i): [number, string][] => {
    const from = reduced.indexOf(marker(i)) + marker(i).length
    const critical = reduced.startsWith('<style>', from)
      ? reduced.slice(from + '<style>'.length, reduced.indexOf('</style', from))
      : ''
    return [
      [start, `<style${attribute}>${critical}</style>`],
      // A parser takes the first one of two `media`.
      [start + '<link'.length, `${DEFERRED_LINK.slice(5)}${escapeAttribute(media)}"`],
      [end, `<noscript>${html.slice(start, end)}</noscript>`],
    ]
  })
  const bodyEnd = [...html.matchAll(/<\/body/gi)].at(-1)?.index ?? html.length
  added.push([
    Math.max(bodyEnd, links.at(-1)!.end),
    `<script${attribute}>${DEFERRED_SCRIPT}</script>`,
  ])
  return added
}

/** The page before `inlinedCss`, or `html` if it has none of that or something changed it since. */
export function withoutInlinedCss(html: string): string {
  let result = ''
  let end = 0
  for (let at = html.indexOf(DEFERRED_LINK); at !== -1; at = html.indexOf(DEFERRED_LINK, end)) {
    const style = html.lastIndexOf('<style', at)
    const link = html.indexOf('<noscript>', at)
    const linkEnd = html.indexOf('</noscript>', link)
    if (style < end || link === -1 || linkEnd === -1) return html
    result += html.slice(end, style) + html.slice(link + '<noscript>'.length, linkEnd)
    end = linkEnd + '</noscript>'.length
  }
  result += html.slice(end)
  const script = result.lastIndexOf(DEFERRED_SCRIPT)
  if (!end || script === -1) return html
  return (
    result.slice(0, result.lastIndexOf('<script', script)) +
    result.slice(script + DEFERRED_SCRIPT.length + '</script>'.length)
  )
}

// A `url()` at its start, as beasties src/urls.ts reads it, except that a
// quoted URL may have spaces around it (`url( 'x.png' )`), as CSS allows:
// beasties reads that as the bare URL `'x.png'`.
const URL_RE_Y = /url\(\s*(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)")\s*\)|url\(([^()]*)\)/iy
const ABSOLUTE_URL_RE = /^(?:[a-z][\w+.-]*:|\/\/|\/|#)/i
// What may come before `url(` for it to be the function, not the end of a name.
const NAME_CHAR_RE = /[\w\-\u0080-￿\\]/

/**
 * The CSS with each relative `url()` made relative to the page instead of the
 * file, as beasties' compiler does with `href` (its `rewriteCssUrls`): with
 * Vite's `base: './'` a font in `assets/index.css` is `url(./font.woff2)`,
 * which inlined into the page must read `url(assets/font.woff2)`. URLs with a
 * scheme, `//`, `/` or `#` stay. Unlike beasties, a `url(` in a comment, in a
 * string (`content: "url(x)"`) or at the end of a longer name is left as is.
 */
export function rebaseCssUrls(css: string, fileName: string): string {
  const dir = posix.dirname(fileName)
  if (dir === '.' || dir === '') return css
  let out = ''
  let copied = 0
  let i = 0
  while (i < css.length) {
    const char = css[i]
    if (char === '/' && css[i + 1] === '*') {
      const end = css.indexOf('*/', i + 2)
      i = end === -1 ? css.length : end + 2
    } else if (char === '"' || char === "'") {
      i = stringEnd(css, i)
    } else if (char === '\\') {
      i += 2
    } else if ((char === 'u' || char === 'U') && !NAME_CHAR_RE.test(css[i - 1] ?? ' ')) {
      URL_RE_Y.lastIndex = i
      const match = URL_RE_Y.exec(css)
      if (!match) {
        i++
        continue
      }
      const [, singleQuoted, doubleQuoted, bare] = match
      const quote = singleQuoted !== undefined ? "'" : doubleQuoted !== undefined ? '"' : ''
      const url = singleQuoted ?? doubleQuoted ?? bare?.trim() ?? ''
      if (url && !ABSOLUTE_URL_RE.test(url)) {
        out += css.slice(copied, i) + `url(${quote}${posix.join(dir, url)}${quote})`
        copied = URL_RE_Y.lastIndex
      }
      i = URL_RE_Y.lastIndex
    } else {
      i++
    }
  }
  return out + css.slice(copied)
}

/** Where the CSS string starting at `start` ends: after its closing quote, or at a newline. */
function stringEnd(css: string, start: number): number {
  const quote = css[start]
  let i = start + 1
  while (i < css.length) {
    const char = css[i]
    if (char === '\\') i += 2
    else if (char === quote) return i + 1
    else if (char === '\n') return i
    else i++
  }
  return i
}

/** The pattern of the Angular CLI's findNonce (@angular/build src/utils/index-file/nonce.ts). */
const NONCE_ATTR_PATTERN = /ngCspNonce/i

/**
 * The page's CSP nonce, as the Angular CLI's findNonce finds it for the
 * manifest: in the first start tag whose first attribute named like
 * `ngCspNonce` (any case) has a value. `html` has CR and CRLF read as LF.
 */
export function findNonce(html: string): string | undefined {
  if (!NONCE_ATTR_PATTERN.test(html)) return undefined
  let nonce: string | undefined
  forEachStartTag(html, (tag) => {
    for (const [name, value] of tag.attrs) {
      if (!NONCE_ATTR_PATTERN.test(name)) continue
      const decoded = decodeAttributeValue(value)
      if (!decoded) return false
      nonce = decoded
      return true
    }
    return false
  })
  return nonce
}

/** A `<link rel="stylesheet">` of a page. */
export interface StylesheetLink {
  /** Its `href`, with character references decoded. */
  href: string
  /** Its `media` as written, which is what @angular/ssr reads. */
  media?: string
}

/**
 * The `<link rel="stylesheet">`s of the page that have an `href`, in order.
 * `html` has CR and CRLF read as LF.
 */
export function stylesheetLinks(html: string): StylesheetLink[] {
  const links: StylesheetLink[] = []
  forEachStartTag(html, (tag) => {
    if (tag.name !== 'link') return
    const rel = tag.attrs.get('rel')
    const href = tag.attrs.get('href')
    if (rel === undefined || !href) return
    const rels = decodeAttributeValue(rel)
      .toLowerCase()
      .split(/[\t\n\f\r ]+/)
    if (rels.includes('stylesheet')) {
      links.push({ href: decodeAttributeValue(href), media: tag.attrs.get('media') })
    }
  })
  return links
}

/**
 * The media of each CSS file that the page links, by its path in the client
 * outDir: undefined when a link applies it to all media (no `media`, empty or
 * `all`), else the `media` of each link as written. Files the page does not
 * link are not in it.
 */
export function linkedCssMedia(html: string, base: string): Map<string, string[] | undefined> {
  const media = new Map<string, string[] | undefined>()
  for (const link of stylesheetLinks(html)) {
    const fileName = outDirFileName(link.href, base)
    if (fileName === undefined) continue
    const all =
      link.media === undefined || /^\s*(?:all\s*)?$/i.test(decodeAttributeValue(link.media))
    const known = media.get(fileName)
    if (all) media.set(fileName, undefined)
    else if (!media.has(fileName)) media.set(fileName, [link.media!])
    else if (known && !known.includes(link.media!)) known.push(link.media!)
  }
  return media
}

/**
 * The media that @angular/ssr 22.2+ keeps on a stylesheet link it defers: its
 * beasties runtime loads one whose `media` fails this as `media="all"`
 * (`isSafeMediaValue` of beasties 0.5.4 and 0.5.5).
 */
export const PLANS_KEEP_MEDIA = /^[\w\s\-(),:.]+$/

const OLD_MEDIA_TYPE = '(?:all|print|screen|speech)'
const OLD_MEDIA_FEATURE =
  '(?:(?:min-|max-)?(?:width|aspect-ratio|color|color-index|grid|height|monochrome|orientation|resolution|scan))'
const OLD_MEDIA_EXPR = `\\(\\s*${OLD_MEDIA_FEATURE}\\s*(?::\\s*[\\w.\\-]+(?:\\s*/\\s*[\\w.\\-]+)?\\s*)?\\)`
const OLD_MEDIA_QUERY =
  `\\s*(?:(?:not\\s+)?${OLD_MEDIA_TYPE}(?:\\s+and\\s+${OLD_MEDIA_EXPR})*` +
  `|${OLD_MEDIA_EXPR}(?:\\s+and\\s+${OLD_MEDIA_EXPR})*)\\s*`

/**
 * Media that @angular/ssr 19.0 to 22.2.0-next.6 keep on a stylesheet link
 * they defer: their beasties loads one whose `media` fails its
 * `validateMediaQuery` (media types `all`, `print`, `screen`, `speech`, the
 * keywords `and`, `not`, and the features `width`, `height`, `aspect-ratio`,
 * `color`, `color-index`, `grid`, `monochrome`, `orientation`, `resolution`,
 * `scan` and their `min-`/`max-`) as `media="all"`. A part of what it
 * accepts: `only`, ranges (`width >= 600px`) and other features fail both.
 */
export const ASSETS_KEEP_MEDIA = new RegExp(`^${OLD_MEDIA_QUERY}(?:,${OLD_MEDIA_QUERY})*$`)

/**
 * The CSS of a file to inline for the media of its links (see
 * linkedCssMedia): as is for all media, else inside `@media <the links'
 * media>`, so that a stylesheet linked with `media="print"` never adds rules
 * on screen. @angular/ssr inlines the CSS of a sheet in one `<style>`
 * without the link's `media`. `reason` says why the file cannot be inlined:
 * a link whose `media` the runtime does not keep (`keeps`) loads as
 * `media="all"` once deferred, and CSS whose blocks, strings or comments do
 * not close would end the `@media` early or take the CSS after it.
 */
export function cssForLinkMedia(
  css: string,
  media: readonly string[] | undefined,
  keeps: RegExp,
): { css: string; reason?: undefined } | { reason: string } {
  if (media === undefined) return { css }
  const dropped = media.find((value) => !keeps.test(value))
  if (dropped !== undefined) {
    return {
      reason: `the page links it with media="${dropped}", which @angular/ssr would load as "all" once it defers the link`,
    }
  }
  const text = css.replace(/^\uFEFF/, '')
  if (!closesAll(text)) {
    return {
      reason: `the page links it with media="${media.join(', ')}", and its blocks, strings or comments do not close, so it cannot be put in @media`,
    }
  }
  return { css: `@media ${media.join(', ')}{${text}}` }
}

/** Whether every block, string and comment of the CSS closes, in order. */
function closesAll(css: string): boolean {
  const open: string[] = []
  for (let i = 0; i < css.length; i++) {
    const c = css[i]
    if (c === '\\') {
      i++
    } else if (c === '/' && css[i + 1] === '*') {
      i = css.indexOf('*/', i + 2)
      if (i === -1) return false
      i++
    } else if (c === '"' || c === "'") {
      for (i++; css[i] !== c; i++) {
        if (i >= css.length || /[\n\r\f]/.test(css[i])) return false
        if (css[i] === '\\') i++
      }
    } else if (c === '{' || c === '(' || c === '[') {
      open.push(c === '{' ? '}' : c === '(' ? ')' : ']')
    } else if (c === '}' || c === ')' || c === ']') {
      if (open.pop() !== c) return false
    }
  }
  return open.length === 0
}

/**
 * The CSS files that the built page links, read from the client outDir. Only
 * linked ones: the outDir can hold CSS of earlier builds (`emptyOutDir: false`).
 * Links outside the outDir (another origin, another base) are skipped.
 */
export async function linkedCssFiles(
  html: string,
  outDir: string,
  base: string,
): Promise<CssFile[]> {
  const files: CssFile[] = []
  const seen = new Set<string>()
  for (const { href } of stylesheetLinks(html)) {
    const fileName = outDirFileName(href, base)
    if (fileName === undefined || seen.has(fileName)) continue
    const path = resolve(outDir, fileName)
    const inside = relative(outDir, path)
    if (!inside || inside.startsWith('..') || isAbsolute(inside)) continue
    seen.add(fileName)
    try {
      files.push({ fileName, text: await readFile(path, 'utf-8') })
    } catch {
      // Not in the outDir.
    }
  }
  return files
}

/**
 * The path in the client outDir of a link of its index.html: under Vite's
 * `base` (`/`, `/app/`, a URL), or relative to index.html (`base: './'`).
 */
function outDirFileName(href: string, base: string): string | undefined {
  let path = href.split(/[?#]/, 1)[0]
  if (/^(?:[a-z][\w+.-]*:|\/\/|\/)/i.test(path)) {
    if (!base.startsWith('/') && !/^(?:[a-z][\w+.-]*:|\/\/)/i.test(base)) return undefined
    if (!path.startsWith(base)) return undefined
    path = path.slice(base.length)
  }
  // The page is shown at the root, where no `..` leads out: with `base: './'`, that of
  // `src/index.html` links `../assets/index.css`.
  path = posix.normalize(`/${path}`).slice(1)
  try {
    return decodeURIComponent(path)
  } catch {
    return path
  }
}

/** An attribute value as parse5 writes it between double quotes. */
export function escapeAttribute(value: string): string {
  return value.replaceAll('&', '&amp;').replaceAll('\u00a0', '&nbsp;').replaceAll('"', '&quot;')
}

/**
 * An attribute value with the character references that a nonce or a Vite
 * file URL can hold decoded: numeric ones and `&amp;`, `&lt;`, `&gt;`,
 * `&quot;`, `&apos;`. Other named references stay as written; a CSP nonce is
 * base64 and holds none.
 */
export function decodeAttributeValue(value: string): string {
  if (!value.includes('&')) return value
  return value.replace(
    /&(?:#[xX]([0-9a-fA-F]+);?|#([0-9]+);?|(amp|lt|gt|quot|apos);)/g,
    (_, hex?: string, decimal?: string, name?: string) => {
      if (name !== undefined) return NAMED_REFERENCES[name]
      const code = hex === undefined ? Number(decimal) : Number.parseInt(hex, 16)
      return code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff)
        ? String.fromCodePoint(code)
        : '�'
    },
  )
}

const NAMED_REFERENCES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
}
