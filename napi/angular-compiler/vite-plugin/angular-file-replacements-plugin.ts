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
  const byPath = new Map(
    Object.entries(replacements).map(([from, to]) => [normalizePath(from), normalizePath(to)]),
  )

  return {
    name: '@oxc-angular/vite-file-replacements',
    enforce: 'pre',
    async resolveId(source, importer, options) {
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true })
      if (!resolved || resolved.external) return resolved
      const query = resolved.id.indexOf('?')
      const path = query === -1 ? resolved.id : resolved.id.slice(0, query)
      const replacement = byPath.get(path)
      if (!replacement) return resolved
      return { ...resolved, id: replacement + (query === -1 ? '' : resolved.id.slice(query)) }
    },
  }
}
