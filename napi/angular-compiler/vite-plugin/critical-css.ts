/**
 * Critical CSS for the SSR manifest: what @angular/ssr needs to inline the CSS
 * that a rendered page uses, as the Angular CLI gives it.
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

import { existsSync, realpathSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { basename, dirname, isAbsolute, join, posix, relative, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

import { forEachStartTag } from './html-body-tag.js'

/** A CSS file of the client build, by its path in the client outDir. */
export interface CssFile {
  /** The path in the client outDir, with `/` separators (`assets/index-HASH.css`). */
  fileName: string
  text: string
}

/** How the installed @angular/ssr inlines critical CSS. */
export type CriticalCssSupport =
  /** 22.2.0-next.7+: `criticalCssPlans` and `nonce`. */
  | {
      shape: 'plans'
      compile: (css: string, href: string) => unknown
      warning?: undefined
    }
  /** 19.0 to 22.2.0-next.6: CSS files as server assets and `inlineCriticalCss`. */
  | { shape: 'assets'; warning?: string }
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
    ssrPackage = findPackageJson('@angular/ssr', dirname(fromFile))
    if (ssrPackage) dependencies = JSON.parse(await readFile(ssrPackage, 'utf-8')).dependencies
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
  if (!dependencies?.beasties) return { shape: 'assets' }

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

/**
 * The real path of `<name>/package.json` in the nearest `node_modules` from
 * `fromDir` up, as ESM resolves a bare import: unlike `require.resolve`, not
 * from NODE_PATH (which pnpm sets for its scripts), where @angular/ssr's own
 * `import 'beasties/runtime'` does not look.
 */
export function findPackageJson(name: string, fromDir: string): string | undefined {
  for (let dir = fromDir; ; dir = dirname(dir)) {
    if (basename(dir) !== 'node_modules') {
      const path = join(dir, 'node_modules', name, 'package.json')
      if (existsSync(path)) return realpathSync(path)
    }
    if (dirname(dir) === dir) return undefined
  }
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
  path = posix.normalize(path)
  if (path.startsWith('../') || path === '..' || path.startsWith('/')) return undefined
  try {
    return decodeURIComponent(path)
  } catch {
    return path
  }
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
