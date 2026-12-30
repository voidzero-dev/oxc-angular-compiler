/**
 * `forwardRef(() => [A, B])` in the `imports` of a component, at runtime.
 *
 * Angular's compiler reads the classes of the list. The runtime function that finds the
 * dependencies of a component compiled by itself takes the list for a class, so the
 * directives would be missing, without a message. Each component is rendered here with the real
 * `@angular/core`, compiled in full mode, in partial mode and linked, and by an HMR update.
 */
import { execFileSync } from 'node:child_process'
import { mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { afterAll, beforeAll, describe, expect, it } from 'vitest'

import {
  compileComponentHmrUpdateSync,
  linkAngularPackageSync,
  transformAngularFileSync,
} from '../index.js'

const TMP = join(fileURLToPath(new URL('.', import.meta.url)), '.forwarded-lists-runtime-tmp')

beforeAll(() => {
  mkdirSync(TMP, { recursive: true })
})

afterAll(() => {
  rmSync(TMP, { recursive: true, force: true, maxRetries: 5 })
})

/** Directives that show by a class where they are. */
const directives = (...names: string[]) =>
  names
    .map(
      (name) =>
        `@Directive({ selector: '[${name}]', host: { class: '${name}' } })\n` +
        `export class ${name.toUpperCase()} {}`,
    )
    .join('\n')

const LISTS = `import { Directive, forwardRef } from '@angular/core'
${directives('x', 'y')}
export const PLAIN = [X, Y]
export const FORWARDED = [forwardRef(() => [X, Y])]
export const TWICE = { both: [forwardRef(() => FORWARDED)] }
export const LATE = forwardRef(() => X)
`

/** The `imports` of a component, and the classes of the elements that it renders. */
const IMPORTS: [string, string][] = [
  ['[forwardRef(() => LIST)]', 'a b'],
  ['forwardRef(() => LIST)', 'a b'],
  ['[forwardRef(() => [A, B])]', 'a b'],
  ['[X, [forwardRef(() => LIST)]]', 'a b x'],
  ['[forwardRef(() => [A, forwardRef(() => [B, PLAIN])])]', 'a b x y'],
  ['NESTED.all', 'a b x'],
  ['[forwardRef(() => A), Y]', 'a y'],
  ['[forwardRef(() => PLAIN)]', 'x y'],
  ['[forwardRef(() => lists.PLAIN)]', 'x y'],
  ['[FORWARDED]', 'x y'],
  ['[Renamed]', 'x y'],
  ['[...FORWARDED, forwardRef(() => B)]', 'b x y'],
  ['[forwardRef(() => TWICE.both)]', 'x y'],
  ['[forwardRef(() => M)]', 'a'],
  ['[forwardRef(() => [M, X])]', 'a x'],
  ['[LATE, lists.LATE]', 'x'],
  ['[forwardRef(() => LATE)]', 'x'],
]

const COMPONENTS = `import { Component, Directive, NgModule, forwardRef } from '@angular/core'
import { X, Y, PLAIN, FORWARDED, FORWARDED as Renamed, TWICE, LATE } from './lists.mjs'
import * as lists from './lists.mjs'
const EARLY = forwardRef(() => [A, B])
const NESTED = { all: [EARLY, [forwardRef(() => [X, EARLY])]] }
${IMPORTS.map(
  ([imports], at) => `@Component({
  selector: 'c-c',
  template: '<i a></i><i b></i><i x></i><i y></i>',
  imports: ${imports},
})
export class C${at} {}`,
).join('\n')}
${directives('a', 'b')}
@NgModule({ imports: [A], exports: [A] }) export class M {}
const LIST = [A, B]
`

/** Renders each component to the class names of its elements, without a DOM. */
const RENDER = `
globalThis.ngDevMode = false
globalThis.ngJitMode = false
const core = await import('@angular/core')
const classes = []
const node = () => ({ parent: null })
const renderer = {
  data: {}, destroy() {}, destroyNode: null, createElement: node, createComment: node,
  createText: node, appendChild() {}, insertBefore() {}, removeChild() {},
  selectRootElement: node, parentNode: () => null, nextSibling: () => null,
  setAttribute(_, name, value) { if (name === 'class') classes.push(value) },
  removeAttribute() {}, addClass(_, name) { classes.push(name) }, removeClass() {}, setStyle() {},
  removeStyle() {}, setProperty(_, name, value) { if (name === 'className') classes.push(value) },
  setValue() {}, listen: () => () => {},
}
core.ɵsetDocument({})
const factory = { createRenderer: () => renderer }
const environmentInjector = core.createEnvironmentInjector(
  [{ provide: core.RendererFactory2, useValue: factory }],
  null,
)
globalThis.render = (type) => {
  classes.length = 0
  core.createComponent(type, { environmentInjector, elementInjector: core.Injector.NULL })
  return classes.join(' ')
}
`

function write(dir: string, name: string, code: string) {
  mkdirSync(join(TMP, dir), { recursive: true })
  writeFileSync(join(TMP, dir, name), code)
}

/** The elements that each component renders, by its `imports`, when `main` runs in `dir`. */
function run(dir: string, main: string): unknown {
  write(dir, 'main.mjs', `${RENDER}\n${main}`)
  const file = pathToFileURL(join(TMP, dir, 'main.mjs')).href
  const args = ['--input-type=module', '-e', `await import(${JSON.stringify(file)})`]
  return JSON.parse(execFileSync(process.execPath, args, { encoding: 'utf8' }))
}

const RENDER_ALL = `
const m = await import('./components.mjs')
const count = ${IMPORTS.length}
console.log(JSON.stringify(Array.from({ length: count }, (_, at) => render(m['C' + at]))))
`

describe('a list in a forwardRef of `imports`', { timeout: 60_000 }, () => {
  const expected = IMPORTS.map(([, classes]) => classes)
  const files = { 'lists.mts': LISTS, 'components.mts': COMPONENTS }
  const options = { resolveImportedValues: true, crossFileElision: true, baseDir: TMP }

  it.each(['full', 'partial'] as const)('has its directives in %s mode', (compilationMode) => {
    for (const [name, source] of Object.entries(files)) write(compilationMode, name, source)
    for (const [name, source] of Object.entries(files)) {
      const file = join(TMP, compilationMode, name)
      const result = transformAngularFileSync(source, file, { ...options, compilationMode })
      expect(result.errors).toEqual([])
      expect(result.warnings).toEqual([])
      const { code } =
        compilationMode === 'partial' ? linkAngularPackageSync(result.code, file) : result
      write(compilationMode, name.replace('.mts', '.mjs'), code)
    }
    expect(run(compilationMode, RENDER_ALL)).toEqual(expected)
  })

  it('has its directives after an HMR update', () => {
    for (const [name, source] of Object.entries(files)) write('hmr', name, source)
    const file = (name: string) => join(TMP, 'hmr', name)
    const lists = transformAngularFileSync(LISTS, file('lists.mts'), options)
    write('hmr', 'lists.mjs', lists.code)
    // Each component as it was, without its elements
    const before = COMPONENTS.replaceAll(/template: '.*'/g, "template: ''")
    const { code } = transformAngularFileSync(before, file('components.mts'), options)
    const updates = IMPORTS.map((_, at) => {
      const name = `C${at}`
      const hmr = { ...options, hmr: true }
      const { hmrModule, errors } = compileComponentHmrUpdateSync(
        COMPONENTS,
        file('components.mts'),
        name,
        hmr,
      )
      expect(errors).toEqual([])
      write('hmr', `update${at}.mjs`, hmrModule)
      const whole = transformAngularFileSync(COMPONENTS, file('components.mts'), hmr).code
      const passed = new RegExp(
        String.raw`ɵɵreplaceMetadata\(${name},\s*m\.default,\s*(\[[^\]]*\]),\s*(\[[^\]]*\]),`,
      ).exec(whole)!
      return `{ namespaces: () => ${passed[1]}, locals: () => ${passed[2]} }`
    })
    write('hmr', 'components.mjs', `${code}\nexport const updates = [${updates.join(', ')}]\n`)
    expect(
      run(
        'hmr',
        `
const m = await import('./components.mjs')
const out = []
for (const [at, update] of m.updates.entries()) {
  const type = m['C' + at]
  const empty = render(type)
  const { default: apply } = await import('./update' + at + '.mjs')
  core.ɵɵreplaceMetadata(type, apply, update.namespaces(), update.locals())
  out.push(empty + render(type))
}
console.log(JSON.stringify(out))
`,
      ),
    ).toEqual(expected)
  })
})
