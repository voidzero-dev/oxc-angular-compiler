import { resolve } from 'node:path'

import { linkAngularPackage, type AngularVersion, type LinkResult } from '#binding'
import type { Plugin, ResolvedConfig } from 'vite'

import { describeDiagnostic } from './utils/diagnostic.js'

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
 * Uses OXC's native Rust-based linker for fast, zero-dependency linking of all
 * declaration types including ɵɵngDeclareComponent (with full template compilation).
 *
 * This plugin works in two phases:
 * 1. During dependency optimization (Rolldown pre-bundling) via a Rolldown load plugin
 * 2. During Vite's transform pipeline for library JavaScript that is not
 *    prebundled, including workspace libraries resolved outside node_modules
 *
 * In dev, the linker skips packages in that environment's `optimizeDeps.exclude`;
 * builds link every package. The skip matches a package by its node_modules or
 * Yarn cache path, so a workspace library resolved to its real path is not
 * matched by name.
 */

// No `ɵɵ` prefix: minifiers may write it as `\u0275` escapes.
const LINKER_DECLARATION_PREFIX = 'ngDeclare'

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

/**
 * Returns an exclude filter that returns `true` if the file should be
 * completely skipped by the linker because its package is listed in
 * `optimizeDeps.exclude`.
 *
 * Supports:
 * - Classic node_modules paths (npm / pnpm / Yarn with nodeLinker: node-modules)
 * - Yarn PnP cache paths (default Yarn Berry behaviour with .zip files)
 */
function createExcludeFilter(exclude: readonly string[]): (id: string) => boolean {
  return (id: string): boolean => {
    if (exclude.length === 0) return false

    // Normalize path separators to forward slashes for easier matching
    const normalizedId = id.replace(/\\/g, '/')

    return exclude.some((ex) => {
      // Allows the wildcard to specify any subpackage like primeng/*
      // Not often used but valid.
      const pkg = ex.endsWith('/*') ? ex.slice(0, -2) : ex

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
): Promise<{ code: string; map: string | null; linked: boolean; errors: LinkResult['errors'] }> {
  const result = await linkAngularPackage(code, id, { angularVersion, sourcemap })
  return {
    code: result.linked ? result.code : code,
    map: result.map ?? null,
    linked: result.linked,
    errors: result.errors,
  }
}

/**
 * The message to fail the build with when a declaration cannot be linked, as Angular's linker
 * throws for a component whose template has errors. `undefined` when there is none.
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
}

/**
 * Name of the dependency optimizer plugin. Vite hashes the names of
 * `optimizeDeps.rolldownOptions.plugins`, not their options, into the optimizer
 * cache key, so the version is part of the name: changing `angularVersion`
 * re-links prebundled deps instead of reusing ones linked for another version.
 * The source map options change what the load hook returns, so they add a
 * suffix: `+map` when node_modules files get maps too, `+map-local` when only
 * files outside node_modules do, none when `sourcemap` is off.
 */
function optimizerPluginName(
  angularVersion: AngularVersion | undefined,
  sourcemap: boolean,
  thirdPartySourcemaps: boolean,
): string {
  const map = !sourcemap ? '' : thirdPartySourcemaps ? '+map' : '+map-local'
  if (!angularVersion) return `angular-linker${map}`
  const { major, minor, patch, prerelease } = angularVersion
  return `angular-linker@${major}.${minor}.${patch}${prerelease != null ? `-${prerelease}` : ''}${map}`
}

export function angularLinkerPlugin({
  angularVersion: angularVersionOption,
  sourcemap = false,
  thirdPartySourcemaps = false,
  partial = false,
}: AngularLinkerPluginOptions = {}): Plugin {
  let optimizeDepsExclude: readonly string[] = []
  // Like the Angular CLI (@angular/build javascript-transformer): maps for code
  // outside node_modules, and for node_modules only with `thirdPartySourcemaps`.
  const wantsMap = (id: string) =>
    sourcemap && (thirdPartySourcemaps || !NODE_MODULES_REGEX.test(id))
  // Recomputed for the config's root in `config`.
  let angularVersion =
    typeof angularVersionOption === 'function'
      ? angularVersionOption(process.cwd())
      : angularVersionOption

  return {
    name: '@oxc-angular/vite-linker',

    configResolved(config: ResolvedConfig) {
      // The client's list, for the optimizer load hook (it only prebundles the client).
      optimizeDepsExclude = config.optimizeDeps?.exclude ?? []
    },

    config(userConfig, { command }) {
      if (typeof angularVersionOption === 'function') {
        // The root Vite resolves the config with (`resolveConfig`).
        angularVersion = angularVersionOption(
          userConfig.root ? resolve(userConfig.root) : process.cwd(),
        )
      }
      return {
        optimizeDeps: {
          rolldownOptions: {
            transform: {
              define: {
                ngJitMode: 'false',
                ngI18nClosureMode: 'false',
                ...(command === 'serve' ? {} : { ngDevMode: 'false' }),
              },
            },
            plugins: [
              {
                name: optimizerPluginName(angularVersion, sourcemap, thirdPartySourcemaps),
                load: {
                  filter: {
                    id: /\.[cm]?js$/,
                  },
                  async handler(id: string) {
                    // early skip for packages in optimizeDeps.exclude
                    if (createExcludeFilter(optimizeDepsExclude)(id)) return

                    // Skip @angular/compiler and @angular/core
                    if (SKIP_REGEX.test(id)) {
                      return
                    }

                    const code = await this.fs.readFile(id, {
                      encoding: 'utf8',
                    })

                    // Quick check: skip files without partial declarations
                    if (!code.includes(LINKER_DECLARATION_PREFIX)) {
                      return
                    }

                    const result = await linkCode(code, id, angularVersion, wantsMap(id))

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

    transform: {
      filter: {
        id: JS_EXT_REGEX,
        code: LINKER_DECLARATION_PREFIX,
      },
      async handler(code, id) {
        // Quick check: skip files without partial declarations
        if (!code.includes(LINKER_DECLARATION_PREFIX)) {
          return
        }

        // Only the dev server honours `optimizeDeps.exclude` (#210), with each
        // environment's own list: the top-level one is the client's. Builds link
        // every package, like the Angular CLI (@angular/build
        // src/tools/javascript-transformer/javascript-transformer.ts `requiresLinking`
        // checks no exclude list).
        const env = this.environment
        // A library build publishes partial declarations, and ng-packagr never
        // links: keep bundled workspace code as it is (node_modules code is
        // linked, as before).
        if (partial && env?.mode !== 'dev' && !NODE_MODULES_REGEX.test(id)) {
          return
        }
        if (
          env?.mode === 'dev' &&
          createExcludeFilter(env.config.optimizeDeps?.exclude ?? [])(id)
        ) {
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

        const result = await linkCode(code, id, angularVersion, wantsMap(id))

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
