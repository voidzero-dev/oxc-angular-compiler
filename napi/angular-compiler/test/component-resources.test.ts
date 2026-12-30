/**
 * Tests for how the plugin finds a component's external resources.
 *
 * - `extractComponentUrls` evaluates `templateUrl` / `styleUrl(s)` with the
 *   options the file is transformed with, so a URL held in a `const` imported
 *   from another file is read like ngtsc reads it.
 * - A template's `<link rel="stylesheet" href="...">` is loaded like a
 *   `styleUrl` (ngtsc inlines it into `styles`): the transform reports the
 *   hrefs it was not given, the plugin reads and preprocesses them and
 *   compiles again. Only hrefs that still cannot be read are reported as
 *   COMPONENT_RESOURCE_NOT_FOUND. Link stylesheets are direct styles for HMR,
 *   and the `@ng/component` update module carries them too.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import type { HmrContext, ModuleNode, Plugin } from 'vite'
import { normalizePath, resolveConfig } from 'vite'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const spies = vi.hoisted(() => ({
  extractComponentUrls: undefined as unknown as ReturnType<typeof vi.fn>,
  compileComponentHmrUpdate: undefined as unknown as ReturnType<typeof vi.fn>,
}))

vi.mock('#binding', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#binding')>()
  spies.extractComponentUrls = vi.fn(actual.extractComponentUrls)
  spies.compileComponentHmrUpdate = vi.fn(actual.compileComponentHmrUpdate)
  return { ...actual, ...spies }
})

let tempDir: string
let appDir: string

beforeAll(() => {
  tempDir = realpathSync.native(mkdtempSync(join(tmpdir(), 'component-resources-test-')))
  appDir = join(tempDir, 'src', 'app')
  mkdirSync(join(appDir, 'sub'), { recursive: true })
})

afterAll(() => {
  rmSync(tempDir, { recursive: true, force: true, maxRetries: 5 })
})

beforeEach(() => {
  spies.extractComponentUrls.mockClear()
  spies.compileComponentHmrUpdate.mockClear()
})

function getAngularPlugin(options: PluginOptions = {}) {
  const plugin = angular({ liveReload: true, ...options }).find(
    (candidate) => candidate.name === '@oxc-angular/vite',
  )
  if (!plugin) throw new Error('Failed to find @oxc-angular/vite plugin')
  return plugin
}

function createMockServer() {
  return {
    watcher: {
      add: vi.fn(),
      unwatch: vi.fn(),
      on: vi.fn(),
      prependListener: vi.fn(),
      emit: vi.fn(),
    },
    ws: { send: vi.fn(), on: vi.fn() },
    moduleGraph: { getModuleById: vi.fn(() => null), invalidateModule: vi.fn() },
    middlewares: { use: vi.fn() },
    config: { root: tempDir },
  }
}

async function callPluginHook(hook: any, ...args: unknown[]) {
  if (!hook) return undefined
  if (typeof hook === 'function') return hook(...args)
  return hook.handler(...args)
}

async function setupPlugin(plugin: Plugin, command: 'serve' | 'build') {
  const mockServer = createMockServer()
  await callPluginHook(plugin.config, {}, { command, mode: 'development' })
  const resolved = await resolveConfig(
    { configFile: false, root: tempDir, logLevel: 'silent' },
    command,
  )
  await callPluginHook(plugin.configResolved, resolved)
  if (command === 'serve' && typeof plugin.configureServer === 'function') {
    await (plugin.configureServer as Function)(mockServer)
  }
  return mockServer
}

async function transform(plugin: Plugin, source: string, path: string) {
  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }
  const errors: string[] = []
  const result = (await plugin.transform.handler.call(
    {
      error({ message }: { message: string }) {
        errors.push(message)
      },
      warn() {},
      addWatchFile() {},
    } as any,
    source,
    path,
    {} as any,
  )) as { code: string } | undefined
  return { code: result?.code ?? '', errors }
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
  const req = { url: `/@ng/component?c=${encodeURIComponent(componentId)}&t=${Date.now()}` }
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

/** Silences the plugin's "Failed to read" warnings for files a test leaves out. */
async function withoutWarnings<T>(run: () => Promise<T>): Promise<T> {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
  try {
    return await run()
  } finally {
    warn.mockRestore()
  }
}

describe('resource URLs imported from another file', () => {
  it('loads a templateUrl and styleUrls held in imported constants', async () => {
    writeFileSync(
      join(appDir, 'imported-urls.ts'),
      `export const TEMPLATE_URL = './imported.component.html'\n` +
        `export const STYLE_URLS = ['./imported.component.css']\n`,
    )
    writeFileSync(join(appDir, 'imported.component.html'), '<p>IMPORTED_TEMPLATE_MARKER</p>')
    writeFileSync(join(appDir, 'imported.component.css'), '.IMPORTED_STYLE_MARKER { color: red; }')

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        import { TEMPLATE_URL, STYLE_URLS } from './imported-urls';
        @Component({ selector: 'app-imported', templateUrl: TEMPLATE_URL, styleUrls: STYLE_URLS })
        export class ImportedComponent {}
      `,
      join(appDir, 'imported.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('IMPORTED_TEMPLATE_MARKER')
    expect(code).toContain('IMPORTED_STYLE_MARKER')
  })
})

describe('template stylesheet links', () => {
  it('compiles a link in an external template, relative to the component file', async () => {
    // The template lives in `sub/`; ngtsc resolves its links against the
    // component file all the same.
    writeFileSync(
      join(appDir, 'sub', 'linked.component.html'),
      '<link rel="stylesheet" href="./linked.css"><p>linked</p>',
    )
    writeFileSync(join(appDir, 'linked.css'), '.LINK_STYLE_MARKER { color: blue; }')
    writeFileSync(join(appDir, 'sub', 'linked.css'), '.WRONG_LINK_MARKER { color: red; }')
    writeFileSync(join(appDir, 'linked.component.css'), '.URL_STYLE_MARKER { color: red; }')

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({
          selector: 'app-linked',
          templateUrl: './sub/linked.component.html',
          styleUrl: './linked.component.css',
        })
        export class LinkedComponent {}
      `,
      join(appDir, 'linked.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).not.toContain('WRONG_LINK_MARKER')
    // After the decorator's styleUrl, like ngtsc.
    expect(code).toMatch(/URL_STYLE_MARKER[^\]]*LINK_STYLE_MARKER/)
  })

  it('compiles a link in an inline template without parsing for resource URLs', async () => {
    writeFileSync(join(appDir, 'inline-link.css'), '.INLINE_LINK_MARKER { color: blue; }')

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    const { code, errors } = await transform(
      plugin,
      `
        import { Component } from '@angular/core';
        @Component({
          selector: 'app-inline-link',
          template: '<link rel="stylesheet" href="./inline-link.css"><p>inline</p>',
        })
        export class InlineLinkComponent {}
      `,
      join(appDir, 'inline-link.component.ts'),
    )

    expect(errors).toEqual([])
    expect(code).toContain('INLINE_LINK_MARKER')
    // The link comes from the compiled template, not from the URL parse.
    expect(spies.extractComponentUrls).not.toHaveBeenCalled()
  })

  it('reports only the links that still cannot be read', async () => {
    writeFileSync(join(appDir, 'present-link.css'), '.PRESENT_LINK_MARKER { color: blue; }')

    const plugin = getAngularPlugin()
    await setupPlugin(plugin, 'build')
    const { errors } = await withoutWarnings(() =>
      transform(
        plugin,
        `
          import { Component } from '@angular/core';
          @Component({
            selector: 'app-missing-link',
            template:
              '<link rel="stylesheet" href="./present-link.css">' +
              '<link rel="stylesheet" href="./absent-link.css">',
          })
          export class MissingLinkComponent {}
        `,
        join(appDir, 'missing-link.component.ts'),
      ),
    )

    expect(errors).toHaveLength(1)
    expect(errors[0]).toContain(
      "Could not find stylesheet file './absent-link.css' linked from the template.",
    )
  })

  it('hot-updates the component when a linked stylesheet changes', async () => {
    const stylePath = join(appDir, 'hmr-link.css')
    const componentPath = join(appDir, 'hmr-link.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-hmr-link',
        template: '<link rel="stylesheet" href="./hmr-link.css"><h1>Hello</h1>',
      })
      export class HmrLinkComponent {}
    `
    writeFileSync(stylePath, 'h1 { color: red; }')
    writeFileSync(componentPath, source)

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')
    const { errors } = await transform(plugin, source, componentPath)
    expect(errors).toEqual([])
    expect(server.watcher.add).toHaveBeenCalledWith(stylePath)

    writeFileSync(stylePath, 'h1 { color: green; }')
    await hotUpdate(plugin, stylePath, server)
    const body = await requestUpdateModule(server, `${componentPath}@HmrLinkComponent`)

    expect(body).toContain('color: green')
    expect(body).not.toContain('color: red')
  })

  it('hot-updates the component when a link added by a template edit later changes', async () => {
    const templatePath = join(appDir, 'hmr-new-link.component.html')
    const stylePath = join(appDir, 'hmr-new-link.css')
    const componentPath = join(appDir, 'hmr-new-link.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-hmr-new-link', templateUrl: './hmr-new-link.component.html' })
      export class HmrNewLinkComponent {}
    `
    writeFileSync(templatePath, '<h1>Hello</h1>')
    writeFileSync(stylePath, 'h1 { color: red; }')
    writeFileSync(componentPath, source)
    const componentId = `${componentPath}@HmrNewLinkComponent`
    const componentUpdates = (server: any) =>
      server.ws.send.mock.calls.filter(
        ([message]: any[]) => message?.event === 'angular:component-update',
      ).length

    const plugin = getAngularPlugin()
    const server = await setupPlugin(plugin, 'serve')
    const { errors } = await transform(plugin, source, componentPath)
    expect(errors).toEqual([])
    expect(server.watcher.add).not.toHaveBeenCalledWith(stylePath)

    // The template edit adds the link; only the update module is compiled.
    writeFileSync(templatePath, '<link rel="stylesheet" href="./hmr-new-link.css"><h1>Hello</h1>')
    await hotUpdate(plugin, templatePath, server)
    expect(await requestUpdateModule(server, componentId)).toContain('color: red')
    expect(server.watcher.add).toHaveBeenCalledWith(stylePath)

    // A later edit to the new stylesheet hot-updates the component.
    const updatesBefore = componentUpdates(server)
    writeFileSync(stylePath, 'h1 { color: green; }')
    await hotUpdate(plugin, stylePath, server)
    expect(componentUpdates(server)).toBe(updatesBefore + 1)
    const body = await requestUpdateModule(server, componentId)
    expect(body).toContain('color: green')
    expect(body).not.toContain('color: red')
  })
})

// The files are changed themselves, so they need the id that Vite gives them: with `/` on Windows.
describe('an update of a component with inline styles', () => {
  const component = (template: string, style: string, name = 'InlineComponent') => `
@Component({ selector: 'app-inline', template: '${template}', styles: '${style}' })
export class ${name} {}
`
  const IMPORT = "import { Component } from '@angular/core';"

  it.each([
    ['of the template', component('b', '.a { .b { top: 0 } }')],
    ['of the style', component('a', '.a { .c { top: 0 } }')],
  ])('compiles it once: an edit %s', async (_, edited) => {
    const plugin = getAngularPlugin({ inlineStylesExtension: 'scss' })
    const server = await setupPlugin(plugin, 'serve')
    const path = normalizePath(join(appDir, 'inline.component.ts'))
    const source = IMPORT + component('a', '.a { .b { top: 0 } }')
    writeFileSync(path, source)
    await transform(plugin, source, path)

    writeFileSync(path, IMPORT + edited)
    await hotUpdate(plugin, path, server)
    const update = await requestUpdateModule(server, `${path}@InlineComponent`)
    expect(update).toMatch(/\.a\[_ngcontent-%COMP%\] +\.[bc]\[_ngcontent-%COMP%\]/)
    expect(spies.compileComponentHmrUpdate).toHaveBeenCalledTimes(1)
  })

  it('has the error of a style, and only its own', async () => {
    const plugin = getAngularPlugin({ inlineStylesExtension: 'scss' })
    const server = await setupPlugin(plugin, 'serve')
    const path = normalizePath(join(appDir, 'inline-error.component.ts'))
    const sibling = component('s', '.s { .t { top: 0 } }', 'SiblingComponent')
    const source = IMPORT + sibling + component('a', '.a { .b { top: 0 } }')
    writeFileSync(path, source)
    await transform(plugin, source, path)

    const error = vi.spyOn(console, 'error').mockImplementation(() => {})
    try {
      writeFileSync(path, source.replace('.t {', '.t { left: $nope;').replace("'a'", "'b'"))
      await hotUpdate(plugin, path, server)
      const update = await requestUpdateModule(server, `${path}@InlineComponent`)
      expect(update).toContain('.a[_ngcontent-%COMP%]   .b[_ngcontent-%COMP%]')
      expect(await requestUpdateModule(server, `${path}@SiblingComponent`)).toBe('')
      const sent = server.ws.send.mock.calls.map(([message]) => message)
      expect(sent.at(-1)).toMatchObject({
        type: 'error',
        err: { message: expect.stringContaining('Undefined variable') },
      })
    } finally {
      error.mockRestore()
    }
  })
})
