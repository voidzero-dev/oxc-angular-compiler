import { realpathSync } from 'node:fs'
import { basename, dirname, join } from 'node:path'

import type { Plugin } from 'vite'
import { normalizePath } from 'vite'

/**
 * Applies `fileReplacements` to every module, as the Angular CLI does: a module
 * that resolves to a replaced file resolves to its replacement instead, so the
 * replacement's own code is bundled and its relative imports and resources are
 * read from where it lives (`@angular/build` rewrites TypeScript module
 * resolution and loads JavaScript from the replacement).
 *
 * Done at resolution, not in `transform`: most replaced files
 * (`environment.ts`) have no Angular decorator, so the Angular transform never
 * sees them.
 *
 * Not applied in builds that emit declarations (tsdown `dts`,
 * rolldown-plugin-dts, vite-plugin-dts): their generators resolve imports
 * themselves, so the `.d.ts` files would still describe the original files.
 * Both JS and types then come from the original files. The Angular CLI has no
 * `fileReplacements` for libraries either (only its application builders do).
 */
export function fileReplacementsPlugin(
  replacements: Record<string, string>,
): FileReplacementsPlugin {
  // Keyed the way Vite writes ids: real paths, unless `resolve.preserveSymlinks`.
  // So a `workspaceRoot` reached through a symlink (macOS `/tmp`) still
  // matches, and the replacement gets the id Vite gives it when it is imported
  // directly (one module, not two). Built on first use, once files exist.
  const byPath = new Map<boolean, Map<string, string>>()
  const replacementsFor = (preserveSymlinks: boolean) => {
    let map = byPath.get(preserveSymlinks)
    if (!map) {
      const toId = (path: string) => normalizePath(preserveSymlinks ? path : realPath(path))
      map = new Map()
      for (const [from, to] of Object.entries(replacements)) {
        const id = toId(to)
        map.set(toId(from), id)
        // Also as written (through `workspaceRoot`), for an earlier resolver
        // that returns that spelling without asking Vite's resolver.
        map.set(normalizePath(from), id)
      }
      byPath.set(preserveSymlinks, map)
    }
    return map
  }

  // A plain Rolldown / tsdown build has no Vite environment: its own
  // `resolve.symlinks` (default true, i.e. real paths) decides instead.
  let bundlerPreservesSymlinks = false

  // Whether a build that uses this plugin emits declarations, known before the
  // first `resolveId`: tsdown says so for each format (its cjs JS build has no
  // declarations plugin, its `.d.cts` comes from a separate pass without this
  // plugin), a plain Rolldown or Vite build lists a declarations plugin. Once
  // set, it stays set for this plugin instance.
  let tsdownDts = false
  let dtsPlugin = false
  // Vite's dev server (and Vitest) emits no declarations, and passes only
  // `build.rolldownOptions` to `options`.
  let viteServe = false
  let warned = false

  // Real paths with native separators, as the compiler's resolver writes them.
  let compilerMap: Record<string, string> | undefined

  return {
    compilerReplacements() {
      // The same decision as `resolveId`, read when each file is compiled.
      if (tsdownDts || dtsPlugin) return undefined
      if (!compilerMap) {
        compilerMap = {}
        for (const [from, to] of Object.entries(replacements)) {
          compilerMap[realPath(from)] = realPath(to)
        }
      }
      return compilerMap
    },
    name: '@oxc-angular/vite-file-replacements',
    enforce: 'pre',
    configResolved(config) {
      viteServe = config.command === 'serve'
    },
    tsdownConfigResolved(config) {
      if (config.dts) tsdownDts = true
    },
    async options(inputOptions) {
      bundlerPreservesSymlinks = inputOptions.resolve?.symlinks === false
      // Builds that share this plugin can run at once (tsdown's formats, or
      // parallel Rolldown builds), and only some list the declarations plugin
      // (tsdown < 0.21.9 has no `tsdownConfigResolved`). So once one does,
      // keep skipping: at worst a JS-only build also keeps the original files.
      // Only ever set after the await, so a later-finishing check cannot clear it.
      if (viteServe) dtsPlugin = false
      else if (await hasDeclarationsPlugin(inputOptions.plugins)) dtsPlugin = true
    },
    resolveId: {
      // Ahead of other `enforce: 'pre'` resolvers listed before `angular()`:
      // one that returns an id itself would otherwise end resolution first.
      order: 'pre',
      async handler(source, importer, options) {
        const resolved = await this.resolve(source, importer, { ...options, skipSelf: true })
        if (!resolved || resolved.external) return resolved
        const query = resolved.id.indexOf('?')
        const path = query === -1 ? resolved.id : resolved.id.slice(0, query)
        const preserveSymlinks =
          this.environment?.config.resolve.preserveSymlinks ?? bundlerPreservesSymlinks
        const replacement = replacementsFor(preserveSymlinks).get(normalizePath(path))
        if (!replacement) return resolved
        if (tsdownDts || dtsPlugin) {
          if (!warned) {
            warned = true
            this.warn(
              'fileReplacements is not applied in builds that emit declarations: type ' +
                'declarations cannot follow the replacements (the Angular CLI has no ' +
                'fileReplacements for libraries either).',
            )
          }
          return resolved
        }
        return { ...resolved, id: replacement + (query === -1 ? '' : resolved.id.slice(query)) }
      },
    },
  }
}

export interface FileReplacementsPlugin extends Plugin, TsdownConfigResolvedHook {
  /**
   * The replacements for the compiler's own reads of other files (decorator
   * values imported from a replaced file, `const enum`s), as the compiler's
   * `fileReplacements` option takes them: `undefined` when this plugin keeps
   * the original files (builds that emit declarations), so the compiled
   * metadata matches the code that is bundled.
   */
  compilerReplacements(): Record<string, string> | undefined
}

/** The tsdown hook this plugin uses (Vite and Rolldown ignore it). */
interface TsdownConfigResolvedHook {
  tsdownConfigResolved?: (config: { dts?: unknown }) => void
}

/**
 * Whether a Rolldown `plugins` option holds a plugin that emits declarations:
 * rolldown-plugin-dts (also tsdown's), vite-plugin-dts 4 (`vite:dts`) or 5
 * (`unplugin-dts`).
 */
async function hasDeclarationsPlugin(plugins: unknown): Promise<boolean> {
  return (
    (await hasPluginNamed(plugins, 'rolldown-plugin-dts:')) ||
    (await hasPluginNamed(plugins, 'vite:dts', true)) ||
    (await hasPluginNamed(plugins, 'unplugin-dts', true))
  )
}

/** Whether a Rolldown `plugins` option holds a plugin whose name starts with (or is) `name`. */
async function hasPluginNamed(plugins: unknown, name: string, exact = false): Promise<boolean> {
  const plugin = await plugins
  if (Array.isArray(plugin)) {
    for (const item of plugin) if (await hasPluginNamed(item, name, exact)) return true
    return false
  }
  const own = (plugin as { name?: unknown } | null | undefined)?.name
  return typeof own === 'string' && (exact ? own === name : own.startsWith(name))
}

/** The real path of `path`, or of its directory when the file does not exist (yet). */
function realPath(path: string): string {
  try {
    return realpathSync.native(path)
  } catch {
    try {
      return join(realpathSync.native(dirname(path)), basename(path))
    } catch {
      return path
    }
  }
}
