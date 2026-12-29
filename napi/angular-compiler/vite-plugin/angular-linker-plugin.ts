import { createHash } from 'node:crypto'
import { existsSync } from 'node:fs'
import { homedir } from 'node:os'
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'

import { linkAngularPackage, type AngularVersion, type LinkResult } from '#binding'
import type { DevEnvironment, EnvironmentModuleNode, Plugin, ViteDevServer } from 'vite'

import { definedByUser } from './utils/angular-defines.js'
import { describeDiagnostic } from './utils/diagnostic.js'
import { readPackageJson } from './utils/package-json.js'
import { readsSourcemap } from './utils/sourcemap.js'

/**
 * Angular Linker plugin for Vite.
 *
 * Processes pre-compiled Angular library code (from node_modules, the Yarn PnP cache,
 * or a library built in the workspace) that contains partial compilation
 * declarations (ɵɵngDeclare*). These declarations need to be "linked" (converted
 * to full ɵɵdefine* calls) at build time.
 *
 * Without this plugin, Angular falls back to JIT compilation which requires
 * @angular/compiler at runtime.
 *
 * In a library that is compiled in full mode, it keeps what each NgModule exports.
 * ngtsc sets that only if `ngJitMode` isn't `false`, as the plugin defines it, and
 * the components of the app read it at runtime.
 *
 * Uses OXC's native Rust-based linker for fast, zero-dependency linking of all
 * declaration types including ɵɵngDeclareComponent (with full template compilation).
 *
 * This plugin works in two phases:
 * 1. During dependency optimization (Rolldown pre-bundling) via a Rolldown transform plugin
 * 2. During Vite's transform pipeline for library JavaScript that is not
 *    prebundled, including workspace libraries resolved outside node_modules
 *
 * In dev, the linker skips packages in that environment's `optimizeDeps.exclude`,
 * matched by their node_modules or Yarn cache path only, so a workspace library
 * resolved to its real path is still linked. Builds link every package.
 *
 * The `exclude` option skips packages in dev and in builds, matched by the
 * innermost package of their node_modules (or Yarn cache) path, or else by the
 * name of their nearest `package.json`. Their files keep their partial
 * declarations, so the app needs the JIT compiler for them.
 *
 * In dev, the transform hook leaves the dependency optimizer's output alone in
 * an environment whose optimizer runs phase 1 (the client's: the plugin sets
 * the top-level `optimizeDeps`), as phase 1 already linked each prebundled
 * file, or skipped it. Another environment's prebundled files (such as SSR's,
 * with `ssr.optimizeDeps.include`) are linked by phase 2, as other files.
 */

// What a file for the linker has one of: a partial declaration, or the scope of an NgModule in
// full mode. No `ɵɵ` prefix: minifiers may write it as `\u0275` escapes.
const LINKER_TOKENS = ['ngDeclare', 'setNgModuleScope']

// Skip these packages - they don't need linking
const SKIP_REGEX = /[\\/]@angular[\\/](?:compiler|core)[\\/]/

// Filter for the transform hook, checked again inside the handler: matches
// .js / .mjs / .cjs with an optional Vite query string (?v=…) and works on both
// Unix and Windows paths. Not only node_modules: like the Angular CLI
// (@angular/build `requiresLinking`), every JavaScript file with partial
// declarations is linked, such as a workspace library resolved to its real path.
const JS_EXT_REGEX = /\.[cm]?js(?:\?.*)?$/

// Files whose source maps follow `thirdPartySourcemaps` instead of `sourcemap`, and
// that a `partial` build still links.
const NODE_MODULES_REGEX = /[\\/]node_modules[\\/]/

/** The package.json name lookup for a directory. */
interface PackageNameLookup {
  /** The nearest `name`, `undefined` when no package.json up to the root has one. */
  name: string | undefined
  /** The package.json paths looked at: from the directory up to the one with the name. */
  files: string[]
}

/**
 * The second argument, when given, receives the package.json lookup a name
 * match did (none for a node_modules path, or an id that is not a file path).
 */
type LinkerExcludeFilter = (id: string, onLookup?: (lookup: PackageNameLookup) => void) => boolean

/** Vite's `cleanUrl`: the file path of a module id, without `?query` or `#hash`. */
const POSTFIX_REGEX = /[?#].*$/

/**
 * Finds the `name` of the nearest `package.json` that has one, walking up
 * from a directory to the filesystem root. Each directory's own `name` is
 * cached. A `package.json` without a string `name`, or one that cannot be
 * read or parsed, is passed over, as the walk goes on to its parent.
 */
function createPackageNameResolver(): {
  lookup: (dir: string) => PackageNameLookup
  clear: () => void
} {
  // `null`: no name in the directory's own package.json (or no package.json).
  const cache = new Map<string, string | null>()

  function ownName(dir: string): string | null {
    let name = cache.get(dir)
    if (name !== undefined) {
      return name
    }
    name = null
    const pkgPath = join(dir, 'package.json')
    if (existsSync(pkgPath)) {
      // Not readable or not JSON: look further up.
      const value = readPackageJson(pkgPath)?.name
      if (typeof value === 'string' && value !== '') {
        name = value
      }
    }
    cache.set(dir, name)
    return name
  }

  function lookup(dir: string): PackageNameLookup {
    const files: string[] = []
    for (let current = dir; ;) {
      files.push(join(current, 'package.json'))
      const name = ownName(current)
      if (name !== null) return { name, files }
      const parent = dirname(current)
      if (parent === current) return { name: undefined, files }
      current = parent
    }
  }

  return { lookup, clear: () => cache.clear() }
}

/** Whether `child` is `parent` or inside it. */
function isInside(parent: string, child: string): boolean {
  const path = relative(parent, child)
  return path === '' || (!path.startsWith('..') && !isAbsolute(path))
}

/** The nearest directory that holds both `a` and `b` (the filesystem root at worst). */
function sharedDir(a: string, b: string): string {
  let dir = a
  while (!isInside(dir, b) && dirname(dir) !== dir) dir = dirname(dir)
  return dir
}

/** Whether the dev server watches this package.json: see `trackLookup`. */
function isWatchable(file: string): boolean {
  const dir = dirname(file)
  const home = homedir()
  return dir !== dirname(dir) && home !== dir && !home.startsWith(dir + sep)
}

/** The packages of an exclude list: `pkg/*` stands for `pkg` and its subpaths, as `pkg` does. */
function excludedPackages(exclude: readonly string[]): string[] {
  // Allows the wildcard to specify any subpackage like primeng/*
  // Not often used but valid.
  return exclude.map((ex) => (ex.endsWith('/*') ? ex.slice(0, -2) : ex))
}

/**
 * Returns an exclude filter for `optimizeDeps.exclude` that returns `true` if
 * the file should be completely skipped by the linker because its package is
 * listed. An entry `pkg` or `pkg/*` matches `pkg` and its subpaths.
 *
 * Supports:
 * - Classic node_modules paths (npm / pnpm / Yarn with nodeLinker: node-modules)
 * - Yarn PnP cache paths (default Yarn Berry behaviour with .zip files)
 */
function createExcludeFilter(exclude: readonly string[]): (id: string) => boolean {
  if (exclude.length === 0) return () => false

  const packages = excludedPackages(exclude)

  const matchesPath = (normalizedId: string) =>
    packages.some((pkg) => {
      // 1. Classic node_modules (npm, pnpm, Yarn node-modules mode)
      if (
        normalizedId.includes(`/node_modules/${pkg}/`) ||
        normalizedId.endsWith(`/node_modules/${pkg}`)
      ) {
        return true
      }

      // 2. Yarn PnP cache paths (most common patterns)
      // Examples:
      //   /.yarn/cache/primeng-npm-17.0.0-abcdef1234.zip/node_modules/primeng/...
      //   /.yarn/cache/@primeuix+themes-npm-1.x.x-xyz789.zip/...
      if (
        normalizedId.includes(`/.yarn/cache/${pkg}-`) ||
        normalizedId.includes(`/.yarn/cache/${pkg.replace('@', '').replace('/', '+')}-`) ||
        (normalizedId.includes('/.yarn/cache/') && normalizedId.includes(`/${pkg}/`))
      ) {
        return true
      }

      return false
    })

  // Normalize path separators to forward slashes for easier matching
  return (id) => matchesPath(id.replace(/\\/g, '/'))
}

const NODE_MODULES_SEGMENT = '/node_modules/'

/**
 * The package a file in node_modules is in: the name after the last
 * `node_modules/` of its path (`@scope/name` for a scoped one), so that a
 * package in another's own node_modules is not taken for it. pnpm
 * (`.pnpm/x@1.0.0/node_modules/x/…`) and Yarn PnP
 * (`.yarn/cache/x-npm-1.0.0-….zip/node_modules/x/…`) paths end that way too.
 * `null` for a path without a node_modules segment, `undefined` for a file
 * right in node_modules (or in a scope directory).
 */
function nodeModulesPackage(file: string): string | null | undefined {
  // A leading `/`: a relative `node_modules/x/…` too.
  const path = `/${file.replace(/\\/g, '/')}`
  const at = path.lastIndexOf(NODE_MODULES_SEGMENT)
  if (at === -1) return null
  const segments = path.slice(at + NODE_MODULES_SEGMENT.length).split('/')
  const length = segments[0].startsWith('@') ? 2 : 1
  // The last segment is the file name.
  return segments.length > length ? segments.slice(0, length).join('/') : undefined
}

/**
 * Returns the filter of the `exclude` option, which returns `true` if the
 * file should be completely skipped by the linker because its package is
 * listed. An entry `pkg` or `pkg/*` matches `pkg` and its subpaths (`pkg/…`).
 *
 * The package of a file is:
 * - In node_modules (npm, pnpm, Yarn node-modules mode or PnP cache), the
 *   innermost one of its path: see `nodeModulesPackage`.
 * - Anything else, such as a workspace library resolved to its real path, the
 *   name of its nearest `package.json` (ng-packagr writes one with the
 *   library's name into `dist`; its secondary entry points' files are under
 *   it, so they match the library's name, as in node_modules). Virtual (`\0`)
 *   and other ids that are not file paths have none.
 */
function createLinkerExcludeFilter(
  exclude: readonly string[],
  lookupPackageName: (dir: string) => PackageNameLookup,
): LinkerExcludeFilter {
  if (exclude.length === 0) return () => false

  const packages = excludedPackages(exclude)
  const isListed = (name: string | undefined) =>
    name !== undefined && packages.some((pkg) => name === pkg || name.startsWith(`${pkg}/`))

  return (id, onLookup) => {
    const file = id.replace(POSTFIX_REGEX, '')
    const inNodeModules = nodeModulesPackage(file)
    if (inNodeModules !== null) return isListed(inNodeModules)
    if (!isAbsolute(file)) return false
    const lookup = lookupPackageName(dirname(resolve(file)))
    onLookup?.(lookup)
    return isListed(lookup.name)
  }
}

/**
 * Run the OXC Rust linker on the given code.
 */
async function linkCode(
  code: string,
  id: string,
  angularVersion: AngularVersion | undefined,
  sourcemap: boolean,
  linkerJitMode: boolean,
): Promise<{ code: string; map: string | null; linked: boolean; errors: LinkResult['errors'] }> {
  const result = await linkAngularPackage(code, id, {
    angularVersion,
    sourcemap,
    linkerJitMode,
  })
  return {
    code: result.linked ? result.code : code,
    map: result.map ?? null,
    linked: result.linked,
    errors: result.errors,
  }
}

/**
 * The message to fail the build with when a declaration cannot be linked, as Angular's linker
 * throws for what it cannot read, such as a template with errors. `undefined` when there is none.
 */
function linkErrorMessage(errors: LinkResult['errors']): string | undefined {
  if (errors.length === 0) return undefined
  return errors.map(describeDiagnostic).join('\n\n')
}

export interface AngularLinkerPluginOptions {
  /**
   * Angular version of the application, forwarded to the linker, or a function
   * giving it for Vite's root. Assumes latest when unset.
   */
  angularVersion?: AngularVersion | ((root: string) => AngularVersion | undefined)
  /**
   * Return source maps from linked code back to the library file, for code
   * outside node_modules (such as workspace libraries). Default: false
   */
  sourcemap?: boolean
  /**
   * With `sourcemap`, also return source maps for node_modules files, like the
   * Angular CLI's `thirdPartySourcemaps`. Default: false
   */
  thirdPartySourcemaps?: boolean
  /**
   * A library build (`compilationMode: 'partial'`): builds keep code outside
   * node_modules partial, so a bundled workspace library is still linked by
   * the consuming app, for its own Angular version. Default: false
   */
  partial?: boolean
  /**
   * The application compiles its components at run time (`jit: true`): NgModules
   * are linked for that, too, like the Angular CLI's `linkerJitMode`. Default: false
   */
  jit?: boolean
  /**
   * Packages to leave unlinked, in dev and in builds: see `linkerExclude` in
   * the `angular()` options. Default: none
   */
  exclude?: readonly string[]
}

/**
 * Name of the dependency optimizer plugin. Vite hashes the names of
 * `optimizeDeps.rolldownOptions.plugins`, not their options, into the optimizer
 * cache key, so the version is part of the name: changing `angularVersion`
 * re-links prebundled deps instead of reusing ones linked for another version.
 * The source map options change what the transform hook returns, so they add a
 * suffix: `+map` when node_modules files get maps too, `+map-local` when only
 * files outside node_modules do, none when `sourcemap` is off. So do the `jit`
 * option (`+jit`) and the `exclude` option: `+exclude-` and a short hash of its packages (sorted, so
 * the order of the entries does not matter), none when it is empty.
 */
function optimizerPluginName(
  angularVersion: AngularVersion | undefined,
  sourcemap: boolean,
  thirdPartySourcemaps: boolean,
  jit: boolean,
  exclude: readonly string[],
): string {
  const map = `${!sourcemap ? '' : thirdPartySourcemaps ? '+map' : '+map-local'}${jit ? '+jit' : ''}`
  const skip =
    exclude.length === 0
      ? ''
      : `+exclude-${createHash('sha256')
          .update([...new Set(excludedPackages(exclude))].sort().join('\n'))
          .digest('hex')
          .slice(0, 8)}`
  if (!angularVersion) return `angular-linker${map}${skip}`
  const { major, minor, patch, prerelease } = angularVersion
  return `angular-linker@${major}.${minor}.${patch}${prerelease != null ? `-${prerelease}` : ''}${map}${skip}`
}

export function angularLinkerPlugin({
  angularVersion: angularVersionOption,
  sourcemap = false,
  thirdPartySourcemaps = false,
  partial = false,
  jit = false,
  exclude = [],
}: AngularLinkerPluginOptions = {}): Plugin {
  // The `exclude` option, by path or package.json name, in dev and builds.
  const packageNames = createPackageNameResolver()
  const isLinkerExcluded = createLinkerExcludeFilter(exclude, packageNames.lookup)

  // Dev only, with `exclude`: per library file (module id without query) whose
  // name was looked up, the lookup it got. Vite keeps a module's transform until
  // the file changes, so a change to one of these package.json files (a name
  // changed, a package.json created closer to the file, or deleted) re-decides
  // the files whose package it can change: see `onPackageJsonEvent`.
  let devServer: ViteDevServer | undefined
  const lookups = new Map<string, PackageNameLookup>()
  // The package.json paths passed to `server.watcher.add`: chokidar adds a new
  // listener on each call for a path it watches already.
  const watched = new Set<string>()
  const trackLookup = (server: ViteDevServer, file: string, lookup: PackageNameLookup) => {
    lookups.set(file, lookup)
    // Vite only watches its root (and files plugins add that exist): a
    // workspace library is often outside it, and its package.json files may
    // not exist yet. Chokidar watches a missing file through its directory, on
    // macOS with a recursive FSEvents stream, so:
    // - With no name found, the walk went up to the filesystem root: only up to
    //   the directory the file and the Vite root share (the workspace), so a
    //   named package.json created anywhere in between is seen, even above a
    //   nameless one (`fesm2022/package.json` with only a `type`). When they
    //   share only the filesystem root, up to the nearest package.json that
    //   exists (the package's own manifest).
    // - Not the filesystem root's, nor the home directory's or its parents' (no
    //   library's manifest is there).
    let files = lookup.files
    if (lookup.name === undefined) {
      const shared = sharedDir(resolve(file), resolve(server.config.root))
      if (dirname(shared) !== shared) {
        files = files.filter((candidate) => isInside(shared, dirname(candidate)))
      } else {
        const nearest = files.findIndex((candidate) => existsSync(candidate))
        files = files.slice(0, nearest + 1)
      }
    }
    const added = files.filter((candidate) => isWatchable(candidate) && !watched.has(candidate))
    if (added.length === 0) return
    for (const candidate of added) watched.add(candidate)
    server.watcher.add(added)
  }
  const onPackageJsonEvent = (server: ViteDevServer, event: string, path: string) => {
    if (event !== 'add' && event !== 'change' && event !== 'unlink') return
    if (basename(path) !== 'package.json') return
    const changed = resolve(path)
    // Chokidar drops the watch of a deleted file: add it again if a lookup
    // still walks it, so that creating it again is seen.
    if (event === 'unlink') watched.delete(changed)
    const stale = [...lookups].filter(([, lookup]) => lookup.files.includes(changed))
    if (stale.length === 0) return
    packageNames.clear()
    const timestamp = Date.now()
    let invalidated = false
    for (const [file, previous] of stale) {
      const lookup = packageNames.lookup(dirname(resolve(file)))
      trackLookup(server, file, lookup)
      // The same name (ng-packagr rewrites dist/package.json on each build) keeps
      // the same decision.
      if (lookup.name === previous.name) continue
      for (const environment of Object.values(server.environments)) {
        // As Vite does for a changed file: first so that a transform already
        // running does not keep its result (an HMR invalidation does not
        // discard it), then for HMR.
        environment.moduleGraph.onFileChange(file)
        const seen = new Set<EnvironmentModuleNode>()
        for (const mod of environment.moduleGraph.getModulesByFile(file) ?? []) {
          environment.moduleGraph.invalidateModule(mod, seen, timestamp, true)
          invalidated = true
        }
      }
    }
    // Linked or not, the library's code changes: reload, as Vite does for a
    // change no module accepts. Not with `server.hmr: false`, as Vite.
    if (invalidated && server.config.server.hmr !== false) {
      for (const environment of Object.values(server.environments)) {
        environment.hot.send({ type: 'full-reload', path: '*' })
      }
    }
  }
  // Like the Angular CLI (@angular/build javascript-transformer): maps for code
  // outside node_modules, and for node_modules only with `thirdPartySourcemaps`.
  const wantsMap = (id: string) =>
    sourcemap && (thirdPartySourcemaps || !NODE_MODULES_REGEX.test(id))
  // The dependency optimizer plugin's name, set in `config`.
  let optimizerName: string | undefined
  // Whether this environment's dependency optimizer runs the plugin that
  // `config` adds: a prebundled file's id no longer names its package, so the
  // transform hook leaves the optimizer's output to it (which linked it, or
  // skipped it for `exclude`). By name, as Vite may clone an environment's
  // options.
  const optimizerLinks = (environment: DevEnvironment) => {
    // Plugin options nest arrays (a pending promise is not ours).
    const hasOptimizerPlugin = (option: unknown): boolean =>
      Array.isArray(option)
        ? option.some(hasOptimizerPlugin)
        : typeof option === 'object' &&
          option !== null &&
          'name' in option &&
          option.name === optimizerName
    return hasOptimizerPlugin(environment.config.optimizeDeps.rolldownOptions?.plugins)
  }
  // Recomputed for the config's root in `config`.
  let angularVersion =
    typeof angularVersionOption === 'function'
      ? angularVersionOption(process.cwd())
      : angularVersionOption

  return {
    name: '@oxc-angular/vite-linker',

    config(userConfig, { command }) {
      if (typeof angularVersionOption === 'function') {
        // The root Vite resolves the config with (`resolveConfig`).
        angularVersion = angularVersionOption(
          userConfig.root ? resolve(userConfig.root) : process.cwd(),
        )
      }
      optimizerName = optimizerPluginName(
        angularVersion,
        sourcemap,
        thirdPartySourcemaps,
        jit,
        exclude,
      )
      return {
        optimizeDeps: {
          rolldownOptions: {
            transform: {
              define: {
                ngJitMode: jit ? 'true' : 'false',
                ngI18nClosureMode: 'false',
                ...(command === 'serve' ? {} : { ngDevMode: 'false' }),
                ...definedByUser(
                  userConfig,
                  userConfig.optimizeDeps?.rolldownOptions?.transform?.define,
                ),
              },
            },
            plugins: [
              {
                name: optimizerName,
                // A transform, not a load hook: it also runs when another
                // optimizer plugin's load hook returned the file.
                transform: {
                  filter: {
                    id: /\.[cm]?js$/,
                    code: LINKER_TOKENS,
                  },
                  async handler(code: string, id: string) {
                    // Skip @angular/compiler and @angular/core
                    if (SKIP_REGEX.test(id)) {
                      return
                    }

                    // Quick check: skip files with nothing to link
                    if (!LINKER_TOKENS.some((token) => code.includes(token))) {
                      return
                    }

                    // Skip packages in the `exclude` option. Checked last: a
                    // name match reads package.json files, which only files to
                    // link need. Not `optimizeDeps.exclude`: a file it matches
                    // that is prebundled anyway (`parent > child` in
                    // `optimizeDeps.include`, a Yarn cache name prefix) was
                    // linked when served, and the transform hook leaves
                    // prebundled files to this hook.
                    if (isLinkerExcluded(id)) {
                      return
                    }

                    const result = await linkCode(code, id, angularVersion, wantsMap(id), jit)

                    const error = linkErrorMessage(result.errors)
                    if (error) this.error(error)

                    if (!result.linked) {
                      return
                    }

                    return result.map ? { code: result.code, map: result.map } : result.code
                  },
                },
              },
            ],
          },
        },
      }
    },

    // Outside Vite, which has called `config` before.
    options({ cwd }) {
      if (optimizerName === undefined && typeof angularVersionOption === 'function') {
        angularVersion = angularVersionOption(resolve(cwd ?? '.'))
      }
    },

    configureServer(server) {
      devServer = server
      lookups.clear()
      watched.clear()
      // Only the `exclude` option reads package.json names.
      if (exclude.length === 0) return
      server.watcher.on('all', (event, path) => onPackageJsonEvent(server, event, path))
    },

    // `vite build --watch`: a package.json written or changed since the last
    // build (`ng-packagr --watch` writes the FESM before it) can change which
    // package a file is in. The build does not watch it, but it watches the
    // FESM it bundles. (The dev server watches the package.json files itself.)
    watchChange(id) {
      if (/[\\/]package\.json$/.test(id) || JS_EXT_REGEX.test(id)) packageNames.clear()
    },

    transform: {
      filter: {
        id: JS_EXT_REGEX,
        code: LINKER_TOKENS,
      },
      async handler(code, id) {
        // Quick check: skip files with nothing to link
        if (!LINKER_TOKENS.some((token) => code.includes(token))) {
          return
        }

        // Only the dev server honours `optimizeDeps.exclude` (#210), by node_modules
        // or Yarn cache path, with each environment's own list: the top-level one
        // is the client's. Builds link every package, like the Angular CLI
        // (@angular/build src/tools/javascript-transformer/javascript-transformer.ts
        // `requiresLinking` checks no exclude list). The `exclude` option applies
        // everywhere.
        const env = this.environment
        // A prebundled dependency (`cacheDir/deps*/…`), in an environment whose
        // optimizer ran the dependency optimizer transform above.
        if (
          env?.mode === 'dev' &&
          env.depsOptimizer?.isOptimizedDepFile(id) &&
          optimizerLinks(env)
        ) {
          return
        }

        // A library build publishes partial declarations, and ng-packagr never
        // links: keep bundled workspace code as it is (node_modules code is
        // linked, as before).
        if (partial && env?.mode !== 'dev' && !NODE_MODULES_REGEX.test(id)) {
          return
        }

        // Precise extension check (covers .js, .mjs, .cjs with optional ?v=… query)
        if (!JS_EXT_REGEX.test(id)) {
          return
        }

        // Skip packages that don't need linking
        if (SKIP_REGEX.test(id)) {
          return
        }

        if (
          env?.mode === 'dev' &&
          createExcludeFilter(env.config.optimizeDeps?.exclude ?? [])(id)
        ) {
          return
        }

        // Last, as it may read package.json files.
        const server = env?.mode === 'dev' ? devServer : undefined
        const track =
          server &&
          ((lookup: PackageNameLookup) =>
            trackLookup(server, id.replace(POSTFIX_REGEX, ''), lookup))
        if (isLinkerExcluded(id, track)) {
          return
        }

        const result = await linkCode(
          code,
          id,
          angularVersion,
          wantsMap(id) && readsSourcemap(this),
          jit,
        )

        const error = linkErrorMessage(result.errors)
        if (error) this.error(error)

        if (!result.linked) {
          return
        }

        return {
          code: result.code,
          map: result.map,
        }
      },
    },
  }
}
