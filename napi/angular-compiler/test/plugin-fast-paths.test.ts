/**
 * Tests for the plugin's fast paths and HMR option parity.
 *
 * - `transform` skips the `extractComponentUrls` parse for a file that never
 *   spells `templateUrl`/`styleUrl`, and still compiles a file that names a
 *   resource through an escaped key. Only a missing-resource error sends the
 *   file back through the full resolution; a template syntax error does not.
 * - A file without an Angular decorator is compiled only when it calls a
 *   signal API, which ngtsc gives a `debugName`, or has what a class needs a
 *   decorator for (NG2007).
 * - JIT `transform` never reads external resources: its output imports them.
 * - The `@ng/component` endpoint compiles with the decorator's
 *   `preserveWhitespaces`, like the full transform.
 * - The first update of a component compiles once: `transform` hands the
 *   endpoint the template and stylesheet URLs it read.
 * - A component file is compiled once when its inline styles are expected to
 *   change in preprocessing: they are read and preprocessed first.
 * - One stylesheet edit is preprocessed once per HMR cycle, not once by
 *   `handleHotUpdate`, once by the endpoint, and once by the next transform.
 * - With Vite's `server.hmr: false` (set by Vitest), `transform` emits no HMR
 *   initializer, and `watchChange` (not `handleHotUpdate`) drops the cached
 *   external template and stylesheet of an edited file; in a Vitest
 *   `test.projects` entry, Vitest's root watcher does. Templates (also with
 *   `liveReload: false`), styles and their Sass partials join the module
 *   graph, so Vitest re-runs the tests that use them; in a `test.projects`
 *   entry the root watcher also watches resources.
 * - In a build, `transform` hands the bundler's watcher the files the
 *   compiler read (`vite build --watch`): an inlined `const enum` read
 *   leaves no import of its file. Serve mode keeps them out of the graph,
 *   and `handleHotUpdate` invalidates every file that read an edited one.
 *   With `server.hmr: false` they join the graph as imports of their
 *   readers, and the watcher event invalidates the readers. What the compiler
 *   found out about them is shared by the files compiled together, until one
 *   changes or nothing is compiled any more.
 * - No transform makes a source map in a build that writes none.
 * - The hooks that run for each import or module have a filter, which the
 *   bundler tests without a call into JavaScript.
 */
import { EventEmitter } from 'node:events'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import type { HmrContext, InlineConfig, ModuleNode, Plugin, ServerOptions } from 'vite'
import { createServer, normalizePath, resolveConfig } from 'vite'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

// Spy on the binding call and on Vite's preprocessor, keeping their real
// behavior, so the tests can count how often the plugin reaches them.
const spies = vi.hoisted(() => ({
  extractComponentUrls: undefined as unknown as ReturnType<typeof vi.fn>,
  transformAngularFile: undefined as unknown as ReturnType<typeof vi.fn>,
  compileComponentHmrUpdate: undefined as unknown as ReturnType<typeof vi.fn>,
  preprocessCSS: undefined as unknown as ReturnType<typeof vi.fn>,
}))

vi.mock('#binding', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#binding')>()
  spies.extractComponentUrls = vi.fn(actual.extractComponentUrls)
  spies.transformAngularFile = vi.fn(actual.transformAngularFile)
  spies.compileComponentHmrUpdate = vi.fn(actual.compileComponentHmrUpdate)
  return {
    ...actual,
    extractComponentUrls: spies.extractComponentUrls,
    transformAngularFile: spies.transformAngularFile,
    compileComponentHmrUpdate: spies.compileComponentHmrUpdate,
  }
})

vi.mock('vite', async (importOriginal) => {
  const actual = await importOriginal<typeof import('vite')>()
  spies.preprocessCSS = vi.fn(actual.preprocessCSS)
  return { ...actual, preprocessCSS: spies.preprocessCSS }
})

let tempDir: string
let appDir: string

beforeAll(() => {
  // realpath: Sass canonicalizes loaded URLs (macOS /var -> /private/var).
  tempDir = realpathSync.native(mkdtempSync(join(tmpdir(), 'plugin-fast-paths-test-')))
  appDir = join(tempDir, 'src', 'app')
  mkdirSync(appDir, { recursive: true })
})

afterAll(() => {
  rmSync(tempDir, { recursive: true, force: true, maxRetries: 5 })
})

beforeEach(() => {
  spies.extractComponentUrls.mockClear()
  spies.transformAngularFile.mockClear()
  spies.compileComponentHmrUpdate.mockClear()
  spies.preprocessCSS.mockClear()
})

function getAngularPlugin(options: Parameters<typeof angular>[0] = { liveReload: true }) {
  const plugin = angular(options).find((candidate) => candidate.name === '@oxc-angular/vite')
  if (!plugin) throw new Error('Failed to find @oxc-angular/vite plugin')
  return plugin
}

function createMockServer() {
  const wsMessages: any[] = []
  return {
    watcher: {
      add: vi.fn(),
      unwatch: vi.fn(),
      on: vi.fn(),
      prependListener: vi.fn(),
      emit: vi.fn(),
    },
    ws: {
      send(msg: any) {
        wsMessages.push(msg)
      },
      on: vi.fn(),
    },
    moduleGraph: { getModuleById: vi.fn(() => null), invalidateModule: vi.fn() },
    middlewares: { use: vi.fn() },
    config: { root: tempDir },
    _wsMessages: wsMessages,
  }
}

async function callPluginHook(hook: any, ...args: unknown[]) {
  if (!hook) return undefined
  if (typeof hook === 'function') return hook(...args)
  return hook.handler(...args)
}

/** Run the plugin through `config`/`configResolved`/`configureServer`. */
async function setupPlugin(
  plugin: Plugin,
  command: 'serve' | 'build' = 'serve',
  serverHmr?: ServerOptions['hmr'],
  css?: InlineConfig['css'],
) {
  const mockServer = createMockServer()
  await callPluginHook(plugin.config, {}, { command, mode: 'development' })
  // A real resolved config: preprocessCSS needs one to run Sass.
  const resolved = await resolveConfig(
    {
      configFile: false,
      root: tempDir,
      logLevel: 'silent',
      ...(serverHmr !== undefined && { server: { hmr: serverHmr } }),
      css,
    },
    command,
  )
  await callPluginHook(plugin.configResolved, resolved)
  if (command === 'serve' && typeof plugin.configureServer === 'function') {
    await (plugin.configureServer as Function)(mockServer)
  }
  return mockServer
}

async function transform(plugin: Plugin, source: string, path: string, context: object = {}) {
  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }
  const errors: string[] = []
  const warnings: string[] = []
  // Files handed to `addWatchFile`, which become module-graph imports of the
  // component (normalized).
  const watched: string[] = []
  const result = (await plugin.transform.handler.call(
    {
      error({ message }: { message: string }) {
        errors.push(message)
      },
      warn(message: string) {
        warnings.push(message)
      },
      addWatchFile(file: string) {
        watched.push(normalizePath(file))
      },
      ...context,
    } as any,
    source,
    // Vite hands the plugin forward-slash module ids, also on Windows.
    normalizePath(path),
    {} as any,
  )) as { code: string } | undefined
  return { code: result?.code ?? '', errors, warnings, watched }
}

function hotUpdate(plugin: Plugin, file: string, server: any) {
  const ctx = {
    file: normalizePath(file),
    timestamp: Date.now(),
    modules: [{ id: normalizePath(file) }] as unknown as ModuleNode[],
    read: async () => '',
    server,
  } as HmrContext
  return (plugin.handleHotUpdate as Function).call(plugin, ctx)
}

async function requestUpdateModule(server: any, componentId: string): Promise<string> {
  const middleware = (server.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
  expect(middleware, 'expected the @ng/component middleware').toBeDefined()
  const req = {
    url: `/@ng/component?c=${encodeURIComponent(normalizePath(componentId))}&t=${Date.now()}`,
  }
  return new Promise<string>((resolve) => {
    middleware(
      req,
      {
        statusCode: 200,
        setHeader() {},
        end(data: string = '') {
          resolve(data ?? '')
        },
      },
      () => resolve(''),
    )
  })
}

function preprocessCallsFor(path: string): number {
  return spies.preprocessCSS.mock.calls.filter(
    ([, filename]) => normalizePath(filename as string) === normalizePath(path),
  ).length
}

describe("Vite's server.hmr setting", () => {
  it.each([
    ['unset', 'emits', undefined],
    ['an object', 'emits', { overlay: false }],
    ['false (Vitest)', 'omits', false],
  ] as const)('with server.hmr %s, %s the HMR initializer', async (_, verdict, serverHmr) => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'serve', serverHmr)
    const { code, errors } = await transform(
      plugin,
      `import { Component } from '@angular/core';
       @Component({ selector: 'app-root', template: 'Hello' })
       export class AppComponent {}`,
      join(appDir, 'app.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('ɵɵdefineComponent')
    // The initializer's `import(ɵɵgetReplaceMetadataURL(...))` is what fails
    // under Vitest.
    for (const marker of ['ɵɵgetReplaceMetadataURL', 'ɵɵreplaceMetadata']) {
      if (verdict === 'emits') expect(code).toContain(marker)
      else expect(code).not.toContain(marker)
    }
  })
})

describe('watcher events with server.hmr false (Vitest watch)', () => {
  // Vite calls `watchChange` for every file event, but `handleHotUpdate` only
  // when `server.hmr` is not false.
  function watchChange(plugin: Plugin, file: string) {
    return callPluginHook(plugin.watchChange, normalizePath(file), { event: 'update' })
  }

  it.each([true, false])(
    're-reads an edited external template (liveReload %s)',
    async (liveReload) => {
      const templatePath = join(appDir, `watch-tpl-${liveReload}.component.html`)
      const componentPath = join(appDir, `watch-tpl-${liveReload}.component.ts`)
      const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-watch-tpl', templateUrl: './watch-tpl-${liveReload}.component.html' })
      export class WatchTplComponent {}
    `
      writeFileSync(templatePath, '<p>template v1</p>')
      writeFileSync(componentPath, source)

      const plugin = getAngularPlugin({ liveReload })
      await setupPlugin(plugin, 'serve', false)
      expect((await transform(plugin, source, componentPath)).code).toContain('template v1')

      writeFileSync(templatePath, '<p>template v2</p>')
      await watchChange(plugin, templatePath)
      const { code } = await transform(plugin, source, componentPath)

      expect(code).toContain('template v2')
      expect(code).not.toContain('template v1')
    },
  )

  it('rebuilds a stylesheet after it or one of its Sass partials changes', async () => {
    const stylePath = join(appDir, 'watch-style.component.scss')
    const partialPath = join(appDir, '_watch-colors.scss')
    const componentPath = join(appDir, 'watch-style.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-watch-style',
        template: '<h1>Hello</h1>',
        styleUrl: './watch-style.component.scss',
      })
      export class WatchStyleComponent {}
    `
    writeFileSync(partialPath, '$c: red;')
    writeFileSync(stylePath, `@use 'watch-colors' as p; h1 { color: p.$c; }`)
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'serve', false)
    expect((await transform(plugin, source, componentPath)).code).toContain('color: red')

    // The partial: the style's own text is unchanged.
    writeFileSync(partialPath, '$c: green;')
    await watchChange(plugin, partialPath)
    expect((await transform(plugin, source, componentPath)).code).toContain('color: green')

    // The stylesheet itself.
    writeFileSync(stylePath, `@use 'watch-colors' as p; h1 { color: p.$c; margin: 0; }`)
    await watchChange(plugin, stylePath)
    expect((await transform(plugin, source, componentPath)).code).toContain('margin: 0')
  })

  it('re-reads an edited template in a Vitest `test.projects` entry', async () => {
    // A project's server does not watch, so `watchChange` never runs for
    // its plugins: the edit only reaches Vitest's root server watcher.
    const templatePath = join(appDir, 'project-tpl.component.html')
    const componentPath = join(appDir, 'project-tpl.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-project-tpl', templateUrl: './project-tpl.component.html' })
      export class ProjectTplComponent {}
    `
    writeFileSync(templatePath, '<p>template v1</p>')
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'serve', false)
    const rootWatcher = new EventEmitter()
    await callPluginHook((plugin as any).configureVitest, {
      vitest: { vite: { watcher: rootWatcher } },
    })
    expect((await transform(plugin, source, componentPath)).code).toContain('template v1')

    writeFileSync(templatePath, '<p>template v2</p>')
    rootWatcher.emit('change', templatePath)
    const { code } = await transform(plugin, source, componentPath)

    expect(code).toContain('template v2')
    expect(code).not.toContain('template v1')
  })

  // A component with an external template, and a stylesheet built on a Sass
  // partial, all in `dir`.
  function writeStyledComponent(dir: string, name: string) {
    mkdirSync(dir, { recursive: true })
    const paths = {
      component: join(dir, `${name}.component.ts`),
      template: join(dir, `${name}.component.html`),
      style: join(dir, `${name}.component.scss`),
      partial: join(dir, `_${name}-colors.scss`),
    }
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-${name}',
        templateUrl: './${name}.component.html',
        styleUrl: './${name}.component.scss',
      })
      export class StyledComponent {}
    `
    writeFileSync(paths.template, '<h1>Hello</h1>')
    writeFileSync(paths.partial, '$c: red;')
    writeFileSync(paths.style, `@use '${name}-colors' as p; h1 { color: p.$c; }`)
    writeFileSync(paths.component, source)
    return { paths, source }
  }

  it.each([
    ['on', true, { styles: false }, undefined],
    ['false (Vitest)', true, { styles: true }, false],
    ['on', false, { styles: false }, undefined],
    ['false (Vitest)', false, { styles: true }, false],
  ] as const)(
    'with server.hmr %s and liveReload %s, the module graph gets the template and %o',
    async (_, liveReload, inGraph, serverHmr) => {
      // Vitest finds the tests to re-run, and Vite the cached transforms to
      // drop, through the module graph. With HMR on, a style edge would make
      // Vite re-execute the component on a style edit. A template needs its
      // edge: Vite reloads for an `.html` file that is no module, and
      // `handleHotUpdate` ends the update at the template (with liveReload
      // off, too: see 'should stop the update of a template').
      const { paths, source } = writeStyledComponent(
        appDir,
        `graph-hmr-${serverHmr ?? 'on'}-lr-${liveReload}`,
      )
      const plugin = getAngularPlugin({ liveReload })
      await setupPlugin(plugin, 'serve', serverHmr)
      const { watched } = await transform(plugin, source, paths.component)

      const template = normalizePath(paths.template)
      expect(watched).toContain(template)
      const styles = [paths.style, paths.partial].map((p) => normalizePath(p))
      for (const style of styles) {
        if (inGraph.styles) expect(watched).toContain(style)
        else expect(watched).not.toContain(style)
      }
    },
  )

  it('watches resources outside the root with the root watcher in a `test.projects` entry', async () => {
    // The project's own watcher does nothing there, and the root watcher
    // only watches Vitest's root: without this, edits to a shared template
    // or stylesheet send no event at all.
    const { paths, source } = writeStyledComponent(join(tempDir, 'shared'), 'shared')
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'serve', false)
    const rootWatcher = Object.assign(new EventEmitter(), { add: vi.fn() })
    await callPluginHook((plugin as any).configureVitest, {
      vitest: { vite: { watcher: rootWatcher } },
    })
    await transform(plugin, source, paths.component)

    const added = rootWatcher.add.mock.calls.map(([file]) => normalizePath(file))
    for (const file of [paths.template, paths.style, paths.partial]) {
      expect(added).toContain(normalizePath(file))
    }
  })
})

describe('transform skips the resource URL parse when no URL is spelled', () => {
  it('does not call extractComponentUrls for an inline-only component', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({
          selector: 'app-inline',
          template: '<p>inline</p>',
          styles: ['p { color: red; }'],
        })
        export class InlineComponent {}
      `,
      join(appDir, 'inline.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('ɵɵdefineComponent')
    expect(spies.extractComponentUrls).not.toHaveBeenCalled()
  })

  it('still calls extractComponentUrls for a component with a templateUrl', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    writeFileSync(join(appDir, 'url.component.html'), '<p>URL_TEMPLATE_MARKER</p>')

    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({ selector: 'app-url', templateUrl: './url.component.html' })
        export class UrlComponent {}
      `,
      join(appDir, 'url.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('URL_TEMPLATE_MARKER')
    expect(spies.extractComponentUrls).toHaveBeenCalledTimes(1)
  })

  it('resolves resources named only through escaped keys', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    writeFileSync(join(appDir, 'escaped.component.html'), '<p>ESCAPED_TEMPLATE_MARKER</p>')
    writeFileSync(join(appDir, 'escaped.component.css'), '.ESCAPED_STYLE_MARKER { color: red; }')

    // `templateUrl` IS `templateUrl` to the parser and to the compiler,
    // but the text holds neither name, so this takes the fast path first.
    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({
          selector: 'app-escaped',
          template\\u0055rl: './escaped.component.html',
          'style\\u0055rls': ['./escaped.component.css'],
        })
        export class EscapedComponent {}
      `,
      join(appDir, 'escaped.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('ESCAPED_TEMPLATE_MARKER')
    expect(code).toContain('ESCAPED_STYLE_MARKER')
  })

  it('does not rerun the file for a template syntax error', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    // The rerun only helps with a missing resource; this error would come
    // back the same from it.
    const { errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({
          selector: 'app-broken',
          template: '<div></span>',
        })
        export class BrokenComponent {
          value = 1;
        }
      `,
      join(appDir, 'broken.component.ts'),
    )

    expect(errors.length).toBeGreaterThan(0)
    expect(errors.join('\n')).not.toContain('Could not find')
    expect(spies.transformAngularFile).toHaveBeenCalledTimes(1)
    expect(spies.extractComponentUrls).not.toHaveBeenCalled()
  })
})

describe('files the compiler read from other modules', () => {
  // ngtsc 22.3.2 inlines the read (`v = 1 /* E.A */`) and elides the import.
  const enumFile = 'export const enum E { A = 1 }\n'
  const component = `
    import { Component } from '@angular/core';
    import { E } from './e';
    @Component({ selector: 'app-enum', template: '' })
    export class EnumComponent { v = E.A; }
  `

  it('are watched in a build, where no import names them any more', async () => {
    const dir = join(appDir, 'enum-build')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    const { code, errors, watched } = await transform(
      plugin,
      component,
      join(dir, 'enum.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('v = 1 /* E.A */')
    expect(code).not.toContain("'./e'")
    expect(watched).toContain(normalizePath(join(dir, 'e.ts')))
  })

  it('are not handed to the bundler when Vite builds once', async () => {
    const dir = join(appDir, 'enum-build-once')
    mkdirSync(dir, { recursive: true })
    const enumPath = join(dir, 'e.ts')
    writeFileSync(enumPath, enumFile)
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    const watchedWith = async (context: object) => {
      const path = join(dir, 'enum.component.ts')
      return (await transform(plugin, component, path, context)).watched
    }

    expect(await watchedWith({ environment: {}, meta: { watchMode: false } })).toEqual([])
    // `vite build --watch`, and Rolldown without Vite
    for (const context of [
      { environment: {}, meta: { watchMode: true } },
      { meta: { watchMode: false } },
    ]) {
      expect(await watchedWith(context)).toContain(normalizePath(enumPath))
    }
  })

  describe('are looked up once for the files compiled together', () => {
    async function setup(name: string, command: 'serve' | 'build') {
      const dir = join(appDir, `enum-shared-${name}`)
      mkdirSync(dir, { recursive: true })
      writeFileSync(join(dir, 'e.ts'), enumFile)
      const plugin = getAngularPlugin()
      await setupPlugin(plugin, command)
      const compile = async () =>
        (await transform(plugin, component, join(dir, 'enum.component.ts'))).code
      const edit = (value: number) =>
        writeFileSync(join(dir, 'e.ts'), `export const enum E { A = ${value} }\n`)
      const watchChange = () =>
        callPluginHook(plugin.watchChange, normalizePath(join(dir, 'e.ts')), { event: 'update' })
      return { plugin, compile, edit, watchChange }
    }

    it.each(['serve', 'build'] as const)('until one changes (%s)', async (command) => {
      const { compile, edit, watchChange } = await setup(`change-${command}`, command)
      expect(await compile()).toContain('v = 1 /* E.A */')
      edit(22)
      await watchChange()
      expect(await compile()).toContain('v = 22 /* E.A */')
    })

    it('and compiles again what a change overtook', async () => {
      const { compile, edit, watchChange } = await setup('overtaken', 'serve')
      const compileFile = spies.transformAngularFile.getMockImplementation() as (
        ...args: unknown[]
      ) => Promise<unknown>
      spies.transformAngularFile.mockImplementationOnce(async (...args: unknown[]) => {
        const result = await compileFile(...args)
        edit(22)
        await watchChange()
        return result
      })
      expect(await compile()).toContain('v = 22 /* E.A */')
      expect(spies.transformAngularFile).toHaveBeenCalledTimes(2)
    })

    it('until nothing is compiled any more', async () => {
      const { compile, edit } = await setup('idle', 'serve')
      expect(await compile()).toContain('v = 1 /* E.A */')
      edit(22)
      // No event tells of the change.
      await vi.waitFor(async () => expect(await compile()).toContain('v = 22 /* E.A */'), {
        timeout: 5000,
        interval: 400,
      })
    })

    it('until the end of a build that Vite runs once', async () => {
      const { compile, edit } = await setup('idle-build', 'build')
      expect(await compile()).toContain('v = 1 /* E.A */')
      edit(22)
      // Longer than the dev server keeps them
      await new Promise((resolve) => setTimeout(resolve, 600))
      expect(await compile()).toContain('v = 1 /* E.A */')
    })

    it('until the next build starts', async () => {
      const { plugin, compile, edit } = await setup('build-start', 'build')
      expect(await compile()).toContain('v = 1 /* E.A */')
      edit(22)
      await (plugin.buildStart as any).call({})
      expect(await compile()).toContain('v = 22 /* E.A */')
    })
  })

  it('stay out of the module graph in serve mode', async () => {
    const dir = join(appDir, 'enum-serve')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')

    const { code, errors, watched } = await transform(
      plugin,
      component,
      join(dir, 'enum.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('v = 1 /* E.A */')
    expect(watched).toEqual([])
    const added = server.watcher.add.mock.calls.map(([file]) => normalizePath(file))
    expect(added).toContain(normalizePath(join(dir, 'e.ts')))
  })

  it('are handed to the watcher once, and again after an event for them', async () => {
    const dir = join(appDir, 'enum-watch-once')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const file = normalizePath(join(dir, 'e.ts'))
    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')
    const compile = (name: string) => transform(plugin, component, join(dir, name))
    const added = () =>
      server.watcher.add.mock.calls.filter(([path]) => normalizePath(path) === file).length

    await compile('a.component.ts')
    await compile('b.component.ts')
    expect(added()).toBe(1)
    // The file may have been deleted: the watcher then drops it.
    await callPluginHook(plugin.watchChange, file, { event: 'delete' })
    await compile('a.component.ts')
    expect(added()).toBe(2)
  })

  describe('with server.hmr false (Vitest)', () => {
    // `handleHotUpdate` never runs there: Vitest and Vite reach the readers
    // through the module graph.
    const store = `
      import { signal } from '@angular/core';
      import { E } from './e';
      export const s = signal(E.A);
    `

    it.each([
      ['a component', 'enum.component.ts', component],
      ['an undecorated signal file', 'store.ts', store],
    ])('join the module graph as imports of %s', async (_, name, source) => {
      const dir = join(appDir, `enum-hmr-off-${name.split('.')[0]}`)
      mkdirSync(dir, { recursive: true })
      writeFileSync(join(dir, 'e.ts'), enumFile)
      const plugin = getAngularPlugin()
      await setupPlugin(plugin, 'serve', false)

      const { errors, watched } = await transform(plugin, source, join(dir, name))

      expect(errors).toEqual([])
      expect(watched).toEqual([normalizePath(join(dir, 'e.ts'))])
    })

    it('leave a file that reads itself out', async () => {
      const dir = join(appDir, 'enum-hmr-off-self')
      mkdirSync(dir, { recursive: true })
      const ownerPath = join(dir, 'owner.component.ts')
      const owner = `
        import { Component } from '@angular/core';
        export const enum E { A = 1 }
        @Component({ selector: 'app-owner', template: '' })
        export class OwnerComponent { v = E.A; }
      `
      writeFileSync(ownerPath, owner)
      const plugin = getAngularPlugin()
      await setupPlugin(plugin, 'serve', false)

      expect((await transform(plugin, owner, ownerPath)).watched).toEqual([])
    })

    it.each([
      ['watchChange', false],
      ['the root watcher of a `test.projects` entry', true],
    ])('invalidate the readers of an edited file from %s', async (_, inProject) => {
      const dir = join(appDir, `enum-hmr-off-event-${inProject}`)
      mkdirSync(dir, { recursive: true })
      writeFileSync(join(dir, 'e.ts'), enumFile)
      const componentPath = normalizePath(join(dir, 'enum.component.ts'))
      const plugin = getAngularPlugin()
      const server = await setupPlugin(plugin, 'serve', false)
      const rootWatcher = Object.assign(new EventEmitter(), { add: vi.fn() })
      if (inProject) {
        await callPluginHook((plugin as any).configureVitest, {
          vitest: { vite: { watcher: rootWatcher } },
        })
      }
      const node = { id: componentPath }
      server.moduleGraph.getModuleById = vi.fn((id: string) =>
        id === componentPath ? node : null,
      ) as any
      await transform(plugin, component, componentPath)

      const file = normalizePath(join(dir, 'e.ts'))
      if (inProject) rootWatcher.emit('change', file)
      else await callPluginHook(plugin.watchChange, file, { event: 'update' })

      expect(server.moduleGraph.invalidateModule).toHaveBeenCalledWith(node)
    })
  })

  it('invalidate readers in every environment, not only client and SSR', async () => {
    const dir = join(appDir, 'enum-named-environment')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const componentPath = normalizePath(join(dir, 'enum.component.ts'))
    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')
    const environment = () => ({
      config: {},
      moduleGraph: {
        getModuleById: vi.fn((id: string) => (id === componentPath ? { id } : null)),
        invalidateModule: vi.fn(),
      },
    })
    const environments = { client: environment(), edge: environment() }
    Object.assign(server, { environments })
    await transform(plugin, component, componentPath)

    const file = normalizePath(join(dir, 'e.ts'))
    await callPluginHook(plugin.handleHotUpdate, {
      file,
      modules: [],
      server,
      read: () => '',
      timestamp: Date.now(),
    })

    for (const { moduleGraph } of Object.values(environments)) {
      expect(moduleGraph.invalidateModule).toHaveBeenCalledWith({ id: componentPath })
    }
  })

  it('stay out of the module graph with HMR on, also for an undecorated file', async () => {
    const dir = join(appDir, 'enum-hmr-on-store')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'serve')

    const { watched } = await transform(
      plugin,
      `
        import { signal } from '@angular/core';
        import { E } from './e';
        export const s = signal(E.A);
      `,
      join(dir, 'store.ts'),
    )

    expect(watched).toEqual([])
  })

  it('leave watcher events to `handleHotUpdate` with HMR on', async () => {
    const dir = join(appDir, 'enum-hmr-on-watch')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), enumFile)
    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')
    server.moduleGraph.getModuleById = vi.fn((id: string) => ({ id })) as any
    await transform(plugin, component, join(dir, 'enum.component.ts'))

    await callPluginHook(plugin.watchChange, normalizePath(join(dir, 'e.ts')), {
      event: 'update',
    })

    expect(server.moduleGraph.invalidateModule).not.toHaveBeenCalled()
  })

  describe('in serve mode, when such a file changes', () => {
    const store = `
      import { signal } from '@angular/core';
      import { E } from './e';
      export const s = signal(E.A);
    `

    // A server whose module graph holds one node per module id, so a test
    // can tell which modules the plugin invalidated.
    async function setupServe(options?: Parameters<typeof angular>[0]) {
      const plugin = getAngularPlugin(options)
      const server = await setupPlugin(plugin, 'serve')
      const nodes = new Map<string, { id: string }>()
      server.moduleGraph.getModuleById = vi.fn((id: string) => {
        let node = nodes.get(id)
        if (!node) nodes.set(id, (node = { id }))
        return node
      }) as any
      return { plugin, server }
    }

    function invalidatedIds(server: any): string[] {
      return server.moduleGraph.invalidateModule.mock.calls.map(([mod]: [{ id: string }]) => mod.id)
    }

    function enumDir(name: string) {
      const dir = join(appDir, name)
      mkdirSync(dir, { recursive: true })
      writeFileSync(join(dir, 'e.ts'), enumFile)
      return dir
    }

    it('invalidates the component that read it, then reloads', async () => {
      const dir = enumDir('enum-hmr-component')
      const componentPath = normalizePath(join(dir, 'enum.component.ts'))
      const { plugin, server } = await setupServe()
      expect((await transform(plugin, component, componentPath)).code).toContain('1 /* E.A */')

      writeFileSync(join(dir, 'e.ts'), 'export const enum E { A = 2 }\n')
      server.moduleGraph.invalidateModule.mockClear()
      const result = await hotUpdate(plugin, join(dir, 'e.ts'), server)

      expect(invalidatedIds(server)).toContain(componentPath)
      expect(result).toEqual([])
      expect(server._wsMessages).toContainEqual(expect.objectContaining({ type: 'full-reload' }))
    })

    it('invalidates an undecorated signal file that read it', async () => {
      const dir = enumDir('enum-hmr-store')
      const storePath = normalizePath(join(dir, 'store.ts'))
      const { plugin, server } = await setupServe()
      expect((await transform(plugin, store, storePath)).code).toContain('signal(1 /* E.A */')
      const added = server.watcher.add.mock.calls.map(([file]) => normalizePath(file))
      expect(added).toContain(normalizePath(join(dir, 'e.ts')))

      server.moduleGraph.invalidateModule.mockClear()
      await hotUpdate(plugin, join(dir, 'e.ts'), server)

      expect(invalidatedIds(server)).toContain(storePath)
    })

    it('invalidates every file that read it', async () => {
      const dir = enumDir('enum-hmr-two')
      const componentPath = normalizePath(join(dir, 'enum.component.ts'))
      const storePath = normalizePath(join(dir, 'store.ts'))
      const { plugin, server } = await setupServe()
      await transform(plugin, component, componentPath)
      await transform(plugin, store, storePath)

      server.moduleGraph.invalidateModule.mockClear()
      await hotUpdate(plugin, join(dir, 'e.ts'), server)

      expect(invalidatedIds(server)).toEqual(expect.arrayContaining([componentPath, storePath]))
    })

    it('forgets a file that no longer reads it', async () => {
      const dir = enumDir('enum-hmr-prune')
      const componentPath = normalizePath(join(dir, 'enum.component.ts'))
      const storePath = normalizePath(join(dir, 'store.ts'))
      const { plugin, server } = await setupServe()
      await transform(plugin, component, componentPath)
      await transform(plugin, store, storePath)

      // The component stops reading the enum; the store stops being compiled.
      await transform(plugin, component.replace('v = E.A', 'v = 1'), componentPath)
      await transform(plugin, `export const s = 1;\n`, storePath)
      server.moduleGraph.invalidateModule.mockClear()
      await hotUpdate(plugin, join(dir, 'e.ts'), server)

      expect(invalidatedIds(server)).not.toContain(componentPath)
      expect(invalidatedIds(server)).not.toContain(storePath)
    })

    it('invalidates its readers with liveReload off too', async () => {
      const dir = enumDir('enum-hmr-no-live-reload')
      const componentPath = normalizePath(join(dir, 'enum.component.ts'))
      const { plugin, server } = await setupServe({ liveReload: false })
      await transform(plugin, component, componentPath)

      server.moduleGraph.invalidateModule.mockClear()
      await hotUpdate(plugin, join(dir, 'e.ts'), server)

      expect(invalidatedIds(server)).toContain(componentPath)
      expect(server._wsMessages).toEqual([])
    })

    it('invalidates the readers of a component file', async () => {
      // The enum lives in a component file, which takes the component branch.
      const dir = join(appDir, 'enum-hmr-in-component')
      mkdirSync(dir, { recursive: true })
      const ownerPath = normalizePath(join(dir, 'owner.component.ts'))
      const owner = `
        import { Component } from '@angular/core';
        export const enum E { A = 1 }
        @Component({ selector: 'app-owner', template: '' })
        export class OwnerComponent {}
      `
      writeFileSync(ownerPath, owner)
      const readerPath = normalizePath(join(dir, 'reader.component.ts'))
      const reader = component.replace("'./e'", "'./owner.component'")
      const { plugin, server } = await setupServe()
      await transform(plugin, owner, ownerPath)
      expect((await transform(plugin, reader, readerPath)).code).toContain('1 /* E.A */')

      writeFileSync(ownerPath, owner.replace('A = 1', 'A = 2'))
      server.moduleGraph.invalidateModule.mockClear()
      await hotUpdate(plugin, ownerPath, server)

      expect(invalidatedIds(server)).toEqual(expect.arrayContaining([ownerPath, readerPath]))
      expect(server._wsMessages).toContainEqual(expect.objectContaining({ type: 'full-reload' }))
    })
  })
})

describe('the hooks that run for each import or module', () => {
  it('have a filter, so that the bundler does not call them for each', () => {
    const unfiltered = angular({ workspaceRoot: tempDir }).flatMap((plugin) =>
      (['resolveId', 'load', 'transform'] as const)
        .filter((name) => {
          const hook = plugin[name]
          return hook && !(typeof hook === 'object' && 'filter' in hook && hook.filter)
        })
        .map((name) => `${plugin.name} ${name}`),
    )
    expect(unfiltered).toEqual([])
  })

  it('still get the update modules of components in a server environment', async () => {
    const server = await createServer({
      configFile: false,
      root: tempDir,
      logLevel: 'silent',
      server: { middlewareMode: true, ws: false },
      optimizeDeps: { noDiscovery: true },
      plugins: [angular({ workspaceRoot: tempDir })],
    })
    try {
      const { pluginContainer } = server.environments.ssr
      const id = '/@ng/component?c=src%2Fapp.component.ts%40AppComponent&t=1'
      const resolved = await pluginContainer.resolveId(id)
      expect(resolved?.id).toBe(`\0${id}`)
      expect(await pluginContainer.load(resolved!.id)).toBe('export default undefined;')
    } finally {
      await server.close()
    }
  })
})

describe('source maps', () => {
  // A file for each plugin with a transform that makes a map.
  const files: Record<string, string> = {
    '@oxc-angular/vite': `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-map', template: '' })
      export class MapComponent {}
    `,
    '@oxc-angular/vite-linker': `
      import * as i0 from '@angular/core';
      export class Lib {}
      Lib.ɵprov = i0.ɵɵngDeclareInjectable({
        minVersion: '12.0.0', version: '19.0.0', ngImport: i0, type: Lib,
      });
    `,
    '@oxc-angular/vite-optimizer': `export class A {}\nA.x = 1;\n`,
    '@oxc-angular/vite-downlevel-async': 'export const f = async () => await 1;\n',
  }

  async function plugins(command: 'serve' | 'build', build: InlineConfig['build'] = {}) {
    const resolved = await resolveConfig(
      {
        configFile: false,
        root: tempDir,
        // The optimizer only runs in production builds.
        mode: 'production',
        logLevel: 'silent',
        plugins: [angular({ workspaceRoot: tempDir, zoneless: false })],
        build,
      },
      command,
    )
    const environment = { mode: command === 'serve' ? 'dev' : 'build', config: resolved }
    return Object.entries(files).flatMap(([name, code]) => {
      const plugin = resolved.plugins.find((plugin) => plugin.name === name)
      if (!plugin) return []
      const { handler } = plugin.transform as { handler: Function }
      const id = normalizePath(join(tempDir, name.endsWith('vite') ? 'map.ts' : 'map.js'))
      return [Promise.resolve(handler.call({ environment, addWatchFile() {} }, code, id))]
    })
  }

  /** The plugins' results: whether each changed the code, and whether it gave a map. */
  async function maps(...options: Parameters<typeof plugins>) {
    const results = await Promise.all(await plugins(...options))
    expect(results.every((result) => typeof result?.code === 'string')).toBe(true)
    return results.map((result) => !!result.map)
  }

  it('are not made in a build that writes none', async () => {
    expect(await maps('build')).toEqual([false, false, false, false])
    expect(await maps('build', { sourcemap: false })).toEqual([false, false, false, false])
  })

  it.each([
    ['build.sourcemap', { sourcemap: true }],
    ['a hidden map', { sourcemap: 'hidden' }],
    ['an output of its own', { rolldownOptions: { output: { sourcemap: true } } }],
    ['one of its outputs', { rolldownOptions: { output: [{}, { sourcemap: 'inline' }] } }],
  ] as const)('are made in a build with %s', async (_, build) => {
    expect(await maps('build', build as InlineConfig['build'])).toEqual([true, true, true, true])
  })

  it('are made by the dev server, whatever a build would write', async () => {
    expect(await maps('serve')).toEqual([true, true, true])
  })
})

describe('a file without an Angular decorator', () => {
  const store = `
    import { signal } from '@angular/core';
    export const count = signal(0);
  `

  it('is compiled when it calls a signal API, for its debugName', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    const { code, errors } = await transform(plugin, store, join(appDir, 'store.ts'))

    expect(errors).toEqual([])
    expect(code).toContain('signal(0, /* @ts-ignore */ ...(ngDevMode ? [{ debugName: "count" }]')
    expect(spies.extractComponentUrls).not.toHaveBeenCalled()
  })

  it('is compiled for an optional or commented call', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    const { code, errors } = await transform(
      plugin,
      `
        import { signal } from '@angular/core';
        export const a = signal?.(0);
        export const b = signal /* c */ (1);
      `,
      join(appDir, 'store-shapes.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('debugName: "a"')
    expect(code).toContain('debugName: "b"')
  })

  it('is skipped when it calls no signal API', async () => {
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    await transform(
      plugin,
      `
        import { inject } from '@angular/core';
        export const token = () => inject(Object);
      `,
      join(appDir, 'util.ts'),
    )

    expect(spies.transformAngularFile).not.toHaveBeenCalled()
  })

  it('has an undecorated class with Angular features reported', async () => {
    const message = 'Class is using Angular features but is not decorated.'
    const cases: [source: string, error: string | null][] = [
      [`import { Input } from '@angular/core'; export class Base { @Input() a = 1 }`, message],
      [`export class Base { ngOnInit() {} }`, message],
      [`export class Base { static ngOnInit() {} }`, null],
      [`import { Input } from './input'; export class Base { @Input() a = 1 }`, null],
    ]
    for (const [source, error] of cases) {
      const plugin = getAngularPlugin()
      await setupPlugin(plugin, 'build')
      const { errors } = await transform(plugin, source, join(appDir, 'base.ts'))
      expect(errors).toEqual(error === null ? [] : [expect.stringContaining(error)])
    }
  })

  it('has the files the compiler read watched in a build', async () => {
    // ngtsc 22.3 (no isolatedModules) inlines the read in an undecorated
    // file too (`signal(1 /* E.A */)`) and elides the import.
    const dir = join(appDir, 'store-enum')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'e.ts'), 'export const enum E { A = 1 }\n')
    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')

    const { code, errors, watched } = await transform(
      plugin,
      `
        import { signal } from '@angular/core';
        import { E } from './e';
        export const s = signal(E.A);
      `,
      join(dir, 'store.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('signal(1 /* E.A */')
    expect(code).not.toContain("'./e'")
    expect(watched).toContain(normalizePath(join(dir, 'e.ts')))
  })

  it('is skipped in JIT mode, which names no signals', async () => {
    const plugin = getAngularPlugin({ jit: true, liveReload: true })
    await setupPlugin(plugin)

    await transform(plugin, store, join(appDir, 'store-jit.ts'))

    expect(spies.transformAngularFile).not.toHaveBeenCalled()
  })
})

describe('JIT transform', () => {
  it('does not read or parse external resources', async () => {
    const plugin = getAngularPlugin({ jit: true, liveReload: true })
    const server = await setupPlugin(plugin)
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})

    try {
      // Neither file exists: AOT would warn that it cannot read them, JIT
      // only imports them.
      const { code, errors } = await transform(
        plugin,
        `
          import { Component } from '@angular/core';
          @Component({
            selector: 'app-jit',
            templateUrl: './missing-jit.component.html',
            styleUrl: './missing-jit.component.scss',
          })
          export class JitComponent {}
        `,
        join(appDir, 'jit.component.ts'),
      )

      expect(errors).toEqual([])
      expect(code).toContain('angular:jit:template:file;./missing-jit.component.html')
      expect(code).toContain('angular:jit:style:file;./missing-jit.component.scss')
      expect(spies.extractComponentUrls).not.toHaveBeenCalled()
      expect(warn).not.toHaveBeenCalled()
      expect(server.watcher.add).not.toHaveBeenCalled()
    } finally {
      warn.mockRestore()
    }
  })
})

describe('@ng/component endpoint template options', () => {
  const TEMPLATE = '<p>  a  </p>   <span>b</span>'

  async function hmrModuleFor(preserveWhitespaces: boolean) {
    const name = preserveWhitespaces ? 'ws-keep' : 'ws-strip'
    const templatePath = join(appDir, `${name}.component.html`)
    const componentPath = join(appDir, `${name}.component.ts`)
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-${name}',
        templateUrl: './${name}.component.html',
        preserveWhitespaces: ${preserveWhitespaces},
      })
      export class WsComponent {}
    `
    writeFileSync(templatePath, TEMPLATE)
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin)
    const { code } = await transform(plugin, source, componentPath)

    writeFileSync(templatePath, `${TEMPLATE}<i>c</i>`)
    await hotUpdate(plugin, templatePath, server)
    const body = await requestUpdateModule(server, `${componentPath}@WsComponent`)
    return { code, body }
  }

  it('keeps whitespace when the decorator sets preserveWhitespaces', async () => {
    const { code, body } = await hmrModuleFor(true)

    // The full transform keeps the padding and the text node between the
    // elements; the update module must build the same view.
    expect(code).toMatch(/ɵɵtext\(\d+,\s*["'] {2}a {2}["']\)/)
    expect(code).toMatch(/ɵɵtext\(\d+,\s*["'] {3}["']\)/)
    expect(body).not.toBe('')
    expect(body).toMatch(/ɵɵtext\(\d+,\s*["'] {2}a {2}["']\)/)
    expect(body).toMatch(/ɵɵtext\(\d+,\s*["'] {3}["']\)/)
  })

  it('strips whitespace when the decorator does not preserve it', async () => {
    const { code, body } = await hmrModuleFor(false)

    expect(code).not.toMatch(/ɵɵtext\(\d+,\s*["'] {3}["']\)/)
    expect(body).not.toBe('')
    expect(body).toMatch(/ɵɵtext\(\d+,\s*["'] a ["']\)/)
    expect(body).not.toMatch(/ɵɵtext\(\d+,\s*["'] {3}["']\)/)
  })
})

describe('stylesheet preprocessing during HMR', () => {
  const componentSource = (name: string) => `
    import { Component } from '@angular/core';
    @Component({
      selector: 'app-${name}',
      template: '<h1>Hello</h1>',
      styleUrl: './${name}.component.scss',
    })
    export class StyledComponent {}
  `

  async function setupStyled(name: string) {
    const stylePath = join(appDir, `${name}.component.scss`)
    const componentPath = join(appDir, `${name}.component.ts`)
    const source = componentSource(name)
    writeFileSync(stylePath, `$c: red; h1 { color: $c; }`)
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin)
    await transform(plugin, source, componentPath)
    return { plugin, server, stylePath, componentPath, source }
  }

  it('preprocesses an edited stylesheet once per HMR cycle', async () => {
    const { plugin, server, stylePath, componentPath, source } = await setupStyled('once')
    expect(preprocessCallsFor(stylePath)).toBe(1)
    spies.preprocessCSS.mockClear()

    writeFileSync(stylePath, `$c: green; h1 { color: $c; }`)
    await hotUpdate(plugin, stylePath, server)
    const body = await requestUpdateModule(server, `${componentPath}@StyledComponent`)
    // The component module was invalidated, so the next request re-runs it.
    const { code } = await transform(plugin, source, componentPath)

    expect(body).toContain('color: green')
    expect(code).toContain('color: green')
    expect(preprocessCallsFor(stylePath)).toBe(1)
  })

  it('serves the stylesheet as it is on disk when it changed after the cycle started', async () => {
    const { plugin, server, stylePath, componentPath } = await setupStyled('fresh')

    writeFileSync(stylePath, `$c: green; h1 { color: $c; }`)
    await hotUpdate(plugin, stylePath, server)
    // A second write lands before the browser asks for the update.
    writeFileSync(stylePath, `$c: blue; h1 { color: $c; }`)
    const body = await requestUpdateModule(server, `${componentPath}@StyledComponent`)

    expect(body).toContain('color: blue')
    expect(body).not.toContain('color: green')
  })

  it('rebuilds the styles in a later cycle even when the stylesheet is unchanged', async () => {
    const { plugin, server, stylePath, componentPath } = await setupStyled('cycle')

    writeFileSync(stylePath, `$c: green; h1 { color: $c; }`)
    await hotUpdate(plugin, stylePath, server)
    await requestUpdateModule(server, `${componentPath}@StyledComponent`)
    spies.preprocessCSS.mockClear()

    // A new file event (here the component's inline template) starts a new
    // cycle: preprocessor output can depend on files outside its reported
    // deps (Tailwind scans templates), so the styles are built again.
    writeFileSync(
      componentPath,
      componentSource('cycle').replace('<h1>Hello</h1>', '<h1>Hello again</h1>'),
    )
    await hotUpdate(plugin, componentPath, server)
    const body = await requestUpdateModule(server, `${componentPath}@StyledComponent`)

    expect(body).toContain('Hello again')
    expect(body).toContain('color: green')
    expect(preprocessCallsFor(stylePath)).toBe(1)
  })
})

describe('first HMR update of a component', () => {
  it('compiles the update once', async () => {
    const templatePath = join(appDir, 'first.component.html')
    const stylePath = join(appDir, 'first.component.css')
    const linkPath = join(appDir, 'first-link.css')
    const componentPath = join(appDir, 'first.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-first',
        templateUrl: './first.component.html',
        styleUrl: './first.component.css',
      })
      export class FirstComponent {}
    `
    const template = (text: string) =>
      `<link rel="stylesheet" href="./first-link.css"><p>${text}</p>`
    writeFileSync(templatePath, template('FIRST_BEFORE'))
    writeFileSync(stylePath, '.FIRST_STYLE { color: red; }')
    writeFileSync(linkPath, '.FIRST_LINK { color: blue; }')
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin)
    const { errors } = await transform(plugin, source, componentPath)
    expect(errors).toEqual([])

    writeFileSync(templatePath, template('FIRST_AFTER'))
    await hotUpdate(plugin, templatePath, server)
    const body = await requestUpdateModule(server, `${componentPath}@FirstComponent`)

    expect(body).toContain('FIRST_AFTER')
    expect(body).toContain('FIRST_STYLE')
    expect(body).toContain('FIRST_LINK')
    expect(spies.compileComponentHmrUpdate).toHaveBeenCalledTimes(1)
  })
})

describe('what an HMR update reads of other files', () => {
  async function setup(name: string, files: Record<string, string>) {
    const dir = join(appDir, `update-reads-${name}`)
    mkdirSync(join(dir, 'e'), { recursive: true })
    const write = (file: string, content: string) => writeFileSync(join(dir, file), content)
    for (const [file, content] of Object.entries(files)) write(file, content)
    write('read.component.html', '<p>0</p>')
    const componentPath = join(dir, 'read.component.ts')
    const source = `
      import { Component } from '@angular/core';
      import { E } from './e';
      @Component({
        selector: 'app-read',
        templateUrl: './read.component.html',
        providers: [{ provide: 'e', useValue: E.A }],
      })
      export class ReadComponent {}
    `
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin)
    const compile = async () => (await transform(plugin, source, componentPath)).code
    let edits = 0
    return {
      write,
      compile,
      report: (file: string, event: 'create' | 'update' | 'delete') =>
        callPluginHook(plugin.watchChange, normalizePath(join(dir, file)), { event }),
      /** The update after an edit of the template. */
      update: async () => {
        write('read.component.html', `<p>${++edits}</p>`)
        await hotUpdate(plugin, join(dir, 'read.component.html'), server)
        const body = await requestUpdateModule(server, `${componentPath}@ReadComponent`)
        expect(body).toContain(`${edits}`)
        return body
      },
    }
  }

  const enumOf = (value: number) => `export const enum E { A = ${value} }\n`
  const read = (value: number) => `useValue:${value}}`

  it('is what the page was compiled with, until an event for one', async () => {
    const { write, compile, report, update } = await setup('change', {
      'e.ts': "export { E } from './e/value'\n",
      'e/value.ts': enumOf(11),
    })
    expect(await compile()).toContain(read(11))

    write('e/value.ts', enumOf(22))
    // Longer than the files of a page load are apart
    await new Promise((resolve) => setTimeout(resolve, 600))
    expect(await update()).toContain(read(11))
    await report('e/value.ts', 'update')
    expect(await update()).toContain(read(22))

    // The next page load looks at the files again.
    write('e/value.ts', enumOf(33))
    await vi.waitFor(async () => expect(await compile()).toContain(read(33)), {
      timeout: 5000,
      interval: 400,
    })
    expect(await update()).toContain(read(33))
  })

  it('is of the files that are there after one is created or deleted', async () => {
    const { write, compile, report, update } = await setup('create', { 'e/index.ts': enumOf(11) })
    expect(await compile()).toContain(read(11))

    write('e.ts', enumOf(22))
    await report('e.ts', 'create')
    expect(await update()).toContain(read(22))
    rmSync(join(appDir, 'update-reads-create', 'e.ts'))
    await report('e.ts', 'delete')
    expect(await update()).toContain(read(11))
  })
})

describe('inline styles that preprocessing changes', () => {
  const component = (name: string, styles: string, template = '<p>a</p>') => `
import { Component } from '@angular/core';
const COLOR = 'red';
@Component({ selector: 'a-${name}', template: '${template}', styles: ${styles} })
export class ${name} {}
`

  it('compiles a file with styles of another language once', async () => {
    const plugin = getAngularPlugin({ inlineStylesExtension: 'scss' })
    await setupPlugin(plugin, 'build')
    const source = component(
      'Nested',
      "[`.a { .b { color: ${COLOR} } }`, '$c: 1px; .c { top: $c }']",
      '<style>.t { .u { top: 0 } }</style>',
    )
    const path = join(appDir, 'nested-styles.component.ts')
    const once = await transform(plugin, source, path)
    expect(once.errors).toEqual([])
    expect(once.code).toContain('.a[_ngcontent-%COMP%] .b[_ngcontent-%COMP%]')
    // The styles of its template are only known once it is compiled.
    expect(spies.transformAngularFile).toHaveBeenCalledTimes(2)

    spies.transformAngularFile.mockClear()
    const withoutTemplateStyle = source.replace(/<style>.*<\/style>/, '')
    const first = await transform(plugin, withoutTemplateStyle, path)
    expect(spies.transformAngularFile).toHaveBeenCalledTimes(1)

    // The same as when the compiler lists the styles.
    spies.extractComponentUrls.mockResolvedValueOnce({
      templateUrls: [],
      styleUrls: [],
      inlineStyles: [],
    })
    const second = await transform(plugin, withoutTemplateStyle, path)
    expect(spies.transformAngularFile).toHaveBeenCalledTimes(3)
    expect(first.code).toBe(second.code)
  })

  it('reads the styles first once a file had some that changed', async () => {
    const plugin = getAngularPlugin()
    const prefix = {
      postcssPlugin: 'prefix',
      Once(root: any) {
        root.walkDecls('user-select', (decl: any) => {
          decl.cloneBefore({ prop: '-webkit-user-select' })
        })
      },
    }
    await setupPlugin(plugin, 'build', undefined, { postcss: { plugins: [prefix] } })
    const run = async (name: string, styles: string) => {
      spies.transformAngularFile.mockClear()
      spies.extractComponentUrls.mockClear()
      const { code } = await transform(
        plugin,
        component(name, styles),
        join(appDir, `${name}.component.ts`),
      )
      return {
        prefixed: code.includes('-webkit-user-select'),
        reads: spies.extractComponentUrls.mock.calls.length,
        compiles: spies.transformAngularFile.mock.calls.length,
      }
    }
    // Files whose styles stay the same don't pay for the others.
    expect(await run('Same', "'.a { color: red }'")).toEqual({
      prefixed: false,
      reads: 0,
      compiles: 1,
    })
    expect(await run('First', "'.a { user-select: none }'")).toEqual({
      prefixed: true,
      reads: 0,
      compiles: 2,
    })
    expect(await run('Second', "['.b { user-select: none }']")).toEqual({
      prefixed: true,
      reads: 1,
      compiles: 1,
    })
    expect(await run('Third', "'.a { color: red }'")).toEqual({
      prefixed: false,
      reads: 1,
      compiles: 1,
    })
  })

  it('reports a style with an error once', async () => {
    const plugin = getAngularPlugin({ inlineStylesExtension: 'scss' })
    await setupPlugin(plugin, 'build')
    const { errors } = await transform(
      plugin,
      component('Broken', "'.a { color: $nope }'"),
      join(appDir, 'broken-styles.component.ts'),
    )
    expect(errors).toHaveLength(1)
    expect(errors[0]!.match(/Undefined variable/g)).toHaveLength(1)
  })
})
