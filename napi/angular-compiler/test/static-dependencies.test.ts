/**
 * What the components of an application list as their dependencies in a build: like those of ngtsc,
 * the directives and pipes that their templates use, so that the bundle has no others of an NgModule.
 */
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { build, type InlineConfig, type Rolldown } from 'vite'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

import { transformAngularFileSync } from '../index.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'

vi.setConfig({ testTimeout: 60_000 })

const LIBRARY = `
import { Component, Directive, NgModule, Pipe } from '@angular/core';
@Directive({ selector: '[used]', standalone: false }) export class Used { host = 'of Used' }
@Directive({ selector: '[other]', standalone: false }) export class Other { host = 'of Other' }
@Pipe({ name: 'other', standalone: false }) export class OtherPipe { transform() { return 'of OtherPipe' } }
@NgModule({ declarations: [Used, Other, OtherPipe], exports: [Used, Other, OtherPipe] }) export class UiModule {}
`

const APP = `
import { Component, NgModule } from '@angular/core';
import { UiModule } from 'ui';
import { Far } from './far';
import { SharedModule } from './shared';
@Component({ selector: 'app-root', imports: [UiModule, SharedModule], template: '<i used own></i>' })
export class App {}
@Component({ selector: 'app-old', template: '<i used></i>', standalone: false }) export class Old {}
@NgModule({ declarations: [Old, Far], imports: [UiModule] }) export class OldModule {}
export { Far };
`

const FAR = `
import { Component } from '@angular/core';
@Component({ selector: 'app-far', templateUrl: './far.html', standalone: false }) export class Far {}
`

// An entry of its own, which is loaded first: its class does not exist yet when the file of its NgModule runs.
const CYCLIC = `
import { Component } from '@angular/core';
import { CyclicModule } from './cyclic.module';
@Component({ selector: 'app-cyclic', template: '<i used></i>', standalone: false }) export class Cyclic {
  module = CyclicModule;
}
`

const CYCLIC_MODULE = `
import { NgModule } from '@angular/core';
import { UiModule } from 'ui';
import { Cyclic } from './cyclic';
@NgModule({ declarations: [Cyclic], imports: [UiModule] }) export class CyclicModule {}
`

const shared = (exported: string) => `
import { Directive, NgModule } from '@angular/core';
@Directive({ selector: '[own]' }) export class First {}
@Directive({ selector: '[own]' }) export class Second {}
@NgModule({ imports: [First, Second], exports: [${exported}] }) export class SharedModule {}
`

// In the package, for its `@angular/core`.
const TMP = join(fileURLToPath(new URL('.', import.meta.url)), '.static-dependencies-tmp')
let root: string

beforeAll(() => {
  mkdirSync(TMP, { recursive: true })
  root = mkdtempSync(join(TMP, 'app-'))
  const library = join(root, 'node_modules/ui')
  mkdirSync(library, { recursive: true })
  const { code, dtsDeclarations, errors } = transformAngularFileSync(
    LIBRARY,
    join(library, 'index.js'),
    { compilationMode: 'partial' },
  )
  expect(errors).toEqual([])
  writeFileSync(join(library, 'index.js'), code)
  const members = (name: string) =>
    dtsDeclarations.find((declaration) => declaration.className === name)!.members
  writeFileSync(
    join(library, 'index.d.ts'),
    `import * as i0 from '@angular/core';
${['Used', 'Other', 'OtherPipe', 'UiModule']
  .map((name) => `export declare class ${name} { ${members(name)} }`)
  .join('\n')
  .replaceAll('i1.', '')}
`,
  )
  writeFileSync(
    join(library, 'package.json'),
    JSON.stringify({
      name: 'ui',
      type: 'module',
      main: 'index.js',
      types: 'index.d.ts',
      sideEffects: false,
    }),
  )
  writeFileSync(join(root, 'app.ts'), APP)
  writeFileSync(join(root, 'far.ts'), FAR)
  writeFileSync(join(root, 'cyclic.ts'), CYCLIC)
  writeFileSync(join(root, 'cyclic.module.ts'), CYCLIC_MODULE)
  writeFileSync(join(root, 'far.html'), '<i used></i>')
  writeFileSync(join(root, 'shared.ts'), shared('First'))
})

afterAll(() => rmSync(TMP, { recursive: true, force: true, maxRetries: 5 }))

let builds = 0

function configOf(
  { plugins = [], ...config }: InlineConfig = {},
  options?: PluginOptions,
  entry = 'app.ts',
): InlineConfig {
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    mode: 'production',
    plugins: [angular(options), plugins],
    build: {
      outDir: `dist-${builds++}`,
      minify: false,
      rolldownOptions: {
        input: join(root, entry),
        preserveEntrySignatures: 'strict',
        external: [/^@angular\//],
        output: { entryFileNames: 'app.mjs' },
      },
    },
    ...config,
  }
}

/** Builds the app: its code, and the names of the directives that `component` can use. */
async function buildApp(config?: InlineConfig, options?: PluginOptions, entry?: string) {
  const resolved = configOf(config, options, entry)
  const { output } = (await build(resolved)) as Rolldown.RolldownOutput
  const app = await import(
    /* @vite-ignore */ pathToFileURL(join(root, resolved.build!.outDir!, 'app.mjs')).href
  )
  const directives = (component: string): string[] =>
    app[component].ɵcmp.directiveDefs().map((definition: any) => definition.type.name)
  return { code: output[0].code, directives }
}

describe('the dependencies of components', () => {
  it('are the used ones in a build, which has no others', async () => {
    const { code, directives } = await buildApp()
    expect(directives('App')).toEqual(['Used', 'First'])
    expect(directives('Old')).toEqual(['Used'])
    // A component of another file, by its template.
    expect(directives('Far')).toEqual(['Used'])
    expect(code).toContain('of Used')
    expect(code).not.toContain('of Other')
    expect(code).not.toContain('class Second')
  })

  it.each<[string, InlineConfig, PluginOptions?]>([
    ['compiles at run time', { define: { ngJitMode: 'true' } }],
    ['is a Storybook', { plugins: [{ name: 'storybook:react-docgen-plugin' }] }],
    ['transforms its templates', {}, { templateTransform: (template) => template }],
  ])('are found at run time in an application that %s', async (_, config, options) => {
    const { code, directives } = await buildApp(config, options)
    expect(directives('App')).toEqual(['App', 'Used', 'Other', 'First'])
    for (const component of ['Old', 'Far']) {
      expect(directives(component).sort()).toEqual(['Far', 'Old', 'Other', 'Used'])
    }
    expect(code).toContain('of OtherPipe')
    const cyclic = await buildApp(config, options, 'cyclic.ts')
    expect(cyclic.directives('Cyclic')).toEqual(['Used', 'Other', 'Cyclic'])
  })

  it('are read later when the file of a component loads that of its NgModule', async () => {
    const { code, directives } = await buildApp({}, {}, 'cyclic.ts')
    expect(directives('Cyclic')).toEqual(['Used', 'Cyclic'])
    expect(code).not.toContain('of Other')
  })

  it('follow a change of an NgModule or a template in another file', async () => {
    const config = configOf()
    config.build!.watch = {}
    const watcher = (await build(config)) as Rolldown.RolldownWatcher
    const file = join(root, config.build!.outDir!, 'app.mjs')
    const load = async (version: number, component: string) =>
      (await import(/* @vite-ignore */ `${pathToFileURL(file).href}?${version}`))[component].ɵcmp
        .directiveDefs()
        .map((definition: any) => definition.type.name)
    const built = () =>
      new Promise<void>((resolve, reject) =>
        watcher.on('event', (event) => {
          if (event.code === 'END') resolve()
          if (event.code === 'ERROR') reject(event.error)
        }),
      )
    try {
      await built()
      expect(await load(1, 'App')).toEqual(['Used', 'First'])
      let next = built()
      writeFileSync(join(root, 'shared.ts'), shared('Second'))
      await next
      expect(await load(2, 'App')).toEqual(['Used', 'Second'])
      expect(await load(2, 'Far')).toEqual(['Used'])
      next = built()
      writeFileSync(join(root, 'far.html'), '<i other></i>')
      await next
      expect(await load(3, 'Far')).toEqual(['Other'])
    } finally {
      await watcher.close()
      writeFileSync(join(root, 'shared.ts'), shared('First'))
      writeFileSync(join(root, 'far.html'), '<i used></i>')
    }
  })
})
