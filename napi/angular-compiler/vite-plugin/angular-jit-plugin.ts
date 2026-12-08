import { dirname, join, resolve } from 'node:path'

import { normalizePath, type Plugin, preprocessCSS, type ResolvedConfig, type Rolldown } from 'vite'

import { JIT_COMPILER_MODULE, RESOLVED_JIT_COMPILER_MODULE } from './utils/jit-compiler-import.js'

export function jitPlugin({ inlineStylesExtension }: { inlineStylesExtension: string }): Plugin {
  let config: ResolvedConfig

  return {
    name: '@oxc-angular/vite-jit',
    configResolved(_config) {
      config = _config
    },
    resolveId: {
      filter: {
        id: /^(virtual:angular|angular:jit:)/,
      },
      handler(id, importer) {
        if (id.startsWith('angular:jit:')) {
          const path = id.split(';')[1]
          return `${normalizePath(resolve(dirname(importer as string), path))}?raw`
        }

        // Otherwise starts with virtual:angular
        return `\0${id}`
      },
    },
    load: {
      filter: {
        id: /virtual:angular:jit:style:inline;/,
      },
      async handler(id: string) {
        const styleId = id.split('style:inline;')[1]

        const decodedStyles = Buffer.from(decodeURIComponent(styleId), 'base64').toString()

        let styles: string | undefined = ''

        try {
          const compiled = await preprocessCSS(
            decodedStyles,
            `${styleId}.${inlineStylesExtension}?direct`,
            config,
          )
          styles = compiled?.code
        } catch (e) {
          console.error(e)
        }

        return `export default \`${styles}\``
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
export function jitCompilerPlugin(workspaceRoot: string): Plugin {
  let root = workspaceRoot

  return {
    name: '@oxc-angular/vite-jit-compiler',
    configResolved(config) {
      root = config.root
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
