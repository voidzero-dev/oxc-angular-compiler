/**
 * A library that ngtsc compiled in full mode (`ng build ui --configuration development`), at runtime.
 *
 * ngtsc sets the scope of an NgModule only if `ngJitMode` isn't `false`, as its components list what
 * they use, like those of an application that Oxc compiles in a build. In dev, these read at runtime
 * what the NgModules that they import export, so the linker keeps that in what the dev server
 * prebundles.
 */
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import { performCompilation } from '@angular/compiler-cli'
import ts from 'typescript'
import { build, createServer, type InlineConfig, type Rolldown } from 'vite'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

// ngtsc and the dependency optimizer take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000, hookTimeout: 60_000 })

// In the package, for its `@angular/core`.
const root = join(fileURLToPath(new URL('.', import.meta.url)), '.full-mode-library-tmp')
const library = join(root, 'node_modules/ui')

const LIBRARY = `
import { Component, Directive, NgModule, forwardRef } from '@angular/core';

@Component({ selector: 'ui-badge', template: 'badge', standalone: false }) export class Badge {}
@NgModule({ declarations: [Badge], exports: [Badge] }) export class BadgeModule {}

@Directive({ selector: '[uiMark]', standalone: false }) export class Mark {}
@NgModule({ declarations: [Mark], exports: [BadgeModule, Mark] }) export class UiModule {}

@NgModule({ declarations: [forwardRef(() => Late)], exports: [forwardRef(() => Late)] }) export class LateModule {}
@Directive({ selector: '[uiLate]', standalone: false }) export class Late {}

@Component({ selector: 'ui-unused', template: 'nothing uses this', standalone: false }) export class Unused {}
@NgModule({ declarations: [Unused], exports: [Unused] }) export class UnusedModule {}
`

const APP = `
import { Component, NgModule } from '@angular/core';
import { LateModule, UiModule } from 'ui';

@Component({ selector: 'app-root', imports: [UiModule, LateModule], template: '<ui-badge uiMark uiLate />' })
export class App {}

@Component({ selector: 'app-old', template: '<ui-badge uiMark />', standalone: false }) export class Old {}
@NgModule({ declarations: [Old], imports: [UiModule] }) export class OldModule {}
`

beforeAll(() => {
  mkdirSync(library, { recursive: true })
  writeFileSync(join(root, 'app.ts'), APP)
  writeFileSync(join(library, 'index.ts'), LIBRARY)
  writeFileSync(
    join(library, 'package.json'),
    JSON.stringify({ name: 'ui', type: 'module', main: 'index.js', sideEffects: false }),
  )
  const { diagnostics } = performCompilation({
    rootNames: [join(library, 'index.ts')],
    options: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.ES2022,
      moduleResolution: ts.ModuleResolutionKind.Bundler,
      experimentalDecorators: true,
      skipLibCheck: true,
      types: [],
      compilationMode: 'full',
    },
  })
  expect(diagnostics.map((d) => ts.flattenDiagnosticMessageText(d.messageText, '\n'))).toEqual([])
  const code = readFileSync(join(library, 'index.js'), 'utf8')
  expect(code).toContain('ngJitMode')
  expect(code).toContain('exports: () => [Late]')
  // What esbuild makes of a function with `keepNames`.
  writeFileSync(
    join(library, 'index.js'),
    `const __name = (target, value) => Object.defineProperty(target, 'name', { value, configurable: true });
${code.replace('exports: () => [Late]', 'exports: __name(() => [Late], "exports")')}`,
  )
})

afterAll(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))

const load = (file: string) => import(/* @vite-ignore */ pathToFileURL(file).href)

/** The names of the directives that the template of a component can use. */
const directives = (component: any) =>
  component.ɵcmp.directiveDefs().map((definition: any) => definition.type.name)

const config: InlineConfig = {
  root,
  configFile: false,
  logLevel: 'silent',
  cacheDir: join(root, '.vite'),
  plugins: [angular({ liveReload: false })],
  build: {
    minify: false,
    rolldownOptions: {
      input: join(root, 'app.ts'),
      preserveEntrySignatures: 'strict',
      external: [/^@angular\//],
      output: { entryFileNames: 'app.mjs' },
    },
  },
}

describe('a library in full mode', () => {
  it('gives the components of an application what its NgModules export in a build', async () => {
    const { output } = (await build({
      ...config,
      mode: 'production',
    })) as Rolldown.RolldownOutput
    // `ngJitMode` is `false`, so nothing sets the scopes of the library.
    expect(output[0].code).not.toContain('ngJitMode')
    const { App, Old } = await load(join(root, 'dist/app.mjs'))
    expect(directives(App)).toEqual(['Badge', 'Mark', 'Late'])
    expect(directives(Old)).toEqual(['Badge', 'Mark'])
    // An NgModule that nothing uses is still dropped, with its components.
    expect(output[0].code).not.toContain('nothing uses this')
  })

  it('keeps what they export in the prebundled library of the dev server', async () => {
    const server = await createServer({
      ...config,
      server: { middlewareMode: true, ws: false },
      optimizeDeps: { include: ['ui'], noDiscovery: true },
    })
    try {
      const optimizer = server.environments.client.depsOptimizer!
      await optimizer.init()
      await vi.waitUntil(() => optimizer.initState === 'initialized', { timeout: 30_000 })
      const { file, processing } = optimizer.metadata.optimized['ui']!
      await processing
      const ui = await load(file)
      expect(ui.UiModule.ɵmod.exports()).toEqual([ui.BadgeModule, ui.Mark])
      expect(ui.BadgeModule.ɵmod.exports()).toEqual([ui.Badge])
      expect(ui.LateModule.ɵmod.exports()).toEqual([ui.Late])
    } finally {
      await server.close()
    }
  })
})
