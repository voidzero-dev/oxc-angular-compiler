import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'

import { transformForBrowser } from '#binding'
import type { DevEnvironment, Logger, Plugin, UserConfig } from 'vite'

// Scripts, with an optional Vite query string (`?v=…`). `.cjs` only for package
// files in builds: an app's `.cjs` is left out.
const SCRIPT_REGEX = /\.(?:[jt]sx?|m[jt]s|cjs)(?:\?.*)?$/
const JSX_EXT_REGEX = /\.[jt]sx$/
const SCRIPT_EXT_REGEX = /\.m?[jt]s$/
const NODE_MODULES_REGEX = /(?:^|[\\/])node_modules[\\/]/
/** Vite's `cleanUrl`: the file path of a module id, without `?query` or `#hash`. */
const POSTFIX_REGEX = /[?#].*$/
const ASYNC_REGEX = /\basync\b/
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
 * that optimizer's output alone).
 *
 * Helpers are imported from `@oxc-project/runtime`, which Vite and Rolldown
 * resolve themselves. Server transforms are left native.
 */
export function asyncDownlevelPlugin({
  zoneless,
  sourcemap,
}: {
  zoneless: boolean | undefined
  sourcemap: boolean
}): Plugin {
  // Decided once, in `config`: the optimizer plugin's name depends on it.
  let downlevelAsync = false
  let optimizerName: string | undefined
  let logger: Logger | undefined
  const packageTypes = createPackageTypeResolver()
  // Package files that failed to parse, warned about once.
  const warned = new Set<string>()

  // Whether this environment's dependency optimizer runs the plugin that
  // `config` adds (the client's). By name, as Vite may clone an environment's
  // options.
  const optimizerDownlevels = (environment: DevEnvironment) => {
    const hasOptimizerPlugin = (option: unknown): boolean =>
      Array.isArray(option)
        ? option.some(hasOptimizerPlugin)
        : typeof option === 'object' &&
          option !== null &&
          'name' in option &&
          option.name === optimizerName
    return (
      optimizerName !== undefined &&
      hasOptimizerPlugin(environment.config.optimizeDeps.rolldownOptions?.plugins)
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
    // After TypeScript is stripped, and after Vitest hoists `vi.mock()`: downleveled
    // earlier, an async mock factory becomes an eager `_asyncToGenerator(...)` call
    // that the hoisting would move above the helper's import. A plugin-level
    // `post`, not a hook-level one, so it still runs before `vite:import-analysis`,
    // which resolves the helper imports for the dev server.
    enforce: 'post',
    config(userConfig) {
      downlevelAsync = !(zoneless ?? !isZoneJsInstalled(viteRoot(userConfig)))
      // Zoneless: no optimizer plugin, so the deps hash stays what it was.
      if (!downlevelAsync) {
        optimizerName = undefined
        return
      }
      optimizerName = optimizerPluginName(sourcemap)
      return {
        optimizeDeps: {
          rolldownOptions: {
            plugins: [
              {
                name: optimizerName,
                buildStart() {
                  packageTypes.clear()
                },
                // A transform, not a load hook: it also runs when another
                // optimizer plugin's load hook returned the file.
                transform: {
                  filter: { id: /\.[cm]?js$/, code: ASYNC_REGEX },
                  handler(code: string, id: string) {
                    if (id.startsWith('\0')) return
                    // The optimizer logs nothing (`logLevel: 'silent'`): Vite's logger.
                    return downlevelPackageFile(code, id, true, (message) => logger?.warn(message))
                  },
                },
              },
            ],
          },
        },
      }
    },
    configResolved(config) {
      logger = config.logger
    },
    buildStart() {
      packageTypes.clear()
    },
    transform: {
      filter: {
        id: SCRIPT_REGEX,
        code: ASYNC_REGEX,
      },
      async handler(code, id, options) {
        if (!downlevelAsync || options?.ssr) return

        const env = this.environment
        const dev = env?.mode === 'dev'
        // A prebundled dependency.
        const optimized = dev && !!env.depsOptimizer?.isOptimizedDepFile(id)
        // Already downleveled by this environment's optimizer.
        if (optimized && optimizerDownlevels(env)) return

        const path = id.replace(POSTFIX_REGEX, '')
        // Another environment's prebundled files are package files too, wherever
        // `cacheDir` is.
        if (NODE_MODULES_REGEX.test(path) || optimized) {
          const bundled = env?.config.isBundled ?? true
          // JavaScript only: TypeScript there is already stripped, and must not be
          // read as TypeScript again. `.cjs` only when bundled.
          if (!(bundled ? /\.[cm]?js$/ : /\.m?js$/).test(path)) return
          return downlevelPackageFile(code, path, bundled, (message) => this.warn(message))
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
          sourcemap,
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
 * hash), so what changes the output is in it: the plugin is only there when
 * downleveling, and `+map` when it returns source maps.
 */
function optimizerPluginName(sourcemap: boolean): string {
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

/**
 * Without an explicit `zoneless`, an app that has zone.js installed is taken to use it. Looked up
 * in `node_modules` rather than with `require.resolve`, which also follows `NODE_PATH` (set by
 * pnpm to its hoisted store).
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
