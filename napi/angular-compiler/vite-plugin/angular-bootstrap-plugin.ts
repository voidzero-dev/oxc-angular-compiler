import type { Plugin } from 'vite'

import { identitySourceMap } from './utils/jit-compiler-import.js'

const DYNAMIC = 'platformBrowserDynamic'
/** The local name of `platformBrowser`. As long as the one it replaces, so that no code moves. */
const REPLACEMENT = '__platformBrowserAot__'

interface Node {
  type: string
  start: number
  end: number
  [key: string]: unknown
}

/**
 * Makes `platformBrowserDynamic()` a call of `platformBrowser()`: compiled code does not need the
 * `@angular/compiler` that comes with the former. As `replaceBootstrap` of the Angular CLI
 * (@angular/build src/tools/angular/transformers/jit-bootstrap-transformer.ts), it replaces each
 * call of an identifier with that name, whatever that is, and nothing but calls.
 */
export function bootstrapPlugin(id: { include: RegExp; exclude: RegExp[] }): Plugin {
  const plugin = {
    name: '@oxc-angular/vite-bootstrap',
    transform: {
      order: 'pre',
      filter: { id, code: /\bplatformBrowserDynamic\b/ },
      handler(code, file) {
        let result = code
        const replace = ({ start, end }: Node, text: string) => {
          result = result.slice(0, start) + text + result.slice(end)
        }
        const imports: Node[] = []
        const names = new Set<unknown>()
        const visit = (value: unknown): void => {
          if (typeof value !== 'object' || value === null) return
          const node = value as Node
          const callee = node.type === 'CallExpression' && (node.callee as Node)
          if (callee && callee.type === 'Identifier' && callee.name === DYNAMIC) {
            replace(callee, REPLACEMENT)
            visit(node.arguments)
          } else if (node.type === 'ImportDeclaration') {
            imports.push(node)
          } else {
            names.add(node.name)
            Object.values(node).forEach(visit)
          }
        }
        visit(this.parse(code, { lang: /\.tsx(?:\?|$)/.test(file) ? 'tsx' : 'ts', astType: 'ts' }))
        if (result === code) return

        // With `verbatimModuleSyntax`, an import that nothing uses would stay.
        for (const node of imports) {
          const specifiers = node.specifiers as { local: Node; importKind?: string }[]
          if (
            specifiers.some(({ local }) => local.name === DYNAMIC) &&
            specifiers.every((it) => it.importKind === 'type' || !names.has(it.local.name))
          ) {
            replace(node, code.slice(node.start, node.end).replace(/\S/g, ' '))
          }
        }
        return {
          code: `${result}\nimport { platformBrowser as ${REPLACEMENT} } from '@angular/platform-browser';\n`,
          map: identitySourceMap(code, file),
        }
      },
    },
  } satisfies Plugin
  return {
    ...plugin,
    // Vite looks for the packages to prebundle before this plugin has seen the files.
    config: () => ({ optimizeDeps: { rolldownOptions: { plugins: [plugin] } } }),
  }
}
