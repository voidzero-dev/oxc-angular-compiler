import { existsSync, statSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { dirname, extname, isAbsolute, join, posix } from 'node:path'

import { normalizePath } from 'vite'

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
    if (!/url\(/i.test(css)) return css
    let result = ''
    let end = 0
    for (const match of css.matchAll(CSS_URL_REGEX)) {
      const text = match[1] ?? match[2] ?? match[3]
      if (text === undefined || NOT_RELATIVE_REGEX.test(text)) continue
      const url = await this.#urlFor(text.replace(/\\(\W)/g, '$1'), importer)
      if (url === undefined) continue
      result += `${css.slice(end, match.index)}url("${url}")`
      end = match.index + match[0].length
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
    let decoded = path
    try {
      decoded = decodeURI(path)
    } catch {
      // Not encoded, as `100%.png`.
    }
    const nextToIt = join(dirname(importer), decoded)
    if (isFile(nextToIt)) return nextToIt
    const resolved = await this.host.resolve(decoded, importer)
    const file = resolved?.replace(/[?#].*$/, '')
    return file !== undefined && isAbsolute(file) && isFile(file) ? file : undefined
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
