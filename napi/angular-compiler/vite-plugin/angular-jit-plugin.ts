import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'

import { normalizePath, type Plugin, type Rolldown } from 'vite'

import { JIT_COMPILER_MODULE, RESOLVED_JIT_COMPILER_MODULE } from './utils/jit-compiler-import.js'

/** The specifier of a resource in JIT output, as the Angular CLI's (its `parseJitUri`). */
const JIT_RESOURCE_REGEX = /^angular:jit:(template|style):(file|inline);(.*)$/s

/**
 * The id of a style's module: the path of the stylesheet, or a hash for an inline style. It must
 * not end like the file: Vite would take the module for CSS.
 */
export const JIT_STYLE_REGEX = /^\0angular:jit:style:(file|inline);(.*);$/

interface InlineStyle {
  source: string
  file: string
}

export interface JitPluginOptions {
  /** The language of inline styles, as a file extension. */
  inlineStylesExtension: string
  /**
   * The module `id` of the stylesheet `stylePath`, or of a style of the component file `inline.file`
   * as if it were in the file `stylePath`.
   */
  loadStyle: (
    plugin: Rolldown.PluginContext,
    id: string,
    stylePath: string,
    inline: InlineStyle | undefined,
  ) => Promise<string>
  /** Called before the template `path`, the module `id`, is loaded. */
  checkTemplate: (plugin: Rolldown.PluginContext, id: string, path: string) => void
}

/**
 * Serves the templates and styles that components import in JIT mode. Styles, inline ones too,
 * are compiled as in AOT mode (in the Angular CLI, `setupJitPluginCallbacks`).
 *
 * In AOT mode, a component with `jit: true` imports them as well. The CLI leaves its decorator as
 * it is, so there the page shows such a component only when it has no `templateUrl` or `styleUrl`.
 */
export function jitPlugin({
  inlineStylesExtension,
  loadStyle,
  checkTemplate,
}: JitPluginOptions): Plugin {
  // Not in the id, which is part of a URL in dev: too long for a large style.
  const inlineStyles = new Map<string, InlineStyle>()
  // The path of each template by its id, which Vite loads: other code may import it, too.
  const templates = new Map<string, string>()

  return {
    name: '@oxc-angular/vite-jit',
    resolveId: {
      filter: {
        id: /^angular:jit:/,
      },
      handler(id, importer) {
        const [, type, origin, specifier = ''] = JIT_RESOURCE_REGEX.exec(id) ?? []
        if (!type || !importer) return
        if (origin === 'inline') {
          const file = normalizePath(importer)
          const hash = createHash('sha256').update(`${file};${specifier}`).digest('hex')
          inlineStyles.set(hash, { file, source: Buffer.from(specifier, 'base64').toString() })
          return `\0angular:jit:style:inline;${hash};`
        }
        const path = normalizePath(join(dirname(importer), specifier))
        if (type === 'style') return `\0angular:jit:style:file;${path};`
        templates.set(`${path}?raw`, path)
        return `${path}?raw`
      },
    },
    load: {
      // Before Vite's.
      order: 'pre',
      filter: {
        id: [JIT_STYLE_REGEX, /\?raw$/],
      },
      async handler(id: string) {
        const template = templates.get(id)
        if (template !== undefined) {
          checkTemplate(this, id, template)
          if (this.environment) return
          // Plain Rolldown and tsdown have no loader for `?raw`.
          this.addWatchFile(template)
          return {
            code: `export default ${JSON.stringify(await readFile(template, 'utf-8'))};`,
            map: { mappings: '' },
            moduleType: 'js',
          }
        }
        const style = JIT_STYLE_REGEX.exec(id)
        // A file that the app itself imports with `?raw`.
        if (!style) return
        const [, origin, name = ''] = style
        const inline = inlineStyles.get(name)
        if (origin === 'inline' && !inline) return
        const stylePath = inline ? `${inline.file}.${inlineStylesExtension}` : name
        return {
          code: await loadStyle(this, id, stylePath, inline),
          map: { mappings: '' },
          moduleType: 'js',
        }
      },
    },
  }
}

/**
 * What `JIT_COMPILER_MODULE` imports: `@angular/compiler`, under a name that
 * no `external` option matches. An external is decided on the name before
 * any `resolveId` hook runs, and then has no side effects when the build
 * treats modules as side-effect free; under this name, the hook resolves it
 * (external or not) and keeps its side effects.
 */
const COMPILER_IMPORT = 'virtual:@oxc-angular/jit-compiler/compiler'

/** `JIT_COMPILER_MODULE`, `COMPILER_IMPORT`, and the id the first resolves to. */
const OWN_ID = /^\0?virtual:@oxc-angular\/jit-compiler(?:\/compiler)?$/
const OWN_IDS = [JIT_COMPILER_MODULE, COMPILER_IMPORT, RESOLVED_JIT_COMPILER_MODULE]

/**
 * `external`, except for `OWN_ID`: Rolldown tests a name against it before any
 * `resolveId` hook, and an external virtual name stays in the output as an
 * import nothing can load. A test that matches none of them is kept as it is.
 */
function excludeOwnIds(external: Rolldown.ExternalOption): Rolldown.ExternalOption {
  if (typeof external === 'function') {
    return (id, parentId, isResolved) =>
      OWN_ID.test(id) ? false : external(id, parentId, isResolved)
  }
  const tests = Array.isArray(external) ? external : [external]
  const matches = (test: string | RegExp, id: string) =>
    typeof test === 'string' ? id === test : new RegExp(test).test(id)
  if (!tests.some((test) => OWN_IDS.some((id) => matches(test, id)))) return external
  return (id) => !OWN_ID.test(id) && tests.some((test) => matches(test, id))
}

/**
 * Serves `JIT_COMPILER_MODULE`, which each app module imports first in JIT
 * mode (see `prependJitCompilerImport`): an import of `@angular/compiler`,
 * resolved from Vite's `root` (the app), not from the module that imports it.
 * A shared component in another workspace package need not depend on the
 * compiler, as when the app imported it itself. Outside Vite (plain
 * Rolldown, tsdown), which has no `root`, from `workspaceRoot`.
 */
export function jitCompilerPlugin(workspaceRoot: () => string): Plugin {
  let viteRoot: string | undefined

  return {
    name: '@oxc-angular/vite-jit-compiler',
    configResolved(config) {
      viteRoot = config.root
    },
    options(options) {
      if (options.external) return { ...options, external: excludeOwnIds(options.external) }
    },
    resolveId: {
      // Before the other resolvers, which do not know these names.
      order: 'pre',
      filter: {
        id: /^virtual:@oxc-angular\/jit-compiler(?:\/compiler)?$/,
      },
      async handler(id) {
        // Both are imported only for their side effects: kept even when the
        // build treats modules as side-effect free (`treeshake.moduleSideEffects`).
        if (id === JIT_COMPILER_MODULE) {
          return { id: RESOLVED_JIT_COMPILER_MODULE, moduleSideEffects: true }
        }
        const root = viteRoot ?? workspaceRoot()
        // An importer in the root: resolvers look from its directory.
        const resolved = await this.resolve('@angular/compiler', join(root, 'index.html'), {
          skipSelf: true,
        })
        if (!resolved) {
          this.error(
            `The \`jit\` option needs \`@angular/compiler\`, which compiles the ` +
              `components at run time, but it cannot be resolved from ${root}. ` +
              `Install @angular/compiler in the app.`,
          )
        }
        return { ...resolved, moduleSideEffects: true }
      },
    },
    load: {
      filter: {
        id: /^\0virtual:@oxc-angular\/jit-compiler$/,
      },
      handler() {
        return `import '${COMPILER_IMPORT}';\n`
      },
    },
  }
}
