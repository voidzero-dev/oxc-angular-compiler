/**
 * The code examples of the READMEs against the package: its entry points, what
 * they export, the options and the parameters of the functions.
 */
import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import ts from 'typescript'
import { describe, expect, it } from 'vitest'

const packageDir = join(dirname(fileURLToPath(import.meta.url)), '..')
// Git may check files out with CRLF on Windows.
const read = (path: string) =>
  readFileSync(join(packageDir, path), 'utf-8').replaceAll('\r\n', '\n')

/** The source file of each entry point; `dist` is built from `vite-plugin`. */
const { exports } = JSON.parse(read('package.json')) as {
  exports: Record<string, { default: string }>
}
const entryPoints = new Map(
  Object.entries(exports).map(([path, target]) => [
    `@oxc-angular/vite${path.slice(1)}`,
    target.default
      .replace(/^\.\/index\.js$/, 'index.d.ts')
      .replace(/^\.\/dist\/(.*)\.js$/, 'vite-plugin/$1.ts'),
  ]),
)

const parse = (code: string) => ts.createSourceFile('file.ts', code, ts.ScriptTarget.Latest, true)

function exportedNames(source: ts.SourceFile): string[] {
  return source.statements.flatMap((statement) => {
    if (ts.isExportDeclaration(statement)) {
      const clause = statement.exportClause
      return clause && ts.isNamedExports(clause) ? clause.elements.map((e) => e.name.text) : []
    }
    if (
      !ts.canHaveModifiers(statement) ||
      !ts.getModifiers(statement)?.some((m) => m.kind === ts.SyntaxKind.ExportKeyword)
    ) {
      return []
    }
    if (ts.isVariableStatement(statement)) {
      return statement.declarationList.declarations.map((d) => d.name.getText())
    }
    return [(statement as ts.DeclarationStatement).name?.getText() ?? '']
  })
}

/** The TypeScript and JavaScript examples of a README. */
const examples = (readme: string) =>
  [...read(readme).matchAll(/```(?:typescript|ts|js)\n([\s\S]*?)```/g)].map((m) => parse(m[1]))

const statementsOf = <T extends ts.Statement>(
  sources: ts.SourceFile[],
  is: (statement: ts.Statement) => statement is T,
) => sources.flatMap((source) => source.statements.filter(is))

/** `name` or `name?` of each option. */
const members = (declaration: ts.InterfaceDeclaration) =>
  declaration.members
    .map((m) => `${m.name!.getText()}${(m as ts.PropertySignature).questionToken ? '?' : ''}`)
    .sort()

/** The functions that a README describes: `name(\n  parameters\n): type`. */
const describedFunctions = (readme: string) =>
  statementsOf(
    [...read(readme).matchAll(/^\w+\(\n(?: {2}.*\n)+\): .*$/gm)].map((m) =>
      parse(`function ${m[0]}`),
    ),
    ts.isFunctionDeclaration,
  )

/** Name and type of each parameter, without what napi-rs adds for `null`. */
const signature = (declaration: ts.FunctionDeclaration) => ({
  parameters: declaration.parameters.map((p) => {
    const type = p.type!.getText().replace(' | undefined | null', '')
    return `${p.name.getText()}${p.questionToken ? '?' : ''}: ${type.replace(/^Array<(\w+)>$/, '$1[]')}`
  }),
  returns: declaration.type!.getText(),
})

const api = parse(read('index.d.ts'))
const apiFunctions = statementsOf([api], ts.isFunctionDeclaration)
const plugin = parse(read('vite-plugin/index.ts'))

describe.each(['README.md', '../../README.md'])('%s', (readme) => {
  it('imports what the package exports', () => {
    const imports = statementsOf(examples(readme), ts.isImportDeclaration)
      .map((statement) => ({
        from: (statement.moduleSpecifier as ts.StringLiteral).text,
        names: (statement.importClause!.namedBindings as ts.NamedImports).elements.map(
          (e) => (e.propertyName ?? e.name).text,
        ),
      }))
      .filter(({ from }) => from.startsWith('@oxc-angular/'))
    expect(imports.length).toBeGreaterThan(1)
    for (const { from, names } of imports) {
      expect([...entryPoints.keys()]).toContain(from)
      expect(exportedNames(parse(read(entryPoints.get(from)!)))).toEqual(
        expect.arrayContaining(names),
      )
    }
  })

  it('names the parameters that the functions have in its headings', () => {
    for (const [, name, parameters] of read(readme).matchAll(/^### `(\w+)\((.*)\)`$/gm)) {
      const declaration = apiFunctions.find((f) => f.name!.text === name)!
      expect(parameters.split(', '), name).toEqual(
        declaration.parameters.map((p) => `${p.name.getText()}${p.questionToken ? '?' : ''}`),
      )
    }
  })
})

it('README.md shows the signatures that the functions have', () => {
  const functions = describedFunctions('README.md')
  expect(functions.map((f) => f.name!.text)).toContain('transformAngularFile')
  for (const shown of functions) {
    const declaration = apiFunctions.find((f) => f.name!.text === shown.name!.text)
    expect(declaration, shown.name!.text).toBeDefined()
    expect(signature(shown), shown.name!.text).toEqual(signature(declaration!))
  }
})

describe('the option lists of README.md', () => {
  const shown = statementsOf(examples('README.md'), ts.isInterfaceDeclaration)

  it.each([
    ['TransformOptions', api],
    ['PluginOptions', plugin],
  ])('%s is complete', (name, source) => {
    const find = (list: ts.InterfaceDeclaration[]) => list.find((i) => i.name.text === name)!
    expect(members(find(shown))).toEqual(
      members(find(statementsOf([source], ts.isInterfaceDeclaration))),
    )
  })
})

it('README.md lists the plugins that `angular()` returns', () => {
  const sources = readdirSync(join(packageDir, 'vite-plugin')).filter((file) =>
    file.endsWith('.ts'),
  )
  const names = sources.flatMap((file) =>
    [...read(`vite-plugin/${file}`).matchAll(/name: '@oxc-angular\/(vite[\w-]*)'/g)].map(
      (m) => m[1],
    ),
  )
  const [list] = read('README.md')
    .split('The Vite plugin consists of these sub-plugins')[1]
    .split('\n### ')
  const listed = [...list.matchAll(/^- \*\*`(.+)`\*\*/gm)].map((m) => m[1])
  expect(listed.sort()).toEqual(names.sort())
})
