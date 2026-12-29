import { realpathSync } from 'node:fs'
import { basename, dirname, join, relative, resolve } from 'node:path'

import type { Plugin } from 'vite'
import { normalizePath } from 'vite'

import { pathKey } from './utils/case-sensitive.js'
import { findPackageJson, readPackageJson } from './utils/package-json.js'
import { RootNames } from './utils/root-names.js'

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
 *
 * `shared` is what all builds with the plugin share, by the folder of the build.
 */
export function fileReplacementsPlugin(
  replacements: Record<string, string>,
  shared = { declarationDirs: new Set<string>(), warnings: new Set<string>() },
): FileReplacementsPlugin {
  // Keyed the way Vite writes ids: real paths, unless `resolve.preserveSymlinks`.
  // So a `workspaceRoot` reached through a symlink (macOS `/tmp`) still
  // matches, and the replacement gets the id Vite gives it when it is imported
  // directly (one module, not two). Built on first use, once files exist.
  const byPath = new Map<boolean, Map<string, string>>()
  // The keys of that, by `pathKey`.
  const ids = new Map<string, string>()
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
      for (const id of map.keys()) ids.set(pathKey(id), id)
      byPath.set(preserveSymlinks, map)
    }
    return map
  }

  // By the id of the replaced file, once for all that import it.
  const names = new Map<string, Replacement>()
  const replacementFor = (id: string, preserveSymlinks: boolean) => {
    const map = replacementsFor(preserveSymlinks)
    let replacement = map.get(id)
    if (!replacement) {
      const other = ids.get(pathKey(id))
      // Another file, if only the disk of Node ignores case, and not that of the project.
      if (!other || realPath(other) !== realPath(id)) return undefined
      replacement = map.get(other)!
    }
    let name = names.get(id)
    if (name === undefined) {
      names.set(id, (name = nameFor(replacement, id, viteRoot ?? cwd, preserveSymlinks)))
    }
    return name
  }

  // A plain Rolldown / tsdown build has no Vite environment: its own
  // `resolve.symlinks` (default true, i.e. real paths) decides instead.
  let bundlerPreservesSymlinks = false

  // Whether the build emits declarations, or another one of its folder: only
  // some builds of a library may, such as one of tsdown's formats. Known before
  // the first `resolveId`: tsdown says so for each format (its cjs JS build has
  // no declarations plugin, its `.d.cts` comes from a separate pass without this
  // plugin), a plain Rolldown or Vite build lists a declarations plugin.
  let cwd = resolve('.')
  let viteRoot: string | undefined
  let ownDeclarations = false
  // Vite's dev server (and Vitest) emits none, and passes only
  // `build.rolldownOptions` to `options`.
  let viteServe = false
  const emitsDeclarations = () => !viteServe && (ownDeclarations || shared.declarationDirs.has(cwd))
  function addDeclarations(dir: string): void {
    ownDeclarations = true
    shared.declarationDirs.add(dir)
  }

  // Real paths with native separators, as the compiler's resolver writes them.
  let compilerMap: Record<string, string> | undefined

  return {
    compilerReplacements() {
      // The same decision as `resolveId`, read when each file is compiled.
      if (emitsDeclarations()) return undefined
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
      viteRoot = config.root
    },
    tsdownConfigResolved(config) {
      if (config.dts) addDeclarations(resolve(config.cwd ?? '.'))
    },
    async options(inputOptions) {
      bundlerPreservesSymlinks = inputOptions.resolve?.symlinks === false
      cwd = resolve(inputOptions.cwd ?? '.')
      if (!viteServe && (await hasDeclarationsPlugin(inputOptions.plugins))) addDeclarations(cwd)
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
        const replacement = replacementFor(normalizePath(path), preserveSymlinks)
        if (!replacement) return resolved
        if (emitsDeclarations()) {
          const key = `${cwd}\0fileReplacements`
          if (!shared.warnings.has(key)) {
            shared.warnings.add(key)
            this.warn(
              'fileReplacements is not applied in builds that emit declarations: type ' +
                'declarations cannot follow the replacements (the Angular CLI has no ' +
                'fileReplacements for libraries either).',
            )
          }
          return resolved
        }
        if (replacement.link) {
          const byLink = await this.resolve(replacement.link, importer, { skipSelf: true })
          if (byLink && !byLink.external) replacement.name = byLink.id
          replacement.link = undefined
        }
        const { name } = replacement
        return { ...resolved, id: name + (query === -1 ? '' : resolved.id.slice(query)) }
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
  tsdownConfigResolved?: (config: { cwd?: string; dts?: unknown }) => void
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

/** The name of a replacement. `link` is a path to it through a link: it has the name of that. */
interface Replacement {
  name: string
  link?: string
}

/**
 * The name for `file`, the replacement of the one with `id`. Vite can keep its `root` as it was typed:
 * `c:/app` for `C:/App`, or a network drive for its real path. What a replacement with another name
 * for it imports would be a second module of a file that the app imports too. So it is named by the
 * root, even if an alias has a third name for that, unless `id` is a real path, as behind a link. But
 * the app imports a linked package by its link, whatever `id` is.
 */
function nameFor(file: string, id: string, root: string, preserveSymlinks: boolean): Replacement {
  try {
    const real = normalizePath(realPath(file))
    let name = real
    let link: string | undefined
    // Unlike the native one, this function only follows links, and keeps the rest as it is.
    const names = RootNames.of(preserveSymlinks ? root : realpathSync(root))
    if (names && normalizePath(realPath(id)) !== id) {
      if (!preserveSymlinks) link = pathByLink(real, root)
      if (!link) name = names.byRoot(real)
    }
    // Else `file` is behind a link, which Vite keeps.
    return !preserveSymlinks || pathKey(name) === pathKey(file) ? { name, link } : { name: file }
  } catch {
    return { name: file }
  }
}

/**
 * The path of `file`, a real path, through the link that a `node_modules` of the app at `root` has to
 * its package. What Vite makes of it is not always the real path: since 8.4, it keeps the `c:` of the
 * root.
 */
function pathByLink(file: string, root: string): string | undefined {
  const realRoot = realPath(root)
  // Not from the package of the app itself, or from one around it.
  for (let dir = dirname(file); relative(dir, realRoot).startsWith('..'); dir = dirname(dir)) {
    const own = join(dir, 'package.json')
    const name = readPackageJson(own)?.name
    const linked = typeof name === 'string' ? findPackageJson(name, root) : undefined
    if (linked && realPath(linked) === realPath(own)) {
      return normalizePath(join(dirname(linked), relative(dir, file)))
    }
  }
  return undefined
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
