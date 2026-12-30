import { existsSync, readFileSync, statSync } from 'node:fs'
import { createRequire } from 'node:module'
import { basename, dirname, isAbsolute, join, resolve } from 'node:path'

import type Typescript from 'typescript'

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
 * Which file an `extends` names depends on where the config sits, as in
 * ngtsc. `readConfiguration` first lets TypeScript parse the tsconfig, which
 * resolves the `extends` of every base it reaches with its own config lookup
 * (package `exports`, the package.json `tsconfig` field, `<pkg>/tsconfig.json`)
 * and caches that. For a base in that cache, ngtsc reuses TypeScript's
 * resolution. For the tsconfig itself, and for a base TypeScript did not
 * reach or could not resolve, ngtsc resolves `extends` itself, as a module
 * (`getExtendedConfigPath`), which reads no `exports` and may land on a
 * `.ts`/`.js` file it then cannot parse.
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
  const config = readJsonc(file)
  if (!isObject(config)) return undefined
  return readOptions(file, config, tscExtendsCache(file, config), new Set())
}

function readOptions(
  file: string,
  config: Record<string, unknown>,
  tscCache: Map<string, string[] | undefined>,
  chain: Set<string>,
): AngularCompilerOptions {
  // ngtsc also reads them from `bazelOptions` (Google's layout).
  const own =
    (isObject(config.angularCompilerOptions) && config.angularCompilerOptions) ||
    (isObject(config.bazelOptions) &&
      isObject(config.bazelOptions.angularCompilerOptions) &&
      config.bazelOptions.angularCompilerOptions) ||
    {}
  if (!config.extends) return { ...own }

  const bases =
    tscCache.get(file) ?? extendsValues(config).map((value) => ngtscExtendsPath(file, value))
  const nextChain = new Set(chain).add(file)
  let inherited: AngularCompilerOptions = {}
  for (const base of bases) {
    // A config that extends itself: TypeScript reports the cycle.
    if (base === undefined || nextChain.has(base)) continue
    const baseConfig = readJsonc(base)
    if (!isObject(baseConfig)) continue
    inherited = { ...inherited, ...readOptions(base, baseConfig, tscCache, nextChain) }
  }
  return { ...inherited, ...own }
}

// The `compilerOptions` that change what is built: those that the resolvers of
// Vite and Rolldown read (oxc_resolver), with those that only the compiler
// reads (`lib` and the ones after it), and those of their TypeScript transforms.
// The values are compared as written; the paths in some are relative to the
// file.
const RESOLVER_OPTIONS = [
  'baseUrl',
  'paths',
  'rootDirs',
  'customConditions',
  'moduleSuffixes',
  'allowJs',
  'lib',
  'module',
  'isolatedModules',
  'importHelpers',
]
const TRANSFORM_OPTIONS = [
  'target',
  'useDefineForClassFields',
  'experimentalDecorators',
  'emitDecoratorMetadata',
  'strict',
  'strictNullChecks',
  'verbatimModuleSyntax',
  'preserveValueImports',
  'importsNotUsedAsValues',
  'rewriteRelativeImportExtensions',
  'jsx',
  'jsxFactory',
  'jsxFragmentFactory',
  'jsxImportSource',
]

/** What the output depends on in an app's tsconfig, to notice a change. */
export interface TsconfigState {
  /** The tsconfig, the configs it extends and references, and theirs; also missing ones. */
  files: string[]
  /**
   * False when one of them cannot be parsed, such as a file that is being
   * written. The texts below say nothing then.
   */
  isValid: boolean
  /** Another text when what `RESOLVER_OPTIONS` are for may differ, `extends` and `references` too. */
  resolution: string
  /** Another text when the TypeScript transform may differ. */
  transform: string
  /** Another text when an `angularCompilerOptions` value differs. */
  angular: string
  /** Whether one of them has `paths`, `baseUrl` or `rootDirs`, or cannot be parsed. */
  hasPaths: boolean
  /** Whether an entry of `paths` in one of them names a declaration file. */
  hasPathToTypes: boolean
}

export function readTsconfigState(tsconfigPath: string): TsconfigState {
  const files = new Set<string>()
  const resolution: unknown[] = []
  const transform: unknown[] = []
  const matches: unknown[] = []
  let isValid = true
  let hasReferences = false
  let hasPaths = false
  let hasPathToTypes = false
  const visit = (file: string, isProject: boolean) => {
    if (files.has(file)) return
    files.add(file)
    const config = readJsonc(file)
    if (!isObject(config)) {
      if (isFile(file)) isValid = false
      return
    }
    const options = isObject(config.compilerOptions) ? config.compilerOptions : {}
    const pick = (names: string[]) =>
      names.filter((name) => options[name] !== undefined).map((name) => [name, options[name]])
    resolution.push([file, config.extends, config.references, pick(RESOLVER_OPTIONS)])
    hasPaths ||= pick(['paths', 'baseUrl', 'rootDirs']).length > 0
    if (isObject(options.paths)) {
      hasPathToTypes ||= Object.values(options.paths)
        .flat()
        .some((path) => typeof path === 'string' && isDeclarationFile(path))
    }
    const transformOptions = pick(TRANSFORM_OPTIONS)
    if (transformOptions.length > 0) transform.push([file, transformOptions])
    matches.push([config.files, config.include, config.exclude])
    for (const base of tscExtendsPaths(file, config) ?? []) visit(base, false)
    // Only a project's own references count, not those of a config it extends.
    if (!isProject || !Array.isArray(config.references)) return
    for (const reference of config.references) {
      if (!isObject(reference) || typeof reference.path !== 'string') continue
      hasReferences = true
      visit(configFile(resolve(dirname(file), reference.path)), true)
    }
  }
  const file = configFile(resolve(tsconfigPath))
  visit(file, true)
  // Which files a config is for: all of them, without references.
  if (hasReferences) resolution.push(matches)
  return {
    files: [...files],
    isValid,
    resolution: JSON.stringify(resolution),
    transform: JSON.stringify(transform),
    angular: JSON.stringify(readAngularCompilerOptions(file) ?? {}),
    hasPaths: hasPaths || !isValid,
    hasPathToTypes,
  }
}

/**
 * The tsconfig that lists the files of an app: the referenced `tsconfig.app.json` if `tsconfigPath`
 * has no files itself, as the `tsconfig.json` of `ng new` and of Nx, else `tsconfigPath`.
 */
export function appProject(tsconfigPath: string): string {
  const file = configFile(tsconfigPath)
  const config = readJsonc(file)
  if (!isObject(config) || !isEmpty(config.files) || !Array.isArray(config.references)) {
    return tsconfigPath
  }
  const hasInclude =
    config.include === undefined
      ? [...tscExtendsCache(file, config).keys()].some((base) => {
          const inherited = readJsonc(base)
          return isObject(inherited) && inherited.include && !isEmpty(inherited.include)
        })
      : !isEmpty(config.include)
  if (hasInclude) return tsconfigPath
  const projects = config.references
    .filter((it) => isObject(it) && typeof it.path === 'string')
    .map((it) => configFile(resolve(dirname(file), it.path)))
    .filter((it) => basename(it) === 'tsconfig.app.json' && isFile(it))
  return projects.length === 1 ? projects[0]! : tsconfigPath
}

const isEmpty = (list: unknown) => Array.isArray(list) && list.length === 0

/** The config that a project path stands for (`resolveConfigFileProjectName`). */
function configFile(path: string): string {
  return path.endsWith('.json') ? path : join(path, 'tsconfig.json')
}

/** The string values of a config's `extends`. */
function extendsValues(config: Record<string, unknown>): string[] {
  return typeof config.extends === 'string'
    ? [config.extends]
    : Array.isArray(config.extends)
      ? config.extends.filter((value): value is string => typeof value === 'string')
      : []
}

/**
 * The bases TypeScript reaches from the tsconfig `file` (its
 * `extendedConfigCache` after `parseJsonConfigFileContent`), each mapped to
 * the paths TypeScript resolved its `extends` to: `undefined` when it has
 * none (no `extends`, a single one TypeScript cannot find, a base it cannot
 * parse, a cycle), else the ones found, in order.
 */
function tscExtendsCache(
  file: string,
  config: Record<string, unknown>,
): Map<string, string[] | undefined> {
  const cache = new Map<string, string[] | undefined>()
  const walk = (file: string, config: Record<string, unknown>, stack: string[]) => {
    for (const base of tscExtendsPaths(file, config) ?? []) {
      if (cache.has(base)) continue
      const baseConfig = stack.includes(base) ? undefined : readJsonc(base)
      if (!isObject(baseConfig)) {
        cache.set(base, undefined)
        continue
      }
      cache.set(base, tscExtendsPaths(base, baseConfig))
      walk(base, baseConfig, [...stack, base])
    }
  }
  walk(file, config, [file])
  return cache
}

/** Where TypeScript resolves the `extends` of `config` (at `file`) to. */
function tscExtendsPaths(file: string, config: Record<string, unknown>): string[] | undefined {
  if (typeof config.extends === 'string') {
    const path = tscExtendsPath(file, config.extends)
    return path === undefined ? undefined : [path]
  }
  if (!Array.isArray(config.extends)) return undefined
  return extendsValues(config)
    .map((value) => tscExtendsPath(file, value))
    .filter((path): path is string => path !== undefined)
}

/**
 * Where `extends: value` in `configFile` points for TypeScript
 * (`getExtendsConfigPath`): a relative or absolute path, with `.json` added
 * when the file is missing, else a module resolved as a config
 * (`nodeNextJsonConfigResolver`).
 */
function tscExtendsPath(configFile: string, value: string): string | undefined {
  value = value.replace(/\\/g, '/')
  if (isAbsolute(value) || value.startsWith('./') || value.startsWith('../')) {
    const path = resolve(dirname(configFile), value)
    if (isFile(path) || path.endsWith('.json')) return path
    return isFile(`${path}.json`) ? `${path}.json` : undefined
  }
  return resolveModule(value, dirname(configFile), TSC_CONFIG_LOOKUP)
}

/**
 * Where `extends: value` in `configFile` points for ngtsc
 * (`getExtendedConfigPath`): `value`, then `value.json`, as a path (any
 * existing entry) when it starts with `.` or is absolute, else as a module.
 * The first module found wins, even a `.ts` or `.js` file, which ngtsc then
 * fails to parse and skips.
 */
function ngtscExtendsPath(configFile: string, value: string): string | undefined {
  for (const candidate of [value, `${value}.json`]) {
    if (candidate.startsWith('.') || isAbsolute(candidate)) {
      const path = resolve(dirname(configFile), candidate)
      if (existsSync(path)) return path
    } else {
      const path = resolveModule(candidate, dirname(configFile), NGTSC_LOOKUP)
      if (path !== undefined) return path
    }
  }
  return undefined
}

// A port of the parts of TypeScript's module resolution
// (`compiler/moduleNameResolver.ts`) these two lookups use. Left out:
// `typesVersions`, self-name references, `#imports`, `typeRoots` other than
// `node_modules/@types`, and `moduleSuffixes`; config packages do not use
// them.

const TS = 1
const JS = 2
const DTS = 4
const JSON_EXT = 8

interface Lookup {
  extensions: number
  /** Resolving a config: adds `.json`, reads `tsconfig`, not `index`. */
  configLookup: boolean
  /** Reads package.json `exports`. */
  exports: boolean
}

/** ngtsc's `ts.nodeModuleNameResolver` call (no features, `resolveJsonModule`). */
const NGTSC_LOOKUP: Lookup = {
  extensions: TS | JS | DTS | JSON_EXT,
  configLookup: false,
  exports: false,
}

/** TypeScript's `nodeNextJsonConfigResolver`. */
const TSC_CONFIG_LOOKUP: Lookup = { extensions: JSON_EXT, configLookup: true, exports: true }

/** Conditions for `exports` (NodeNext, CommonJS mode); `default` always matches. */
const EXPORT_CONDITIONS = ['require', 'types', 'node']

interface PackageJson {
  dir: string
  json: Record<string, unknown>
}

function resolveModule(name: string, fromDir: string, lookup: Lookup): string | undefined {
  if (name.includes(':')) return undefined
  // TypeScript and declaration files first, in every `node_modules` up the
  // tree, then the rest.
  const priority = lookup.extensions & (TS | DTS)
  const secondary = lookup.extensions & ~(TS | DTS)
  for (const extensions of [priority, secondary]) {
    if (!extensions) continue
    for (let dir = fromDir; ; dir = dirname(dir)) {
      if (basename(dir) !== 'node_modules') {
        const nodeModules = join(dir, 'node_modules')
        const found =
          fromNodeModules(extensions, name, nodeModules, lookup) ??
          (extensions & DTS
            ? fromNodeModules(DTS, mangleScopedName(name), join(nodeModules, '@types'), lookup)
            : undefined)
        if (found !== undefined) return found
      }
      if (dirname(dir) === dir) break
    }
  }
  return undefined
}

/** `@scope/name` as `@types` names it: `scope__name`. */
function mangleScopedName(name: string): string {
  if (!name.startsWith('@')) return name
  const mangled = name.replace('/', '__')
  return mangled === name ? name : mangled.slice(1)
}

function fromNodeModules(
  extensions: number,
  name: string,
  nodeModules: string,
  lookup: Lookup,
): string | undefined {
  const candidate = join(nodeModules, name)
  const slash = name.indexOf('/', name.startsWith('@') ? name.indexOf('/') + 1 : 0)
  const packageName = slash === -1 ? name : name.slice(0, slash)
  const rest = slash === -1 ? '' : name.slice(slash + 1)
  const packageDir = join(nodeModules, packageName)

  let packageJson = readPackageJson(candidate)
  let rootPackageJson: PackageJson | undefined
  if (
    rest !== '' &&
    packageJson &&
    (!lookup.exports ||
      !Object.hasOwn((rootPackageJson = readPackageJson(packageDir))?.json ?? {}, 'exports'))
  ) {
    return (
      fromFile(extensions, candidate, lookup) ??
      fromDirectory(extensions, candidate, lookup, packageJson)
    )
  }
  if (rest !== '') packageJson = rootPackageJson ?? readPackageJson(packageDir)
  if (packageJson && packageJson.json.exports && lookup.exports) {
    return fromExports(packageJson, extensions, rest ? `./${rest}` : '.', lookup)
  }
  return (
    fromFile(extensions, candidate, lookup) ??
    fromDirectory(extensions, candidate, lookup, packageJson)
  )
}

function readPackageJson(dir: string): PackageJson | undefined {
  const json = readJsonc(join(dir, 'package.json'))
  return isObject(json) ? { dir, json } : undefined
}

/** `loadModuleFromFile`: the extension replaced, then added. */
function fromFile(extensions: number, candidate: string, lookup: Lookup): string | undefined {
  return (
    fromFileReplacingExtension(extensions, candidate, lookup) ??
    addExtension(candidate, extensions, '', lookup)
  )
}

const KNOWN_EXTENSIONS = [
  '.d.ts',
  '.d.mts',
  '.d.cts',
  '.mjs',
  '.mts',
  '.cjs',
  '.cts',
  '.ts',
  '.js',
  '.tsx',
  '.jsx',
  '.json',
]

function fromFileReplacingExtension(
  extensions: number,
  candidate: string,
  lookup: Lookup,
): string | undefined {
  if (!basename(candidate).includes('.')) return undefined
  const known = KNOWN_EXTENSIONS.find((extension) => candidate.endsWith(extension))
  const stem = known
    ? candidate.slice(0, -known.length)
    : candidate.slice(0, candidate.lastIndexOf('.'))
  return addExtension(stem, extensions, candidate.slice(stem.length), lookup)
}

/** `tryAddingExtensions`: the files `stem` may stand for, given the extension it had. */
function addExtension(
  stem: string,
  extensions: number,
  original: string,
  lookup: Lookup,
): string | undefined {
  const tryExt = (extension: string) => (isFile(stem + extension) ? stem + extension : undefined)
  const ts = (...exts: string[]) => (extensions & TS ? first(exts, tryExt) : undefined)
  const dts = (ext: string) => (extensions & DTS ? tryExt(ext) : undefined)
  const js = (...exts: string[]) => (extensions & JS ? first(exts, tryExt) : undefined)
  switch (original) {
    case '.mjs':
    case '.mts':
    case '.d.mts':
      return ts('.mts') ?? dts('.d.mts') ?? js('.mjs')
    case '.cjs':
    case '.cts':
    case '.d.cts':
      return ts('.cts') ?? dts('.d.cts') ?? js('.cjs')
    case '.json':
      return dts('.d.json.ts') ?? (extensions & JSON_EXT ? tryExt('.json') : undefined)
    case '.tsx':
    case '.jsx':
      return ts('.tsx', '.ts') ?? dts('.d.ts') ?? js('.jsx', '.js')
    case '.ts':
    case '.d.ts':
    case '.js':
    case '':
      return (
        ts('.ts', '.tsx') ??
        dts('.d.ts') ??
        js('.js', '.jsx') ??
        (lookup.configLookup ? tryExt('.json') : undefined)
      )
    default:
      return isDeclarationFile(stem + original) ? undefined : dts(`.d${original}.ts`)
  }
}

function isDeclarationFile(path: string): boolean {
  return /\.d\.[cm]?ts$/.test(path) || (path.endsWith('.ts') && basename(path).includes('.d.'))
}

function first(values: string[], fn: (value: string) => string | undefined) {
  for (const value of values) {
    const result = fn(value)
    if (result !== undefined) return result
  }
  return undefined
}

/** `loadNodeModuleFromDirectoryWorker`: package.json fields, then `index`/`tsconfig`. */
function fromDirectory(
  extensions: number,
  candidate: string,
  lookup: Lookup,
  packageJson: PackageJson | undefined,
): string | undefined {
  let packageFile: string | undefined
  if (packageJson && packageJson.dir === candidate) {
    const field = (name: string) => {
      const value = packageJson.json[name]
      return typeof value === 'string' && value ? resolve(packageJson.dir, value) : undefined
    }
    packageFile = lookup.configLookup
      ? field('tsconfig')
      : ((extensions & DTS ? (field('typings') ?? field('types')) : undefined) ??
        (extensions & (TS | JS | DTS) ? field('main') : undefined))
  }
  if (packageFile !== undefined) {
    const found =
      fromPackageJsonField(extensions, packageFile, lookup) ??
      fromRelativeName(extensions === DTS ? TS | DTS : extensions, packageFile, lookup)
    if (found !== undefined) return found
  }
  return fromFile(extensions, join(candidate, lookup.configLookup ? 'tsconfig' : 'index'), lookup)
}

/** `nodeLoadModuleByRelativeName` without package.json: a file, then a directory's index. */
function fromRelativeName(extensions: number, candidate: string, lookup: Lookup) {
  return (
    fromFile(extensions, candidate, lookup) ??
    fromDirectory(extensions, candidate, lookup, undefined)
  )
}

/** `loadFileNameFromPackageJsonField`: the file a package.json path names. */
function fromPackageJsonField(
  extensions: number,
  candidate: string,
  lookup: Lookup,
): string | undefined {
  if (
    (extensions & TS && /\.[cm]?tsx?$/.test(candidate)) ||
    (extensions & DTS && /\.d\.[cm]?ts$/.test(candidate))
  ) {
    return isFile(candidate) ? candidate : undefined
  }
  if (lookup.configLookup && extensions === JSON_EXT && candidate.endsWith('.json')) {
    return isFile(candidate) ? candidate : undefined
  }
  return fromFileReplacingExtension(extensions, candidate, lookup)
}

/** `loadModuleFromExports`: the file `subpath` (`.` or `./x`) maps to. */
function fromExports(
  scope: PackageJson,
  extensions: number,
  subpath: string,
  lookup: Lookup,
): string | undefined {
  const exports = scope.json.exports
  const target = (value: unknown, sub: string, pattern: boolean) =>
    exportTarget(scope, extensions, lookup, value, sub, pattern)
  if (subpath === '.') {
    const main =
      typeof exports === 'string' ||
      Array.isArray(exports) ||
      (isObject(exports) && Object.keys(exports).every((key) => !key.startsWith('.')))
        ? exports
        : isObject(exports) && Object.hasOwn(exports, '.')
          ? exports['.']
          : undefined
    return main ? target(main, '', false)?.value : undefined
  }
  if (!isObject(exports) || !Object.keys(exports).every((key) => key.startsWith('.'))) {
    return undefined
  }
  if (!subpath.endsWith('/') && !subpath.includes('*') && Object.hasOwn(exports, subpath)) {
    return target(exports[subpath], '', false)?.value
  }
  const keys = Object.keys(exports)
    .filter((key) => {
      const star = key.indexOf('*')
      return (star !== -1 && star === key.lastIndexOf('*')) || key.endsWith('/')
    })
    .sort(comparePatternKeys)
  for (const key of keys) {
    const star = key.indexOf('*')
    if (
      star !== -1 &&
      !key.endsWith('*') &&
      subpath.startsWith(key.slice(0, star)) &&
      subpath.endsWith(key.slice(star + 1))
    ) {
      const sub = subpath.slice(star, subpath.length - (key.length - 1 - star))
      return target(exports[key], sub, true)?.value
    }
    if (key.endsWith('*') && subpath.startsWith(key.slice(0, -1))) {
      return target(exports[key], subpath.slice(key.length - 1), true)?.value
    }
    if (subpath.startsWith(key)) {
      return target(exports[key], subpath.slice(key.length), false)?.value
    }
  }
  return undefined
}

function comparePatternKeys(a: string, b: string): number {
  const aStar = a.indexOf('*')
  const bStar = b.indexOf('*')
  const aBase = aStar === -1 ? a.length : aStar + 1
  const bBase = bStar === -1 ? b.length : bStar + 1
  if (aBase !== bBase) return bBase - aBase
  if (aStar === -1) return 1
  if (bStar === -1) return -1
  return b.length - a.length
}

/**
 * `loadModuleFromTargetExportOrImport`: `undefined` to try the next
 * candidate, `{ value: undefined }` to stop (a `null` target).
 */
function exportTarget(
  scope: PackageJson,
  extensions: number,
  lookup: Lookup,
  target: unknown,
  subpath: string,
  pattern: boolean,
): { value: string | undefined } | undefined {
  if (typeof target === 'string') {
    if (!pattern && subpath.length > 0 && !target.endsWith('/')) return undefined
    if (!target.startsWith('./')) return undefined
    const invalid = (parts: string[]) =>
      parts.some((part) => part === '..' || part === '.' || part === 'node_modules')
    if (invalid(target.split('/').slice(1)) || invalid(subpath.split('/'))) return undefined
    const resolved = join(scope.dir, target)
    const finalPath = pattern ? resolved.replace(/\*/g, subpath) : resolved + subpath
    const found = fromPackageJsonField(extensions, finalPath, lookup)
    return found === undefined ? undefined : { value: found }
  }
  if (Array.isArray(target)) {
    for (const element of target) {
      const result = exportTarget(scope, extensions, lookup, element, subpath, pattern)
      if (result) return result
    }
    return undefined
  }
  if (isObject(target)) {
    for (const [condition, value] of Object.entries(target)) {
      if (condition !== 'default' && !EXPORT_CONDITIONS.includes(condition)) continue
      const result = exportTarget(scope, extensions, lookup, value, subpath, pattern)
      if (result) return result
    }
    return undefined
  }
  return target === null ? { value: undefined } : undefined
}

function isFile(path: string): boolean {
  try {
    return statSync(path).isFile()
  } catch {
    return false
  }
}

/**
 * `file` parsed as JSON with comments and trailing commas, as tsconfigs are
 * written. Nearly all are read with `JSON.parse`. ngtsc reads the file with
 * TypeScript's config parser, which also accepts what `JSON.parse` rejects
 * (such as a tab inside a string, `\'` or `0x1`): for such a file, the
 * project's TypeScript is used if it is installed. It is not loaded before,
 * since that alone takes longer than reading any tsconfig.
 */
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
    // TypeScript may still accept it.
  }
  try {
    const { config, error } = typescriptFor(file)?.parseConfigFileTextToJson(file, text) ?? {}
    return error ? undefined : config
  } catch {
    return undefined
  }
}

type TsConfigParser = {
  parseConfigFileTextToJson(file: string, text: string): { config?: unknown; error?: unknown }
}

// TypeScript per directory it was looked up from (`null`: not installed).
const typescriptCache = new Map<string, TsConfigParser | null>()

/**
 * The TypeScript the project at `file` resolves, else the one next to this
 * plugin (an optional peer dependency), if either is installed.
 */
function typescriptFor(file: string): TsConfigParser | undefined {
  const dir = dirname(file)
  let ts = typescriptCache.get(dir)
  if (ts === undefined) {
    ts = loadTypescript(join(dir, 'noop.js')) ?? loadTypescript(import.meta.url) ?? null
    typescriptCache.set(dir, ts)
  }
  return ts ?? undefined
}

/** The whole of `typescriptFor`. */
export function projectTypescript(file: string): typeof Typescript | undefined {
  return typescriptFor(file) as typeof Typescript | undefined
}

function loadTypescript(from: string): TsConfigParser | undefined {
  try {
    const loaded = createRequire(from)('typescript') as Partial<TsConfigParser>
    return typeof loaded.parseConfigFileTextToJson === 'function'
      ? (loaded as TsConfigParser)
      : undefined
  } catch {
    return undefined
  }
}

/**
 * `text` with its comments and trailing commas removed (outside strings),
 * and a leading byte order mark dropped. What TypeScript reports is kept, for
 * `JSON.parse` to reject too: a comment without an end, and a comma that
 * follows no value.
 */
export function stripJsonc(text: string): string {
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1)
  let out = ''
  let i = 0
  // The index in `out` of a comma that may turn out to be trailing.
  let pendingComma = -1
  // The last character in `out` that is no white space.
  let last = ''
  while (i < text.length) {
    const char = text[i]
    if (char === '"') {
      pendingComma = -1
      last = char
      const start = i++
      while (i < text.length && text[i] !== '"') i += text[i] === '\\' ? 2 : 1
      out += text.slice(start, ++i)
    } else if (char === '/' && text[i + 1] === '/') {
      while (i < text.length && !/[\n\r\u2028\u2029]/.test(text[i])) i++
    } else if (char === '/' && text[i + 1] === '*') {
      const end = text.indexOf('*/', i + 2)
      if (end === -1) return out + text.slice(i)
      i = end + 2
      out += ' '
    } else {
      if (char === ',') {
        if (last !== '' && !'{[,:'.includes(last)) pendingComma = out.length
      } else if ((char === '}' || char === ']') && pendingComma !== -1) {
        out = out.slice(0, pendingComma) + out.slice(pendingComma + 1)
        pendingComma = -1
      }
      if (!/\s/.test(char)) {
        if (char !== ',') pendingComma = -1
        last = char
      }
      out += char
      i++
    }
  }
  return out
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
