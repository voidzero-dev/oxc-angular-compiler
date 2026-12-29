import { existsSync } from 'node:fs'
import { dirname, join } from 'node:path'

import { optimizeAngularPackage } from '#binding'
import { createFilter, type Plugin } from 'vite'

import { isServerEnvironment } from './angular-server-plugin.js'
import { definedByUser } from './utils/angular-defines.js'
import { readPackageJson } from './utils/package-json.js'
import { readsSourcemap } from './utils/sourcemap.js'

type SideEffectsFilter = (id: string) => boolean

/**
 * Reads `sideEffects` from a file's nearest `package.json` and matches it like esbuild does for
 * the Angular CLI: a value that is not a boolean or an array counts as having side effects, and a
 * pattern with a slash only matches from the package root. Vite 8 builds (rolldown) differ on both.
 */
function createSideEffectsResolver(): SideEffectsFilter {
  const cache = new Map<string, SideEffectsFilter>()

  function filterForDir(dir: string): SideEffectsFilter {
    let filter = cache.get(dir)
    if (filter) {
      return filter
    }
    const pkgPath = join(dir, 'package.json')
    if (existsSync(pkgPath)) {
      // A package.json we cannot read is treated as having side effects.
      const sideEffects = readPackageJson(pkgPath)?.sideEffects
      if (typeof sideEffects === 'boolean') {
        filter = () => sideEffects
      } else if (Array.isArray(sideEffects)) {
        const patterns = sideEffects.filter((pattern) => typeof pattern === 'string')
        filter =
          patterns.length === 0
            ? () => false
            : createFilter(
                patterns.map((pattern: string) =>
                  pattern.includes('/') ? pattern : `**/${pattern}`,
                ),
                null,
                { resolve: dir },
              )
      } else {
        filter = () => true
      }
    } else {
      const parent = dirname(dir)
      filter = parent === dir ? () => true : filterForDir(parent)
    }
    cache.set(dir, filter)
    return filter
  }

  return (id) => filterForDir(dirname(id))(id)
}

/** A file of an `@angular/*` package. */
const ANGULAR_PACKAGE_REGEX = /[\\/]node_modules[\\/]@angular[\\/]/

/** A script, compiled to JavaScript by the time the optimizer's `transform` gets it. */
const SCRIPT_REGEX = /\.[cm]?[jt]sx?(?:\?|$)/

/**
 * What the code of a file has to contain for the optimizer to change it, unless it is of an
 * `@angular/*` package: `ADVANCED_OPTIMIZATION_TOKENS` and `DECORATOR_TOKENS` of the Angular CLI's
 * `JavaScriptTransformer`.
 */
const OPTIMIZER_TOKENS_REGEX =
  /ɵ|InjectionToken|INJECTOR_KEY|ctorParameters|decorators|propDecorators|__decorate|__esDecorate/

/**
 * A script that has one of the tokens or is of an `@angular/*` package, so that no other module
 * comes to JavaScript. It takes Rolldown's filter expressions, as `id` and `code` of a filter
 * object must both match. Vite's types only have the object, but a build leaves the filter to
 * Rolldown.
 */
const OPTIMIZER_FILTER: object = [
  {
    kind: 'include',
    expr: {
      kind: 'and',
      args: [
        { kind: 'id', pattern: SCRIPT_REGEX, params: {} },
        {
          kind: 'or',
          args: [
            { kind: 'code', pattern: OPTIMIZER_TOKENS_REGEX },
            { kind: 'id', pattern: ANGULAR_PACKAGE_REGEX, params: {} },
          ],
        },
      ],
    },
  },
]

/**
 * Build optimizer plugin for Angular production builds.
 *
 * This plugin:
 * 1. Sets up Angular-specific build defines (ngDevMode, ngJitMode, etc.), unless the config of the
 *    user has them
 * 2. Applies the Angular build optimizer to every script that has something for it: the
 *    application's compiled code, its libraries and the `@angular/*` packages. Not with `jit`,
 *    which needs the metadata the optimizer removes (the CLI's `advancedOptimizations` need
 *    `aot`, too)
 *
 * The optimizer enables better tree-shaking by:
 * - Removing Angular metadata calls (ɵsetClassMetadata, etc.)
 * - Wrapping static fields in pure IIFEs
 * - Adding /* @__PURE__ *\/ annotations to top-level `new InjectionToken()` expressions, and to
 *   all top-level calls of side-effect-free `@angular/*` packages
 * - Optimizing TypeScript enum patterns
 */
export function buildOptimizerPlugin({
  jit,
  sourcemap,
  thirdPartySourcemaps,
}: {
  jit: boolean
  sourcemap: boolean
  thirdPartySourcemaps: boolean
}): Plugin {
  let isProd = false
  // What the hook `config` added to the defines.
  let ownDefines: string[] = []
  // The environments whose `ngServerMode` is not from the user.
  const ownServerMode = new Set<string>()
  const hasSideEffects = createSideEffectsResolver()

  return {
    name: '@oxc-angular/vite-optimizer',
    apply: 'build',
    config(userConfig) {
      isProd = userConfig.mode === 'production' || process.env['NODE_ENV'] === 'production'

      if (isProd) {
        const defines = {
          ngJitMode: jit ? 'true' : 'false',
          ngI18nClosureMode: 'false',
          ngDevMode: 'false',
        }
        const byUser = definedByUser(userConfig)
        ownDefines = Object.keys(defines).filter((name) => !(name in byUser))
        const { oxc } = userConfig
        return {
          define: { ...defines, ...byUser },
          oxc: { define: { ...defines, ...definedByUser(userConfig, (oxc || {}).define) } },
        }
      }

      return undefined
    },
    // `ngServerMode` is set per environment: one config can build the browser
    // and the server bundles (`vite build --app`, `builder.buildApp`), and
    // `vite build --ssr` builds the `ssr` environment. Like the Angular CLI, a
    // server bundle gets `true` (from `serverEnvironmentPlugin`) and a production
    // browser bundle `false`.
    configEnvironment(name, config) {
      if (isProd && !isServerEnvironment(name, config)) {
        if (config.define?.ngServerMode === undefined) ownServerMode.add(name)
        return { define: { ngServerMode: 'false' } }
      }
      return undefined
    },
    // Until here, `NODE_ENV` is `production` in each build that sets none. Then Vite reads the
    // `NODE_ENV=development` of an `.env` file, for a build with a mode such as `development`.
    configResolved(config) {
      if (!isProd || config.mode === 'production' || config.isProduction !== false) return
      isProd = false
      const environments = Object.entries(config.environments)
      const places = [config, config.oxc || {}, ...environments.map(([, it]) => it)]
      for (const { define } of places) {
        for (const name of ownDefines) delete define?.[name]
      }
      for (const [name, { define }] of environments) {
        if (ownServerMode.has(name)) delete define?.ngServerMode
      }
    },
    transform: {
      filter: OPTIMIZER_FILTER,
      async handler(code, id) {
        // Only optimize in production builds
        if (!isProd || jit) {
          return
        }

        try {
          const sideEffectFree = !hasSideEffects(id.replace(/[?#].*$/, ''))
          const result = await optimizeAngularPackage(code, id, {
            // Like the Angular CLI (and the linker before it): maps for code outside
            // node_modules (the application, a workspace library), node_modules only with
            // `thirdPartySourcemaps`. A `null` map would drop the linker's.
            sourcemap:
              sourcemap &&
              (thirdPartySourcemaps || !/[\\/]node_modules[\\/]/.test(id)) &&
              readsSourcemap(this),
            elideMetadata: true,
            wrapStaticMembers: true,
            wrapDecorators: sideEffectFree,
            // Like the Angular CLI, only add pure annotations to all top-level calls in `@angular/*`
            // packages that declare themselves side-effect-free.
            markPure: sideEffectFree && ANGULAR_PACKAGE_REGEX.test(id),
            markInjectionTokens: true,
            adjustEnums: true,
          })
          if (result.code === code) {
            return
          }

          return {
            code: result.code,
            map: result.map ?? null,
          }
        } catch (e) {
          // If optimization fails, return the original code
          console.warn(`[angular-optimizer] Failed to optimize ${id}:`, e)
          return undefined
        }
      },
    },
  }
}
