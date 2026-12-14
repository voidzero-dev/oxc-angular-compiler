import { existsSync, readFileSync, statSync } from 'node:fs'
import { dirname, isAbsolute, join, resolve } from 'node:path'

/** A tsconfig's `angularCompilerOptions`, as written (no validation). */
export type AngularCompilerOptions = Record<string, unknown>

/**
 * The `angularCompilerOptions` of a tsconfig, merged across its `extends`
 * chain the way ngtsc's `readConfiguration` merges them
 * (`compiler-cli/src/perform_compile.ts`): the bases first, left to right
 * for an `extends` array, each one's options over the earlier ones', then
 * the config's own options over all of them. Each object is merged
 * shallowly, key by key.
 *
 * A base that cannot be found or read is skipped, as ngtsc skips it.
 * Returns `undefined` when `tsconfigPath` itself cannot be read or parsed
 * (ngtsc fails the build there). A directory stands for its
 * `tsconfig.json`, as for `ngc -p`.
 */
export function readAngularCompilerOptions(
  tsconfigPath: string,
): AngularCompilerOptions | undefined {
  let file = resolve(tsconfigPath)
  try {
    if (statSync(file).isDirectory()) file = join(file, 'tsconfig.json')
  } catch {
    return undefined
  }
  return readOptions(file, new Set())
}

function readOptions(file: string, chain: Set<string>): AngularCompilerOptions | undefined {
  // A config that extends itself: TypeScript reports the cycle.
  if (chain.has(file)) return undefined
  const config = readJsonc(file)
  if (!isObject(config)) return undefined

  // ngtsc also reads them from `bazelOptions` (Google's layout).
  const own =
    (isObject(config.angularCompilerOptions) && config.angularCompilerOptions) ||
    (isObject(config.bazelOptions) &&
      isObject(config.bazelOptions.angularCompilerOptions) &&
      config.bazelOptions.angularCompilerOptions) ||
    {}

  const extendsValues =
    typeof config.extends === 'string'
      ? [config.extends]
      : Array.isArray(config.extends)
        ? config.extends.filter((value): value is string => typeof value === 'string')
        : []
  if (extendsValues.length === 0) return { ...own }

  const nextChain = new Set(chain).add(file)
  let inherited: AngularCompilerOptions = {}
  for (const value of extendsValues) {
    const base = extendedConfigPath(file, value)
    if (base === null) continue
    const options = readOptions(base, nextChain)
    if (options) inherited = { ...inherited, ...options }
  }
  return { ...inherited, ...own }
}

/**
 * Where `extends: value` in `configFile` points, as ngtsc's
 * `getExtendedConfigPath` finds it: `value`, then `value.json`, from the
 * config's directory when relative or absolute, else in a `node_modules`
 * directory at or above it (`@scope/pkg/tsconfig.json`, `@scope/pkg/base`
 * for `base.json`).
 *
 * ngtsc resolves a package path with TypeScript's Node10 resolver, which
 * does not read the package's `exports`, and (unlike `tsc`) not its
 * package.json `tsconfig` field either: a bare package name only finds a
 * config that the package's `types`/`typings`/`main` names.
 */
function extendedConfigPath(configFile: string, value: string): string | null {
  for (const candidate of [value, `${value}.json`]) {
    if (candidate.startsWith('.') || isAbsolute(candidate)) {
      const path = resolve(dirname(configFile), candidate)
      if (existsSync(path)) return path
      continue
    }
    for (let dir = dirname(configFile); ; dir = dirname(dir)) {
      const path = packageConfigPath(join(dir, 'node_modules', candidate))
      if (path !== null) return path
      if (dirname(dir) === dir) break
    }
  }
  return null
}

/** The JSON file that the module path `path` (in `node_modules`) resolves to. */
function packageConfigPath(path: string): string | null {
  for (const file of [path, `${path}.json`]) {
    if (file.endsWith('.json') && isFile(file)) return file
  }
  const manifest = readJsonc(join(path, 'package.json'))
  if (!isObject(manifest)) return null
  for (const field of ['typings', 'types', 'main']) {
    const entry = manifest[field]
    if (typeof entry !== 'string') continue
    const file = resolve(path, entry)
    if (file.endsWith('.json') && isFile(file)) return file
  }
  return null
}

function isFile(path: string): boolean {
  try {
    return statSync(path).isFile()
  } catch {
    return false
  }
}

/** `file` parsed as JSON with comments and trailing commas, as tsconfigs are written. */
function readJsonc(file: string): unknown {
  let text: string
  try {
    text = readFileSync(file, 'utf8')
  } catch {
    return undefined
  }
  try {
    return JSON.parse(stripJsonc(text))
  } catch {
    return undefined
  }
}

/**
 * `text` with its comments and trailing commas removed (outside strings),
 * and a leading byte order mark dropped.
 */
export function stripJsonc(text: string): string {
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1)
  let out = ''
  let i = 0
  // The index in `out` of a comma that may turn out to be trailing.
  let pendingComma = -1
  while (i < text.length) {
    const char = text[i]
    if (char === '"') {
      pendingComma = -1
      const start = i++
      while (i < text.length && text[i] !== '"') i += text[i] === '\\' ? 2 : 1
      out += text.slice(start, ++i)
    } else if (char === '/' && text[i + 1] === '/') {
      while (i < text.length && text[i] !== '\n') i++
    } else if (char === '/' && text[i + 1] === '*') {
      const end = text.indexOf('*/', i + 2)
      i = end === -1 ? text.length : end + 2
      out += ' '
    } else if (char === ',') {
      pendingComma = out.length
      out += char
      i++
    } else if (char === '}' || char === ']') {
      if (pendingComma !== -1) {
        out = out.slice(0, pendingComma) + out.slice(pendingComma + 1)
        pendingComma = -1
      }
      out += char
      i++
    } else {
      if (!/\s/.test(char)) pendingComma = -1
      out += char
      i++
    }
  }
  return out
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
