import { dirname, join, resolve } from 'node:path'

import { normalizePath, type Plugin, preprocessCSS, type ResolvedConfig } from 'vite'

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
 * Serves `JIT_COMPILER_MODULE`, which each app module imports first in JIT
 * mode (see `prependJitCompilerImport`): `import '@angular/compiler'`, resolved
 * from Vite's `root` (the app), not from the module that imports it. A shared
 * component in another workspace package need not depend on the compiler, as
 * when the app imported it itself.
 */
export function jitCompilerPlugin(): Plugin {
  let root: string

  return {
    name: '@oxc-angular/vite-jit-compiler',
    configResolved(config) {
      root = config.root
    },
    resolveId: {
      // Before `vite:resolve`, which would resolve the compiler for the
      // virtual module itself.
      order: 'pre',
      filter: {
        id: /^(?:virtual:@oxc-angular\/jit-compiler|@angular\/compiler)$/,
      },
      async handler(id, importer) {
        // Imported only for its side effect: kept even when the build
        // treats modules as side-effect free (`treeshake.moduleSideEffects`).
        if (id === JIT_COMPILER_MODULE) {
          return { id: RESOLVED_JIT_COMPILER_MODULE, moduleSideEffects: true }
        }
        if (importer !== RESOLVED_JIT_COMPILER_MODULE) return
        // An importer in the root: resolvers look from its directory.
        const resolved = await this.resolve(id, join(root, 'index.html'), { skipSelf: true })
        if (!resolved) {
          this.error(
            `The \`jit\` option needs \`@angular/compiler\`, which compiles the ` +
              `components at run time, but it cannot be resolved from ${root}. ` +
              `Install @angular/compiler in the app.`,
          )
        }
        return resolved
      },
    },
    load: {
      filter: {
        id: /^\0virtual:@oxc-angular\/jit-compiler$/,
      },
      handler() {
        return "import '@angular/compiler';\n"
      },
    },
  }
}
