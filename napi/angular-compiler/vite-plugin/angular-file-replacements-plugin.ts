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
 */
export function fileReplacementsPlugin(replacements: Record<string, string>): Plugin {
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

  return {
    name: '@oxc-angular/vite-file-replacements',
    enforce: 'pre',
    options(inputOptions) {
      bundlerPreservesSymlinks = inputOptions.resolve?.symlinks === false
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
        return { ...resolved, id: replacement + (query === -1 ? '' : resolved.id.slice(query)) }
      },
    },
  }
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
