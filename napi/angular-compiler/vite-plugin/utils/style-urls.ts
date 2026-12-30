import { createHash } from 'node:crypto'
import { existsSync, readFileSync, statSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { SourceMap, type SourceMapPayload } from 'node:module'
import nodePath, { dirname, extname, isAbsolute, posix } from 'node:path'

import { normalizePath, preprocessCSS, type ResolvedConfig } from 'vite'

/** For a file whose contents become the URL. */
export const INLINED = Symbol('inlined')

/** For a file whose URL the module imports from Vite, see `StyleAssets`. */
export const IMPORTED = Symbol('imported')

/** Where `url()`s of component styles are looked up, and what becomes of them. */
export interface StyleAssetHost {
  /** Resolves a URL that names no file next to the stylesheet (`@/logo.png`) to a file. */
  resolve(url: string, importer: string): Promise<string | undefined>
  /** The URL of `file` in the page, or `INLINED` for a data URL. */
  urlOf(file: string): string | typeof INLINED | typeof IMPORTED
  /**
   * The URL in the page for `/logo.png` if that is a file of `publicDir`. Without the function,
   * these URLs stay as they are.
   */
  publicUrlOf?: (path: string) => string | typeof IMPORTED | undefined
  /** Called for a URL that names no file. It stays as it is. */
  warn?(message: string): void
}

/**
 * A comment, a `url()` (its text in one of three groups), a string, the start of an `image-set()`
 * (in a fourth group), or another parenthesis.
 */
const CSS_URL_REGEX =
  /\/\*[\s\S]*?\*\/|(?<![\w-]|@import\s*)url\(\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|((?:\\[\da-f]+(?![\da-f])\s?|\\[^\da-f]|[^'"()\\\s])+))\s*\)|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|(?<![\w-])((?:-webkit-)?image-set)\(|[()]/gi

/**
 * A URL that is not relative to the stylesheet: `/a.png`, `#id`, `data:…`, `//host/a.png`. One
 * letter before a colon is a drive of Windows, see `rebased`.
 */
const NOT_RELATIVE_REGEX = /^(?:[/#]|[a-z][a-z\d+.-]+:|$)/i

/** `/a.png`, which can be a file of Vite's `publicDir`, but not `//host/a.png`. */
const ROOT_RELATIVE_REGEX = /^\/(?!\/)/

/**
 * The files that the component styles of one module refer to with relative `url()`s.
 *
 * The Angular CLI bundles a component's stylesheets with esbuild, which emits such files and
 * rewrites the URLs. Vite only does that for the CSS it bundles itself, not in `preprocessCSS`. A
 * component style ends up in the page, where a URL relative to its stylesheet has no meaning. Nor
 * does the page have the files of `publicDir` at `/` when Vite has another `base`.
 *
 * In a build, the module imports each URL from Vite (`import url from './logo.png?url'`), which
 * then emits or inlines the file like any other.
 */
export class StyleAssets {
  /** One for each token: the module to import, and what follows its URL. */
  readonly #assets: { id: string; postfix: string }[] = []

  /** The start of what stands for a URL until `apply`. */
  #token = ''

  /** `source`: the text of the module. */
  constructor(
    private readonly host: StyleAssetHost,
    private readonly source: string,
  ) {}

  /**
   * `css` of the stylesheet `importer` with the `url()`s of files replaced, and the `files` whose
   * contents are in the output for it: in a data URL, or in what the module imports. A build in
   * watch mode has to watch these, like the stylesheets that a stylesheet imports. Nor does Vite
   * watch the file of an `import url from './logo.png?url'`.
   */
  async rewrite(css: string, importer: string): Promise<{ css: string; files: Set<string> }> {
    const files = new Set<string>()
    let result = ''
    let end = 0
    for (const { text, index, length } of relativeUrls(css, this.host.publicUrlOf !== undefined)) {
      const url = ROOT_RELATIVE_REGEX.test(text)
        ? this.#urlForPublic(text)
        : await this.#urlFor(text, importer, files)
      if (url === undefined) continue
      result += `${css.slice(end, index)}url("${url}")`
      end = index + length
    }
    return { css: result + css.slice(end), files }
  }

  /** `code` of the module with the URLs it needs imported. */
  apply(code: string): string {
    if (this.#assets.length === 0) return code
    let prefix = '__ngStyleAsset'
    while (code.includes(prefix)) prefix = `_${prefix}`
    // The names of the imports that the code needs, by the module they are from.
    const names = new Map<string, string>()
    // Tokens are in CSS in a JavaScript string. The minifier may have removed the quotes of a
    // `url()`, or, in an `image-set()`, the `url()` around them.
    const token = `${this.#token}(\\d+)__`
    const tokenUrl = new RegExp(
      `url\\((?:\\\\?["'])?${token}(?:\\\\?["'])?\\)|\\\\?["']${token}\\\\?["']`,
      'g',
    )
    const applied = code.replaceAll(tokenUrl, (_, inUrl?: string, inString?: string) => {
      const { id, postfix } = this.#assets[Number(inUrl ?? inString)]!
      const name = names.get(id) ?? `${prefix}${names.size}`
      names.set(id, name)
      // The rest of a CSS string, inside a JavaScript string.
      const rest = JSON.stringify(`${escapeCssString(postfix)}"`).slice(1, -1)
      // In double quotes: a data URL can have single quotes.
      const text = `\\"" + ${name} + "${rest}`
      return inUrl === undefined ? text : `url(${text})`
    })
    // Better no output than one that asks for a file of this name.
    const left = applied.indexOf(this.#token)
    if (left !== -1) {
      const near = applied.slice(Math.max(left - 40, 0), left + 40)
      throw new Error(`The URL of a file in a component style was not replaced: ${near}`)
    }
    // Imports are hoisted: at the end, they leave the source map alone.
    const imports = [...names].map(([id, name]) => `\nimport ${name} from ${JSON.stringify(id)};`)
    return applied + imports.join('')
  }

  async #urlFor(url: string, importer: string, files: Set<string>): Promise<string | undefined> {
    // Like esbuild, first a file whose name has the `?` or `#`.
    const [, path = url, postfix = ''] = isFile(nodePath.resolve(dirname(importer), url))
      ? [url, url]
      : (/^([^?#]*)(.*)$/s.exec(url) ?? [])
    const file = await this.#findFile(path, importer)
    if (file === undefined) {
      this.host.warn?.(
        `${url} referenced in ${importer} didn't resolve at build time, it will remain unchanged to be resolved at runtime`,
      )
      return undefined
    }
    // Vite has no module for a file with a `?` or `#` in its path, and does not serve it, either.
    const urlInPage = /[?#]/.test(file) ? INLINED : this.host.urlOf(file)
    if (typeof urlInPage === 'string') return encodedForCss(urlInPage + postfix)
    files.add(file)
    if (urlInPage === INLINED) {
      return (await dataUrl(file)) + (postfix.includes('#') ? encodedForCss(postfix) : '')
    }
    // Not inlined with a fragment (`sprite.svg#icon`), which a data URL cannot have in all browsers.
    // An inlined file has no use for a query either (`font.eot?v=1`).
    const hasFragment = postfix.includes('#')
    return this.#tokenFor(
      `${normalizePath(file)}?${hasFragment ? 'no-inline&' : ''}url`,
      hasFragment ? postfix : '',
    )
  }

  #urlForPublic(url: string): string | undefined {
    const [, path = url, postfix = ''] = /^([^?#]*)(.*)$/s.exec(url) ?? []
    const file = decoded(path)
    const urlInPage = this.host.publicUrlOf?.(file)
    if (urlInPage === IMPORTED) return this.#tokenFor(`${file}?url`, postfix)
    return urlInPage === undefined ? undefined : encodedForCss(urlInPage + postfix)
  }

  /** What stands for the URL that the module `id` exports, with `postfix` after it. */
  #tokenFor(id: string, postfix: string): string {
    this.#token ||= uniqueToken(this.source)
    let index = this.#assets.findIndex((asset) => asset.id === id && asset.postfix === postfix)
    if (index === -1) index = this.#assets.push({ id, postfix }) - 1
    // Without the fragment: in the CSS, preprocessors, the minifier and the compiler would see it.
    return `${this.#token}${index}__`
  }

  async #findFile(path: string, importer: string): Promise<string | undefined> {
    const nextToIt = resolveUrl(path, importer)
    if (isFile(nextToIt)) return nextToIt
    const resolved = await this.host.resolve(decoded(path), importer)
    const file = resolved && !isFile(resolved) ? resolved.replace(/[?#].*$/, '') : resolved
    return file !== undefined && isAbsolute(file) && isFile(file) ? file : undefined
  }
}

/**
 * The `url()`s of `css` that are relative to its stylesheet, with their `text` unescaped, and the
 * strings that stand for one, in an `image-set()`. Vite finds the files of those in its own CSS,
 * and Lightning CSS writes a `url()` there as a string. With `rootRelative`, also `/a.png`.
 */
export function relativeUrls(
  css: string,
  rootRelative = false,
): { text: string; index: number; length: number }[] {
  if (!/url\(|image-set\(/i.test(css)) return []
  const urls: ReturnType<typeof relativeUrls> = []
  // The functions around a match: whether each is an `image-set()`.
  const functions: boolean[] = []
  for (const match of css.matchAll(CSS_URL_REGEX)) {
    const [all, doubleQuoted, singleQuoted, unquoted, name] = match
    if (all.endsWith('(')) functions.push(name !== undefined)
    else if (all === ')') functions.pop()
    let text = doubleQuoted ?? singleQuoted ?? unquoted
    if (text === undefined && functions.at(-1) && /^["']/.test(all)) text = all.slice(1, -1)
    if (text === undefined) continue
    if (NOT_RELATIVE_REGEX.test(text) && !(rootRelative && ROOT_RELATIVE_REGEX.test(text))) continue
    urls.push({ text: unescapeCss(text), index: match.index, length: all.length })
  }
  return urls
}

/** The text that a CSS string or `url()` with the contents `text` has: `a\20 b` is `a b`. */
function unescapeCss(text: string): string {
  return text.replace(/\\(?:([\da-f]{1,6})\s?|\n|(.))/gis, (_, hex?: string, character = '') =>
    hex ? String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff)) : character,
  )
}

/** Stylesheets that a CSS `@import` can add to a stylesheet that a preprocessor compiled. */
const PLAIN_STYLE_REGEX = /\.(?:css|pcss|postcss|sss)$/
const PREPROCESSED_STYLE_REGEX = /\.(?:scss|sass|less|styl|stylus)$/

interface ClientOptions {
  css: object
  dev?: object
}

/**
 * `preprocessCSS` with other `options` than those of `config`, not with a copy of `config`:
 * Vite stops the preprocessors it started for a config when the build or server ends, but not the
 * ones for a config it does not know. A Sass compiler of `sass-embedded` is a process, which then
 * keeps Node.js running. `preprocessCSS` takes the options of the client environment, which come
 * before those of `config`, in the call itself.
 */
function preprocessCSSWith(
  options: ClientOptions,
  source: string,
  stylesheet: string,
  config: ResolvedConfig,
): ReturnType<typeof preprocessCSS> {
  const { environments } = config
  const { client } = environments
  environments.client = { ...client, ...options } as typeof client
  try {
    return preprocessCSS(source, stylesheet, config)
  } finally {
    environments.client = client
  }
}

/**
 * `css`, which `preprocessCSS` made of the `source` of `stylesheet` and its `deps`, with every
 * relative `url()` made relative to `stylesheet`.
 *
 * A `url()` is relative to the file it is in, for esbuild (the Angular CLI) and for the CSS that
 * Vite bundles itself. `preprocessCSS` does that for the files a preprocessor loads, but inlines a
 * plain CSS `@import` as it is. What it returns does not tell where a `url()` comes from, so a
 * style that may have such a `url()` is compiled once more.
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
  if (config.css?.transformer === 'lightningcss') {
    return rebaseLightningUrls(css, source, stylesheet, config)
  }

  const withSourceMap = {
    css: { ...config.css, devSourcemap: true },
    // Vite 8.4 and later read this instead.
    dev: { ...config.environments.client.dev, sourcemap: { js: true, css: true } },
  }
  const traced = await preprocessCSSWith(withSourceMap, source, stylesheet, config)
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
    const url = rebased(text, origin.originalSource, entry)
    if (url === text) continue
    result += `${css.slice(end, start)}url("${url.replace(/["\\\n]/g, '\\$&')}")`
    end = start + length
  }
  return result + css.slice(end)
}

/** The file that `url`, without a query or fragment, names next to the stylesheet `importer`. */
export function resolveUrl(url: string, importer: string, path = nodePath): string {
  return path.resolve(path.dirname(importer), decoded(url))
}

/**
 * `url` of the stylesheet `file`, relative to the stylesheet `entry` that imports it. On another
 * drive of Windows, it starts with the drive. `path`: the rules for paths.
 */
export function rebased(url: string, file: string, entry: string, path = nodePath): string {
  // Without a dot, it can also name a package or an alias.
  if (!url.startsWith('.') && !isFile(resolveUrl(url.replace(/[?#].*$/s, ''), file, path))) {
    return url
  }
  const dir = path.relative(path.dirname(entry), path.dirname(file))
  const prefix = encodeURI(dir.replaceAll(path.sep, '/')).replace(/[?#]/g, encodeURIComponent)
  const result = posix.join(prefix, url)
  return result.startsWith('.') || path.isAbsolute(dir) ? result : `./${result}`
}

/** What `rebaseLightningUrls` uses of the nodes that Lightning CSS gives to a visitor. */
interface LightningUrl {
  url: string
}
interface LightningRule {
  value?: { loc?: { source_index: number } }
}
interface LightningImage {
  type: string
  value?: { options?: { image: { type: string; value: LightningUrl } }[] }
}

/**
 * `rebaseImportedUrls` for `css.transformer: 'lightningcss'`: a visitor gets every rule with the
 * file it is in, and the `url()`s in it. Lightning CSS reads the files that a plain CSS `@import`
 * names, and only those.
 */
async function rebaseLightningUrls(
  css: string,
  source: string,
  stylesheet: string,
  config: ResolvedConfig,
): Promise<string> {
  const { visitor: own, ...options } = (config.css.lightningcss ?? {}) as { visitor?: object }
  const entry = normalizePath(stylesheet)
  let sources: string[] = []
  let file = entry
  const rebase = <T extends LightningUrl>(node: T): T =>
    file === entry || NOT_RELATIVE_REGEX.test(node.url)
      ? node
      : { ...node, url: rebased(node.url, file, entry) }
  const visitor = {
    StyleSheet(sheet: { sources: string[] }) {
      sources = sheet.sources.map(normalizePath)
    },
    Rule({ value }: LightningRule) {
      if (value?.loc) file = sources[value.loc.source_index] ?? entry
    },
    Url: rebase,
    // Its `url()`s are not visited by themselves.
    Image(image: LightningImage) {
      if (image.type !== 'image-set') return undefined
      for (const { image: option } of image.value?.options ?? []) {
        if (option.type === 'url') option.value = rebase(option.value)
      }
      return image
    },
  }
  // Two visitors of one kind of node cannot be put together here.
  if (typeof own === 'function' || Object.keys(visitor).some((kind) => own && kind in own)) {
    return css
  }
  const lightningcss = { ...options, visitor: { ...own, ...visitor } }
  const { code } = await preprocessCSSWith(
    { css: { ...config.css, lightningcss } },
    source,
    stylesheet,
    config,
  )
  return code
}

/**
 * The start of a token that a module with this `source` does not have. It has a hash of the source,
 * so that no template or stylesheet of the module has it either.
 */
function uniqueToken(source: string): string {
  const hash = createHash('sha256').update(source).digest('hex').slice(0, 8)
  let token = `__OXC_STYLE_ASSET_${hash}_`
  while (source.includes(token)) token = `_${token}`
  return token
}

/** `url` without what would end a CSS string in double quotes. */
function encodedForCss(url: string): string {
  return url.replace(/["\\\n]/g, encodeURIComponent)
}

/** `text` for a CSS string in double quotes. */
function escapeCssString(text: string): string {
  return text.replace(/["\\]/g, '\\$&').replace(/\n/g, '\\a ')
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

/** Whether `/logo.png` is a file of Vite's `publicDir`. */
export function isPublicFile(path: string, { publicDir }: { publicDir: string }): boolean {
  // `publicDir: false` is an empty string in the resolved config.
  if (!publicDir) return false
  const file = nodePath.join(publicDir, path)
  return file.startsWith(nodePath.join(publicDir, nodePath.sep)) && isFile(file)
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
async function dataUrl(file: string): Promise<string> {
  const type = MIME_TYPES[extname(file).toLowerCase()] ?? 'application/octet-stream'
  return `data:${type};base64,${(await readFile(file)).toString('base64')}`
}
