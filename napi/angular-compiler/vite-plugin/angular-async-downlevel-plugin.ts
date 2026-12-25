import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'

import { transformForBrowser } from '#binding'
import type { DevEnvironment, Logger, Plugin, Rolldown, UserConfig } from 'vite'

import { readsSourcemap } from './utils/sourcemap.js'

// Scripts, with an optional Vite query string (`?v=…`). `.cjs` only for package
// files in builds: an app's `.cjs` is left out.
const SCRIPT_REGEX = /\.(?:[jt]sx?|m[jt]s|cjs)(?:\?.*)?$/
const JSX_EXT_REGEX = /\.[jt]sx$/
const SCRIPT_EXT_REGEX = /\.m?[jt]s$/
const NODE_MODULES_REGEX = /(?:^|[\\/])node_modules[\\/]/
/** Vite's `cleanUrl`: the file path of a module id, without `?query` or `#hash`. */
const POSTFIX_REGEX = /[?#].*$/
const ASYNC_REGEX = /\basync\b/
/** Vite's query for a classic worker's entry (`workerFileRE` in Vite). */
const CLASSIC_WORKER_REGEX = /[?&]worker_file&type=classic(?:&|$)/
/**
 * Native async syntax: `async` before a function, an arrow's parameters or a
 * method name, or `await` (also `for await` and top-level `await`). A cheap
 * gate: a match may be no syntax (a string, a comment), but no syntax is
 * missed. Not matched: a word in an identifier (`_asyncToGenerator`), a property
 * (`x.async`), a quoted `"async"`, or `async as` in an import or export list.
 */
const NATIVE_ASYNC_REGEX =
  /(?<![\w$#"'`])(?<!(?:^|[^.])\.)(?:async(?:\s*[(*[#"'`]|\s+(?!as\s+[\w$])[\p{ID_Start}$_\d\\])|await(?![\w$]))/u
const HELPER_PREFIX = '@oxc-project/runtime/helpers/'

/** Base name of the dependency optimizer plugin: see `optimizerPluginName`. */
const OPTIMIZER_PLUGIN = '@oxc-angular/async-downlevel'

/**
 * Downlevels `async` functions, async generators and `for await` to generators in
 * application code and its dependencies when the app runs zone.js, as the Angular
 * CLI does (esbuild `supported: { 'async-await': false }`, which esbuild applies to
 * every file it bundles, unless the app is zoneless).
 * zone.js cannot patch native `await`, so without this `fakeAsync`/`tick()`
 * cannot drive code that awaits, and change detection after an `await` is not
 * triggered by a zone task.
 *
 * Dependencies are downleveled in builds, in dev when they are served as they
 * are, and inside the client's dependency optimizer for prebundled ones (a
 * Rolldown transform the `config` hook adds; the served transform then leaves
 * that optimizer's output alone, unless native async is left in it).
 *
 * Also on the server, where a page waits for the zone's tasks: after a native
 * `await`, `setTimeout` would run outside of the Angular zone, and the page would
 * be sent without what it leads to.
 *
 * Helpers are imported from `@oxc-project/runtime`, which Vite and Rolldown
 * resolve themselves. The build of a library (`partial`) is left native: the one
 * of the app that uses it knows whether it runs zone.js.
 */
export function asyncDownlevelPlugin({
  zoneless,
  sourcemap,
  partial,
}: {
  zoneless: boolean | undefined
  sourcemap: boolean
  partial: boolean
}): Plugin {
  // Decided in `config`, then again in `configResolved` from the final root,
  // which every hook then uses.
  let downlevelAsync = false
  let logger: Logger | undefined
  const decide = (root: string) => usesZoneJs(zoneless, root)
  const packageTypes = createPackageTypeResolver()
  // Package files that failed to parse, warned about once.
  const warned = new Set<string>()

  // The client's dependency optimizer plugin, added by `config` whatever the
  // mode, and named after the final decision in `configResolved`: Vite reads
  // the names into the deps hash after that hook. It does nothing when zoneless.
  const optimizerPlugin = {
    name: optimizerPluginName(false, sourcemap),
    buildStart() {
      packageTypes.clear()
    },
    // A transform, not a load hook: it also runs when another optimizer
    // plugin's load hook returned the file.
    transform: {
      filter: { id: /\.[cm]?js$/, code: ASYNC_REGEX },
      handler(code: string, id: string) {
        if (!downlevelAsync || id.startsWith('\0')) return
        // The optimizer logs nothing (`logLevel: 'silent'`): Vite's logger.
        return downlevelPackageFile(code, id, true, sourcemap, (message) => logger?.warn(message))
      },
    },
  } satisfies Rolldown.Plugin

  // Whether this environment's dependency optimizer runs that plugin,
  // downleveling (the client's). By name, as Vite may clone an environment's
  // options.
  const optimizerDownlevels = (environment: DevEnvironment) => {
    const hasOptimizerPlugin = (option: unknown): boolean =>
      Array.isArray(option)
        ? option.some(hasOptimizerPlugin)
        : typeof option === 'object' &&
          option !== null &&
          'name' in option &&
          option.name === optimizerPluginName(true, sourcemap)
    return (
      downlevelAsync && hasOptimizerPlugin(environment.config.optimizeDeps.rolldownOptions?.plugins)
    )
  }

  /**
   * A package file: left as it is (`undefined`) when it has nothing to
   * downlevel, or when it does not parse (a bundler may still accept it), with
   * a warning.
   */
  async function downlevelPackageFile(
    code: string,
    path: string,
    bundled: boolean,
    sourcemap: boolean,
    warn: (message: string) => void,
  ) {
    let errors: string | undefined
    for (const filename of packageFilenames(path, bundled, packageTypes.lookup)) {
      const result = await transformForBrowser(code, filename, { downlevelAsync: true, sourcemap })
      if (result.errors.length > 0) {
        errors ??= result.errors.map((error) => error.message).join('\n')
        continue
      }
      // Every downleveled construct needs a helper: without a new one, nothing
      // changed but the printing.
      if (countHelpers(result.code) <= countHelpers(code)) return
      // No map: positions changed, so not `null` ("unchanged").
      return { code: result.code, map: result.map ?? { mappings: '' } }
    }
    if (errors !== undefined && !warned.has(path)) {
      warned.add(path)
      warn(`async is left native in ${path}, which could not be parsed:\n${errors}`)
    }
    return undefined
  }

  return {
    name: '@oxc-angular/vite-downlevel-async',
    apply: partial ? 'serve' : undefined,
    // After TypeScript is stripped, and after Vitest hoists `vi.mock()`: downleveled
    // earlier, an async mock factory becomes an eager `_asyncToGenerator(...)` call
    // that the hoisting would move above the helper's import. A plugin-level
    // `post`, not a hook-level one, so it still runs before `vite:import-analysis`,
    // which resolves the helper imports for the dev server.
    enforce: 'post',
    config(userConfig) {
      // A first decision: a later plugin's `config` hook may still change the root.
      downlevelAsync = decide(viteRoot(userConfig))
      optimizerPlugin.name = optimizerPluginName(downlevelAsync, sourcemap)
      return { optimizeDeps: { rolldownOptions: { plugins: [optimizerPlugin] } } }
    },
    configResolved(config) {
      logger = config.logger
      // The final decision, from the root Vite resolved. The resolved config
      // holds the same plugin object, so the deps hash reads this name.
      downlevelAsync = decide(config.root)
      optimizerPlugin.name = optimizerPluginName(downlevelAsync, sourcemap)
    },
    buildStart() {
      packageTypes.clear()
    },
    transform: {
      filter: {
        id: SCRIPT_REGEX,
        code: ASYNC_REGEX,
      },
      async handler(code, id) {
        if (!downlevelAsync) return

        const env = this.environment
        const dev = env?.mode === 'dev'
        // A prebundled dependency.
        const optimized = dev && !!env.depsOptimizer?.isOptimizedDepFile(id)
        // Already downleveled by this environment's optimizer, unless native
        // async is left: TypeScript, which Rolldown strips after the plugin's
        // transform, keeps it.
        if (optimized && optimizerDownlevels(env) && !NATIVE_ASYNC_REGEX.test(code)) return

        // A classic worker (`new Worker(url)` without `type: 'module'`): the browser
        // runs it as a script, which cannot import the helpers.
        if (CLASSIC_WORKER_REGEX.test(id)) return

        const map = sourcemap && readsSourcemap(this)
        const path = id.replace(POSTFIX_REGEX, '')
        // Another environment's prebundled files are package files too, wherever
        // `cacheDir` is.
        if (NODE_MODULES_REGEX.test(path) || optimized) {
          const bundled = env?.config.isBundled ?? true
          // JavaScript only: TypeScript there is already stripped, and must not be
          // read as TypeScript again. `.cjs` only when bundled.
          if (!(bundled ? /\.[cm]?js$/ : /\.m?js$/).test(path)) return
          return downlevelPackageFile(code, path, bundled, map, (message) => this.warn(message))
        }
        // In the app, modules with a query are not scripts of the app.
        if (path !== id || path.endsWith('.cjs')) return

        // The code is JavaScript by now: name it so, or it would be stripped as
        // TypeScript a second time, under Angular's class-field semantics. `.mjs`,
        // because Vite serves it as a module: as `.js`, a file without `import` or
        // `export` would get its helpers through `require()`. `.jsx` keeps parsing
        // JSX that Vite was told to preserve.
        const filename = JSX_EXT_REGEX.test(id)
          ? id.replace(JSX_EXT_REGEX, '.jsx')
          : id.replace(SCRIPT_EXT_REGEX, '.mjs')
        const result = await transformForBrowser(code, filename, {
          downlevelAsync: true,
          sourcemap: map,
        })
        if (result.errors.length > 0) {
          this.error(result.errors.map((error) => error.message).join('\n'))
        }
        return { code: result.code, map: result.map ?? null }
      },
    },
  }
}

/**
 * Name of the dependency optimizer plugin. Vite hashes the names of
 * `optimizeDeps.rolldownOptions.plugins` into the deps cache key (and the `?v=`
 * hash), so what changes the output is in it: `@zoneless` when it does nothing,
 * and `+map` when it returns source maps.
 */
function optimizerPluginName(downlevelAsync: boolean, sourcemap: boolean): string {
  if (!downlevelAsync) return `${OPTIMIZER_PLUGIN}@zoneless`
  return `${OPTIMIZER_PLUGIN}${sourcemap ? '+map' : ''}`
}

/**
 * The names to parse a package file under, tried in order until one parses:
 * - Served as it is (unbundled dev): an ES module (`.mjs`), as the browser loads it.
 * - Bundled: `.mjs` and `.cjs` as they are; `.js` as `.mjs` in a `"type": "module"`
 *   package, otherwise as `.js` (oxc tells an ES module from a script, which gets
 *   its helpers through `require()`), then as `.cjs` (CommonJS, which may
 *   `return` at the top level).
 */
function packageFilenames(
  path: string,
  bundled: boolean,
  packageType: (dir: string) => string | undefined,
): string[] {
  if (!bundled) return [path.replace(/\.m?js$/, '.mjs')]
  if (!path.endsWith('.js')) return [path]
  if (packageType(dirname(path)) === 'module') return [path.replace(/\.js$/, '.mjs')]
  return [path, path.replace(/\.js$/, '.cjs')]
}

function countHelpers(code: string): number {
  return code.split(HELPER_PREFIX).length - 1
}

/**
 * The `type` of the nearest `package.json` above a directory (as Node reads
 * it), cached per directory.
 */
function createPackageTypeResolver(): {
  lookup: (dir: string) => string | undefined
  clear: () => void
} {
  const cache = new Map<string, string | undefined>()
  function lookup(dir: string): string | undefined {
    if (cache.has(dir)) return cache.get(dir)
    let type: string | undefined
    const pkgPath = join(dir, 'package.json')
    if (existsSync(pkgPath)) {
      try {
        const raw = readFileSync(pkgPath, 'utf-8')
        const value: unknown = JSON.parse(raw.charCodeAt(0) === 0xfeff ? raw.slice(1) : raw).type
        type = typeof value === 'string' ? value : undefined
      } catch {
        type = undefined
      }
    } else if (dirname(dir) !== dir) {
      type = lookup(dirname(dir))
    }
    cache.set(dir, type)
    return type
  }
  return { lookup, clear: () => cache.clear() }
}

/** The root Vite resolves the config with (`resolveConfig`). */
function viteRoot(userConfig: UserConfig): string {
  const root = userConfig.root ? resolve(userConfig.root) : process.cwd()
  if (userConfig.resolve?.preserveSymlinks) return root
  try {
    return realpathSync.native(root)
  } catch {
    return root
  }
}

/** Without an explicit `zoneless`, an app that has zone.js installed is taken to use it. */
export function usesZoneJs(zoneless: boolean | undefined, root: string): boolean {
  return !(zoneless ?? !isZoneJsInstalled(root))
}

/**
 * Looked up in `node_modules` rather than with `require.resolve`, which also follows `NODE_PATH`
 * (set by pnpm to its hoisted store).
 */
function isZoneJsInstalled(root: string): boolean {
  if (process.versions['pnp']) {
    try {
      createRequire(join(root, 'package.json')).resolve('zone.js/package.json')
      return true
    } catch {
      return false
    }
  }
  for (let dir = root; ; dir = dirname(dir)) {
    if (existsSync(join(dir, 'node_modules/zone.js/package.json'))) return true
    if (dirname(dir) === dir) return false
  }
}
