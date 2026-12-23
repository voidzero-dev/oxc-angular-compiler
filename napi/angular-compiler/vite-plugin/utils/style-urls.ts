import { existsSync, readFileSync, statSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { SourceMap, type SourceMapPayload } from 'node:module'
import { dirname, extname, isAbsolute, join, posix, relative } from 'node:path'

import { normalizePath, preprocessCSS, type ResolvedConfig } from 'vite'

/** Where `url()`s of component styles are looked up, and what becomes of them. */
export interface StyleAssetHost {
  /** Resolves a URL that names no file next to the stylesheet (`@/logo.png`) to a file. */
  resolve(url: string, importer: string): Promise<string | undefined>
  /** The text for the URL of `file`. Without it, the module imports the URL, see `apply`. */
  urlOf?(file: string): string | Promise<string>
  /** Called for a URL that names no file. It stays as it is. */
  warn?(message: string): void
}

/** A comment, a `url()` (its text in one of three groups), or a string. */
const CSS_URL_REGEX =
  /\/\*[\s\S]*?\*\/|(?<![\w-]|@import\s*)url\(\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|((?:\\.|[^'"()\\\s])+))\s*\)|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/gi

/** A URL that is not relative to the stylesheet: `/a.png`, `#id`, `data:…`, `//host/a.png`. */
const NOT_RELATIVE_REGEX = /^(?:[/#]|[a-z][a-z\d+.-]*:|$)/i

const TOKEN = '__OXC_STYLE_ASSET_'

/**
 * A `url()` with a token in a JavaScript string. The minifier may have removed its quotes, or, in
 * an `image-set()`, the `url()` around them.
 */
const TOKEN_URL_REGEX =
  /url\((?:\\?["'])?__OXC_STYLE_ASSET_(\d+)__([^"'()\\]*)(?:\\?["'])?\)|\\?["']__OXC_STYLE_ASSET_(\d+)__([^"'()\\]*)\\?["']/g

/**
 * The files that the component styles of one module refer to with relative `url()`s.
 *
 * The Angular CLI bundles a component's stylesheets with esbuild, which emits such files and
 * rewrites the URLs. Vite only does that for the CSS it bundles itself, not in `preprocessCSS`. A
 * component style ends up in the page, where a URL relative to its stylesheet has no meaning.
 *
 * In a build, the module imports each URL from Vite (`import url from './logo.png?url'`), which
 * then emits or inlines the file like any other.
 */
export class StyleAssets {
  readonly #files: string[] = []

  constructor(private readonly host: StyleAssetHost) {}

  /** `css` of the stylesheet `importer` with its relative `url()`s replaced. */
  async rewrite(css: string, importer: string): Promise<string> {
    let result = ''
    let end = 0
    for (const { text, index, length } of relativeUrls(css)) {
      const url = await this.#urlFor(text, importer)
      if (url === undefined) continue
      result += `${css.slice(end, index)}url("${url}")`
      end = index + length
    }
    return result + css.slice(end)
  }

  /** `code` of the module with the URLs it needs imported. */
  apply(code: string): string {
    if (this.#files.length === 0) return code
    const name = (index: string | number) => `__ngStyleAsset${index}`
    const used = new Set<number>()
    const applied = code.replaceAll(
      TOKEN_URL_REGEX,
      (_, inUrl?: string, urlPostfix?: string, inString?: string, stringPostfix?: string) => {
        const index = (inUrl ?? inString)!
        used.add(Number(index))
        // A data URL can have single quotes.
        const text = `\\"" + ${name(index)} + "${urlPostfix ?? stringPostfix}\\"`
        return inUrl === undefined ? text : `url(${text})`
      },
    )
    // Better no output than one that asks for a file of this name.
    const left = applied.indexOf(TOKEN)
    if (left !== -1) {
      const near = applied.slice(Math.max(left - 40, 0), left + 40)
      throw new Error(`The URL of a file in a component style was not replaced: ${near}`)
    }
    // Imports are hoisted: at the end, they leave the source map alone.
    const imports = [...used].map(
      (index) => `\nimport ${name(index)} from ${JSON.stringify(this.#files[index])};`,
    )
    return applied + imports.join('')
  }

  async #urlFor(url: string, importer: string): Promise<string | undefined> {
    const [, path = url, postfix = ''] = /^([^?#]*)(.*)$/s.exec(url) ?? []
    const file = await this.#findFile(path, importer)
    if (file === undefined) {
      this.host.warn?.(
        `${url} referenced in ${importer} didn't resolve at build time, it will remain unchanged to be resolved at runtime`,
      )
      return undefined
    }
    if (this.host.urlOf) {
      const text = await this.host.urlOf(file)
      return (text.startsWith('data:') && !postfix.includes('#') ? text : text + postfix).replace(
        /["\\\n]/g,
        encodeURIComponent,
      )
    }
    // Not inlined with a fragment (`sprite.svg#icon`), which a data URL cannot have in all browsers.
    const id = `${normalizePath(file)}?${postfix.includes('#') ? 'no-inline&' : ''}url`
    let index = this.#files.indexOf(id)
    if (index === -1) index = this.#files.push(id) - 1
    // An inlined file has no use for a query either (`font.eot?v=1`).
    return `${TOKEN}${index}__${postfix.includes('#') ? encodeURI(postfix) : ''}`
  }

  async #findFile(path: string, importer: string): Promise<string | undefined> {
    const name = decoded(path)
    const nextToIt = join(dirname(importer), name)
    if (isFile(nextToIt)) return nextToIt
    const resolved = await this.host.resolve(name, importer)
    const file = resolved?.replace(/[?#].*$/, '')
    return file !== undefined && isAbsolute(file) && isFile(file) ? file : undefined
  }
}

/** The `url()`s of `css` that are relative to its stylesheet, with their `text` unescaped. */
function relativeUrls(css: string): { text: string; index: number; length: number }[] {
  if (!/url\(/i.test(css)) return []
  return [...css.matchAll(CSS_URL_REGEX)].flatMap((match) => {
    const text = match[1] ?? match[2] ?? match[3]
    if (text === undefined || NOT_RELATIVE_REGEX.test(text)) return []
    return { text: text.replace(/\\(\W)/g, '$1'), index: match.index, length: match[0].length }
  })
}

/** Stylesheets that a CSS `@import` can add to a stylesheet that a preprocessor compiled. */
const PLAIN_STYLE_REGEX = /\.(?:css|pcss|postcss|sss)$/
const PREPROCESSED_STYLE_REGEX = /\.(?:scss|sass|less|styl|stylus)$/

const tracingConfigs = new WeakMap<ResolvedConfig, ResolvedConfig>()

/** `config` with source maps of styles. One for each, as Vite caches what it finds for a config. */
function tracingConfig(config: ResolvedConfig): ResolvedConfig {
  let tracing = tracingConfigs.get(config)
  if (!tracing) {
    tracing = {
      ...config,
      css: {
        ...config.css,
        devSourcemap: true,
        // Lightning CSS mixes up the files in the source map of a bundle.
        ...(config.css?.transformer === 'lightningcss' && {
          transformer: 'postcss',
          postcss: { plugins: [] },
        }),
      },
    }
    tracingConfigs.set(config, tracing)
  }
  return tracing
}

/**
 * `css`, which `preprocessCSS` made of the `source` of `stylesheet` and its `deps`, with every
 * relative `url()` made relative to `stylesheet`.
 *
 * A `url()` is relative to the file it is in, for esbuild (the Angular CLI) and for the CSS that
 * Vite bundles itself. `preprocessCSS` does that for the files a preprocessor loads, but inlines a
 * plain CSS `@import` as it is. Where a `url()` comes from is only in the source map, so a style
 * that may have such a `url()` is compiled once more, with one.
 */
export async function rebaseImportedUrls(
  css: string,
  source: string,
  stylesheet: string,
  deps: Iterable<string>,
  config: ResolvedConfig,
): Promise<string> {
  const isPreprocessed = PREPROCESSED_STYLE_REGEX.test(stylesheet)
  const mayBeImported = (file: string) =>
    PLAIN_STYLE_REGEX.test(file) || (!isPreprocessed && PREPROCESSED_STYLE_REGEX.test(file))
  if (![...deps].some(mayBeImported)) return css
  const urls = relativeUrls(css)
  if (urls.length === 0) return css

  const traced = await preprocessCSS(source, stylesheet, tracingConfig(config))
  const map = traced.map as SourceMapPayload | undefined
  const tracedUrls = relativeUrls(traced.code)
  if (
    !map?.mappings ||
    tracedUrls.length !== urls.length ||
    tracedUrls.some(({ text }, index) => text !== urls[index]!.text)
  ) {
    return css
  }

  const entry = normalizePath(stylesheet)
  // Of a preprocessed stylesheet, only the files the preprocessor did not load: it has them with
  // the `url()`s that Vite changed already.
  const isImported = (file: string) =>
    file !== entry &&
    mayBeImported(file) &&
    (!isPreprocessed || map.sourcesContent[map.sources.indexOf(file)] === readText(file))

  const sourceMap = new SourceMap(map)
  const lineStarts = [0]
  for (const { index } of traced.code.matchAll(/\n/g)) lineStarts.push(index + 1)
  let result = ''
  let end = 0
  let line = 0
  for (const [index, { text, index: start, length }] of urls.entries()) {
    const position = tracedUrls[index]!.index
    while (line + 1 < lineStarts.length && lineStarts[line + 1]! <= position) line++
    const origin = sourceMap.findEntry(line, position - lineStarts[line]!)
    if (!('originalSource' in origin) || !isImported(origin.originalSource)) continue
    const dir = dirname(origin.originalSource)
    // Without a dot, it can also name a package or an alias.
    if (!text.startsWith('.') && !isFile(join(dir, decoded(text.replace(/[?#].*$/s, ''))))) continue
    const prefix = encodeURI(normalizePath(relative(dirname(entry), dir)))
    const path = posix.join(prefix.replace(/[?#]/g, encodeURIComponent), text)
    const url = path.startsWith('.') ? path : `./${path}`
    result += `${css.slice(end, start)}url("${url.replace(/["\\\n]/g, '\\$&')}")`
    end = start + length
  }
  return result + css.slice(end)
}

function readText(file: string): string | undefined {
  try {
    return readFileSync(file, 'utf-8')
  } catch {
    return undefined
  }
}

function decoded(url: string): string {
  try {
    return decodeURI(url)
  } catch {
    // Not encoded, as `100%.png`.
    return url
  }
}

function isFile(path: string): boolean {
  return existsSync(path) && statSync(path).isFile()
}

/** The URL Vite's dev server serves `file` at. */
export function devUrl(file: string, config: { root: string; base: string; origin?: string }) {
  const root = normalizePath(config.root)
  const path = normalizePath(file)
  const inRoot = path.startsWith(root.endsWith('/') ? root : `${root}/`)
  const served = inRoot ? posix.relative(root, path) : posix.join('@fs', path)
  return encodeURI(`${config.origin ?? ''}${config.base}${served}`)
}

const MIME_TYPES: Record<string, string> = {
  '.avif': 'image/avif',
  '.bmp': 'image/bmp',
  '.cur': 'image/x-icon',
  '.eot': 'application/vnd.ms-fontobject',
  '.gif': 'image/gif',
  '.ico': 'image/x-icon',
  '.jpeg': 'image/jpeg',
  '.jpg': 'image/jpeg',
  '.otf': 'font/otf',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.ttf': 'font/ttf',
  '.webp': 'image/webp',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
}

/** `file` as a data URL. */
export async function dataUrl(file: string): Promise<string> {
  const type = MIME_TYPES[extname(file).toLowerCase()] ?? 'application/octet-stream'
  return `data:${type};base64,${(await readFile(file)).toString('base64')}`
}
