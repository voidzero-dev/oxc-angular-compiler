/**
 * The module preloads of lazy routes: `@angular/ssr` puts a
 * `<link rel="modulepreload">` into a page for each file that the browser needs
 * for the lazy route it shows.
 *
 * As in the Angular CLI, each lazy route of the server has the name of the module
 * that it loads (`ɵentryName`), and the app manifest has the files of the client
 * for each name (`entryPointToBrowserMapping`).
 */

import { relative, resolve } from 'node:path'

import type { Plugin, ResolvedConfig, Rolldown } from 'vite'
import { normalizePath } from 'vite'

import { insertAll } from './utils/insertions.js'
import { identitySourceMap } from './utils/jit-compiler-import.js'
import { readsSourcemap } from './utils/sourcemap.js'

/** The files of the client that the browser loads for a lazy route, by the name of its module. */
export type LazyEntryPoints = Record<string, string[]>

/** The name of a lazily loaded module: its path from the root, as in the CLI. */
function entryName(root: string, id: string): string {
  return normalizePath(relative(root, resolve(root, id.split('?', 1)[0])))
}

const SCRIPT_REGEX = /\.[cm]?[jt]sx?(?:\?|$)/

interface Node {
  type: string
  start: number
  end: number
  [key: string]: any
}

/**
 * The module that the function of a `loadComponent` or `loadChildren` imports, in the forms that the
 * CLI knows: it returns `import('./x')` or `import('./x').then(…)`.
 */
function importedModule(load: Node): string | undefined {
  if (load.type !== 'ArrowFunctionExpression' && load.type !== 'FunctionExpression')
    return undefined
  let value: Node | undefined = load.body
  if (value?.type === 'BlockStatement') {
    value = value.body.find(({ type }: Node) => type === 'ReturnStatement')?.argument
  }
  if (value?.type === 'CallExpression' && value.callee.property?.name === 'then') {
    value = value.callee.object
  }
  if (value?.type !== 'ImportExpression') return undefined
  const { source } = value
  const text = source.type === 'TemplateLiteral' ? source.quasis[0].value.cooked : source.value
  return typeof text === 'string' && !source.expressions?.length ? text : undefined
}

/** The properties of `program` that load a lazy route, and the module that each one imports. */
function lazyRoutes(program: unknown): { at: number; source: string }[] {
  const routes: { at: number; source: string }[] = []
  const visit = (value: unknown): void => {
    if (typeof value !== 'object' || value === null) return
    const node = value as Node
    if (
      node.type === 'Property' &&
      !node.computed &&
      (node.key.name === 'loadComponent' || node.key.name === 'loadChildren')
    ) {
      const source = importedModule(node.value)
      if (source !== undefined) routes.push({ at: node.start, source })
    }
    Object.values(node).forEach(visit)
  }
  visit(program)
  return routes
}

/**
 * Names the module of each lazy route in the build of a server, as the CLI's `lazyRoutesTransformer`
 * (@angular/build src/tools/angular/transformers/lazy-routes-transformer.ts).
 */
export function lazyRoutesPlugin(): Plugin {
  return {
    name: '@oxc-angular/vite-lazy-routes',
    apply: 'build',
    applyToEnvironment: ({ config }) => config.consumer === 'server',
    transform: {
      filter: {
        // Not the text of a Markdown file, for example, which its plugin may turn into a script later.
        id: { include: SCRIPT_REGEX, exclude: [/node_modules/, /^\0/] },
        code: /\bload(?:Component|Children)\b/,
      },
      async handler(code, id) {
        // Not set in plain Rolldown.
        const root = this.environment?.config.root
        // A server environment can bundle the output of another one (Nitro).
        if (root === undefined || code.includes('ɵentryName')) return
        let program: unknown
        try {
          program = this.parse(code)
        } catch {
          // A later plugin may make it a script. If not, the bundler says what is wrong with it.
          return
        }
        const added: [at: number, text: string][] = []
        for (const { at, source } of lazyRoutes(program)) {
          const module = await this.resolve(source, id)
          if (!module || module.external) continue
          added.push([at, `ɵentryName: ${JSON.stringify(entryName(root, module.id))}, `])
        }
        if (!added.length) return
        return {
          code: insertAll(code, added),
          map: readsSourcemap(this) ? identitySourceMap(code, id, added) : null,
        }
      },
    },
  }
}

/**
 * The lazily loaded modules of a client bundle and their files, as the CLI's
 * `generateLazyLoadedFilesMappings` (@angular/build src/utils/server-rendering/manifest.ts): the
 * chunk of the module and those it imports, without the ones that the page loads anyway.
 */
export function lazyEntryPoints(
  bundle: Rolldown.OutputBundle,
  config: Pick<ResolvedConfig, 'root' | 'base' | 'experimental'>,
  page: string,
): LazyEntryPoints {
  const chunks = new Map<string, Rolldown.OutputChunk>()
  for (const output of Object.values(bundle)) {
    if (output.type === 'chunk') chunks.set(output.fileName, output)
  }
  const initial = new Set<string>()
  const addInitial = (fileName: string): void => {
    const chunk = chunks.get(fileName)
    if (!chunk || initial.has(fileName)) return
    initial.add(fileName)
    chunk.imports.forEach(addInitial)
  }
  for (const chunk of chunks.values()) if (chunk.isEntry) addInitial(chunk.fileName)

  const entryPoints: LazyEntryPoints = {}
  for (const { fileName, facadeModuleId, isDynamicEntry, imports } of chunks.values()) {
    if (!isDynamicEntry || !facadeModuleId || initial.has(fileName)) continue
    entryPoints[entryName(config.root, facadeModuleId)] = [
      fileName,
      ...imports.filter((name) => chunks.has(name) && !initial.has(name)),
    ].map((name) => builtUrl(name, config, page))
  }
  return entryPoints
}

/** The URL of a file of the client in its page, as Vite writes it there. */
function builtUrl(
  fileName: string,
  { base, experimental }: Pick<ResolvedConfig, 'base' | 'experimental'>,
  page: string,
): string {
  const url = experimental?.renderBuiltUrl?.(fileName, {
    type: 'asset',
    hostId: page,
    hostType: 'html',
    ssr: false,
  })
  if (typeof url === 'string') return url
  return (url?.relative ? './' : base || './') + encodeURI(fileName)
}
