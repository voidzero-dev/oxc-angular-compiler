/**
 * Tests for handleHotUpdate behavior (Issue #185).
 *
 * The plugin's handleHotUpdate hook must distinguish between:
 * 1. Component resource files (templates/styles) → dispatch component HMR and
 *    keep Vite's modules flowing (a resource can also be imported by a global
 *    stylesheet, which must still hot-update)
 * 2. Non-component files (global CSS, etc.) → let Vite handle normally
 *
 * Previously, the plugin returned [] for ALL .css/.html files, which swallowed
 * HMR updates for global stylesheets and prevented PostCSS/Tailwind from
 * processing changes.
 */
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import type { ErrorPayload, HmrContext, ModuleNode, Plugin } from 'vite'
import { normalizePath, parseSync, resolveConfig } from 'vite'
import { afterAll, beforeAll, describe, it, expect, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'

let tempDir: string
let appDir: string
let templatePath: string
let stylePath: string
let componentPath: string

const COMPONENT_SOURCE = `
  import { Component } from '@angular/core';

  @Component({
    selector: 'app-root',
    templateUrl: './app.component.html',
    styleUrls: ['./app.component.css'],
  })
  export class AppComponent {}
`

beforeAll(() => {
  tempDir = realpathSync.native(mkdtempSync(join(tmpdir(), 'hmr-test-')))
  appDir = join(tempDir, 'src', 'app')
  mkdirSync(appDir, { recursive: true })

  templatePath = join(appDir, 'app.component.html')
  stylePath = join(appDir, 'app.component.css')
  componentPath = join(appDir, 'app.component.ts')

  writeFileSync(templatePath, '<h1>Hello</h1>')
  writeFileSync(stylePath, 'h1 { color: red; }')
  writeFileSync(componentPath, COMPONENT_SOURCE)
})

afterAll(() => {
  rmSync(tempDir, { recursive: true, force: true, maxRetries: 5 })
})

function getAngularPlugin(options: Parameters<typeof angular>[0] = { liveReload: true }) {
  // The ids of components are lowercase on a disk that ignores case. Here they are the same on all.
  const plugin = angular({ caseSensitiveFileNames: true, ...options }).find(
    (candidate) => candidate.name === '@oxc-angular/vite',
  )

  if (!plugin) {
    throw new Error('Failed to find @oxc-angular/vite plugin')
  }

  return plugin
}

function createMockServer() {
  const wsMessages: any[] = []
  const unwatchedFiles = new Set<string>()

  return {
    watcher: {
      unwatch(file: string) {
        unwatchedFiles.add(file)
      },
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
    moduleGraph: {
      getModuleById: vi.fn(() => null),
      invalidateModule: vi.fn(),
    },
    middlewares: {
      use: vi.fn(),
    },
    config: {
      root: tempDir,
    },
    _wsMessages: wsMessages,
    _unwatchedFiles: unwatchedFiles,
  }
}

/**
 * Mock of Vite's mixed module node.
 *
 * `isSelfAccepting` is a prototype getter with no setter on the real node, so
 * the plugin writes the flag to the client-environment node it delegates to.
 * The returned `clientModule` is that node, so a test can assert on it.
 */
function createMockTemplateModule(
  id: string,
  file: string = id,
): {
  module: Partial<ModuleNode>
  clientModule: { isSelfAccepting: boolean }
} {
  const clientModule = { isSelfAccepting: false }
  return {
    module: { id, file, _clientModule: clientModule } as unknown as Partial<ModuleNode>,
    clientModule,
  }
}

function createMockHmrContext(
  file: string,
  modules: Partial<ModuleNode>[] = [],
  server?: any,
): HmrContext {
  return {
    file,
    timestamp: Date.now(),
    modules: modules as ModuleNode[],
    read: async () => '',
    server: server ?? createMockServer(),
  } as HmrContext
}

async function callHandleHotUpdate(
  plugin: Plugin,
  ctx: HmrContext,
): Promise<ModuleNode[] | void | undefined> {
  if (typeof plugin.handleHotUpdate === 'function') {
    return (plugin.handleHotUpdate as Function).call(plugin, ctx)
  }
  return undefined
}

async function callPluginHook<TArgs extends unknown[], TResult>(
  hook:
    | {
        handler: (...args: TArgs) => TResult
      }
    | ((...args: TArgs) => TResult)
    | undefined,
  ...args: TArgs
): Promise<TResult | undefined> {
  if (!hook) return undefined
  if (typeof hook === 'function') return hook(...args)
  return hook.handler(...args)
}

/**
 * Set up a plugin through the full Vite lifecycle so that internal state
 * (watchMode, viteServer, the owners of resources, componentIds) is populated.
 */
async function setupPluginWithServer(plugin: Plugin) {
  const mockServer = createMockServer()

  // config() sets watchMode = true when command === 'serve'
  await callPluginHook(
    plugin.config as Plugin['config'],
    {} as any,
    {
      command: 'serve',
      mode: 'development',
    } as any,
  )

  // configResolved() stores the resolved config
  await callPluginHook(
    plugin.configResolved as Plugin['configResolved'],
    (await resolveConfig({ configFile: false, root: tempDir, logLevel: 'silent' }, 'serve')) as any,
  )

  // configureServer() sets up the custom watcher and stores viteServer
  if (typeof plugin.configureServer === 'function') {
    await (plugin.configureServer as Function)(mockServer)
  }

  // Replace the real fs.watch-based watcher with a no-op to avoid EPERM
  // errors on Windows when temp files are cleaned up. The owners of resources
  // are registered in transform *before* watchFn is called, so handleHotUpdate
  // still finds them.
  ;(mockServer as any).__angularWatchTemplate = () => {}

  return mockServer
}

/**
 * Transform a component that references external template + style files,
 * populating the owners of resources and componentIds.
 */
async function transformComponent(plugin: Plugin, id = componentPath) {
  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }

  const watched: string[] = []
  await plugin.transform.handler.call(
    {
      error() {},
      warn() {},
      addWatchFile(id: string) {
        watched.push(normalizePath(id))
      },
    } as any,
    COMPONENT_SOURCE,
    id,
    {} as any,
  )
  return watched
}

/** Saves the file of components with an edit. Only the components it changes are updated. */
async function editComponents(
  plugin: Plugin,
  server: ReturnType<typeof createMockServer>,
  path: string,
  source: string,
  [from, to]: [from: string, to: string],
) {
  expect(source).toContain(from)
  writeFileSync(path, source.replace(from, to))
  await callHandleHotUpdate(plugin, createMockHmrContext(path, [{ id: path }], server))
}

/** The update defines the component again without styles, which clears the live ones. */
function expectNoStyles(body: string) {
  expect(body).toMatch(/\.ɵcmp = \/\*@__PURE__\*\/ ɵhmr0\.ɵɵdefineComponent\(/)
  const definition = body.slice(body.indexOf('ɵɵdefineComponent('), body.indexOf('ɵsetClass'))
  expect(definition).not.toMatch(/\bstyles\b/)
  expect(definition).toMatch(/\bencapsulation:\s*2\b/)
}

/**
 * A failed update: the page keeps its component, styles included, and shows the
 * error, as with the Angular CLI. The CLI sends an `error` message with the errors
 * of a build and none of its updates.
 */
function expectFailedUpdate(server: ReturnType<typeof createMockServer>, body: string) {
  expect(body).toBe('')
  const errors = server._wsMessages.filter((message) => message.type === 'error')
  expect(errors).toHaveLength(1)
  expect(server._wsMessages).not.toContainEqual(expect.objectContaining({ type: 'full-reload' }))
  expect(server._wsMessages).not.toContainEqual(
    expect.objectContaining({ event: 'angular:invalidate' }),
  )
  return errors[0].err as ErrorPayload['err']
}

/**
 * Invoke the Angular component middleware with a synthetic req/res pair and
 * return the response body. Resolves once `res.end()` is called.
 */
async function invokeAngularMiddleware(
  middleware: (...args: any[]) => void,
  componentId: string,
): Promise<string> {
  const encoded = encodeURIComponent(componentId)
  const req = { url: `/@ng/component?c=${encoded}&t=${Date.now()}` }
  let responseBody = ''
  const res = {
    setHeader() {},
    statusCode: 200,
    end(data: string = '') {
      responseBody = data ?? ''
    },
  }
  await new Promise<void>((resolve) => {
    const wrappedRes = {
      ...res,
      end(data: string = '') {
        res.end(data)
        resolve()
      },
    }
    middleware(req, wrappedRes, resolve)
  })
  return responseBody
}

describe('pendingHmrUpdates race condition', () => {
  // `ng serve` updates the page with an empty template then, and again when the file has text.
  it('serves the template of a file that is empty for longer than a save takes, then its text', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(templatePath, '<h1>Hello!</h1>')
    // Trigger handleHotUpdate for the template → adds componentFile to pendingHmrUpdates
    const componentHtmlFile = normalizePath(templatePath)
    const ctx = createMockHmrContext(componentHtmlFile, [{ id: componentHtmlFile }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    // Extract the encoded component ID that handleHotUpdate broadcast via WS
    const updateMsg = mockServer._wsMessages.find(
      (m: any) => m.event === 'angular:component-update',
    )
    expect(updateMsg, 'expected angular:component-update to be dispatched').toBeDefined()
    const componentId = decodeURIComponent(updateMsg.data.id)

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    expect(middleware, 'expected middleware to be registered').toBeDefined()

    // The truncate phase of a save that takes long.
    writeFileSync(templatePath, '')
    const firstBody = await invokeAngularMiddleware(middleware, componentId)
    expect(firstBody).toContain('decls:0,vars:0')

    // The second write, with its event.
    writeFileSync(templatePath, '<h1>Hello</h1>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(componentHtmlFile, [{ id: componentHtmlFile }], mockServer),
    )
    const secondBody = await invokeAngularMiddleware(middleware, componentId)
    expect(secondBody, 'expected HMR module to be returned on second request').toContain('Hello')

    // Third request, of a page that loads the new code: the pending entry must
    // have been consumed by the second request
    await transformComponent(plugin)
    const thirdBody = await invokeAngularMiddleware(middleware, componentId)
    expect(thirdBody, 'expected pending entry to be consumed after successful HMR').toBe('')
  })

  it('dispatches an HMR event for the component of a multi-component .ts file whose template changes', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Two @Component classes in one file with inline templates.
    const multiComponentPath = join(appDir, 'multi.component.ts')
    const originalSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-first', template: '<div>First</div>' })
      export class FirstComponent {}
      @Component({ selector: 'app-second', template: '<div>Second</div>' })
      export class SecondComponent {}
    `
    writeFileSync(multiComponentPath, originalSource)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      originalSource,
      multiComponentPath,
      {} as any,
    )

    // Edit only FirstComponent's template: the rest of the file is as it was,
    // so the HMR (not full-reload) branch fires.
    const editedSource = originalSource.replace('<div>First</div>', '<div>First Edited</div>')
    writeFileSync(multiComponentPath, editedSource)

    const ctx = createMockHmrContext(multiComponentPath, [{ id: multiComponentPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    // Only that component receives an HMR event: an update creates the views
    // of a component again, and what is in them loses its state.
    const updateMsgs = mockServer._wsMessages.filter(
      (m: any) => m.event === 'angular:component-update',
    )
    const componentIds = updateMsgs.map((m: any) => decodeURIComponent(m.data.id))
    expect(componentIds).toEqual([`${multiComponentPath}@FirstComponent`])

    // The plugin must NOT have dispatched a full reload.
    const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
    expect(fullReload, 'expected no full-reload for inline template change').toBeUndefined()
  })

  it('serves the correct per-component HMR module via the @ng/component endpoint', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const multiComponentPath = join(appDir, 'multi-endpoint.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-a', template: '<p>A</p>' })
      export class AComponent {}
      @Component({ selector: 'app-b', template: '<p>B</p>' })
      export class BComponent {}
    `
    writeFileSync(multiComponentPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      multiComponentPath,
      {} as any,
    )

    // Trigger a hot update so both components are queued in pendingHmrUpdates.
    const edited = source.replace('<p>A</p>', '<p>A!</p>').replace('<p>B</p>', '<p>B!</p>')
    writeFileSync(multiComponentPath, edited)
    const ctx = createMockHmrContext(multiComponentPath, [{ id: multiComponentPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    expect(middleware, 'expected middleware to be registered').toBeDefined()

    // Request the HMR module for BOTH components — each should resolve with
    // a non-empty payload that mentions its own className.
    const aBody = await invokeAngularMiddleware(middleware, `${multiComponentPath}@AComponent`)
    const bBody = await invokeAngularMiddleware(middleware, `${multiComponentPath}@BComponent`)

    expect(aBody, 'expected non-empty HMR body for AComponent').not.toBe('')
    expect(bBody, 'expected non-empty HMR body for BComponent').not.toBe('')
    expect(aBody).toContain('AComponent')
    expect(bBody).toContain('BComponent')
  })

  it('serves the HMR module for a component whose path contains @', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const scopedDir = join(tempDir, 'packages', '@company', 'app')
    mkdirSync(scopedDir, { recursive: true })
    const scopedPath = join(scopedDir, 'scoped.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-scoped', template: '<p>S</p>' })
      export class ScopedComponent {}
    `
    writeFileSync(scopedPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      scopedPath,
      {} as any,
    )

    writeFileSync(scopedPath, source.replace('<p>S</p>', '<p>S!</p>'))
    const ctx = createMockHmrContext(scopedPath, [{ id: scopedPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    const body = await invokeAngularMiddleware(middleware, `${scopedPath}@ScopedComponent`)

    expect(body).toContain('function ScopedComponent_UpdateMetadata(ScopedComponent')
    expect(parseSync('hmr.js', body).errors).toEqual([])
  })

  it('serves the HMR module for a component whose path contains %', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const percentDir = join(tempDir, 'packages', '100%', 'app')
    mkdirSync(percentDir, { recursive: true })
    const percentPath = join(percentDir, 'percent.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-pct', template: '<p>P</p>' })
      export class PercentComponent {}
    `
    writeFileSync(percentPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      percentPath,
      {} as any,
    )

    writeFileSync(percentPath, source.replace('<p>P</p>', '<p>P!</p>'))
    const ctx = createMockHmrContext(percentPath, [{ id: percentPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    // The middleware must decode the `c` param exactly once: a literal `%` in
    // the path survives one decode but turns into an escape sequence under two.
    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    const body = await invokeAngularMiddleware(middleware, `${percentPath}@PercentComponent`)

    expect(body).toContain('function PercentComponent_UpdateMetadata(PercentComponent')
    expect(parseSync('hmr.js', body).errors).toEqual([])
  })

  it('dispatches HMR for the component whose inline styles change', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const multiStylesPath = join(appDir, 'multi-styles.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-x', template: '<x/>', styles: ['.x { color: red }'] })
      export class XComponent {}
      @Component({ selector: 'app-y', template: '<y/>', styles: ['.y { color: blue }'] })
      export class YComponent {}
    `
    writeFileSync(multiStylesPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      multiStylesPath,
      {} as any,
    )

    // Edit only YComponent's styles.
    writeFileSync(multiStylesPath, source.replace('.y { color: blue }', '.y { color: green }'))

    const ctx = createMockHmrContext(multiStylesPath, [{ id: multiStylesPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const componentIds = mockServer._wsMessages
      .filter((m: any) => m.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
    expect(componentIds).toEqual([`${multiStylesPath}@YComponent`])

    const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
    expect(fullReload, 'expected no full-reload for inline styles change').toBeUndefined()
  })

  it('dispatches HMR for the component of a multi-component file whose template file changes', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Two components in one file, each with its own templateUrl.
    const externalDir = appDir
    const firstHtmlPath = join(externalDir, 'first.component.html')
    const secondHtmlPath = join(externalDir, 'second.component.html')
    const multiUrlPath = join(externalDir, 'multi-url.component.ts')
    writeFileSync(firstHtmlPath, '<p>First</p>')
    writeFileSync(secondHtmlPath, '<p>Second</p>')

    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-first', templateUrl: './first.component.html' })
      export class FirstComponent {}
      @Component({ selector: 'app-second', templateUrl: './second.component.html' })
      export class SecondComponent {}
    `
    writeFileSync(multiUrlPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      multiUrlPath,
      {} as any,
    )

    // Edit just first.component.html, which only FirstComponent has.
    writeFileSync(firstHtmlPath, '<p>First edited</p>')
    const ctx = createMockHmrContext(
      normalizePath(firstHtmlPath),
      [{ id: normalizePath(firstHtmlPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const componentIds = mockServer._wsMessages
      .filter((m: any) => m.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
    expect(componentIds).toEqual([`${multiUrlPath}@FirstComponent`])
  })

  it('consumes a stale pending slot when the requested className is no longer in the file', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const stalePath = join(appDir, 'stale.component.ts')
    const originalSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-keep', template: '<keep/>' })
      export class KeepComponent {}
      @Component({ selector: 'app-drop', template: '<drop/>' })
      export class DropComponent {}
    `
    writeFileSync(stalePath, originalSource)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      originalSource,
      stalePath,
      {} as any,
    )

    // Trigger an HMR-eligible edit so a pending entry is queued for both
    // components (including DropComponent).
    writeFileSync(stalePath, originalSource.replace('<keep/>', '<keep-edited/>'))
    const ctx = createMockHmrContext(stalePath, [{ id: stalePath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    // Now re-transform with DropComponent removed. The prune logic must drop
    // the cached pending entry for DropComponent so a later request for it
    // doesn't loop.
    const reducedSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-keep', template: '<keep-edited/>' })
      export class KeepComponent {}
    `
    writeFileSync(stalePath, reducedSource)
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      reducedSource,
      stalePath,
      {} as any,
    )

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]

    // A request for the now-gone DropComponent must return '' and NOT trigger
    // a phantom HMR module / error / invalidate event.
    const dropBody = await invokeAngularMiddleware(middleware, `${stalePath}@DropComponent`)
    expect(dropBody).toBe('')
    // A second request must also return '' (pending slot consumed first time).
    const dropBody2 = await invokeAngularMiddleware(middleware, `${stalePath}@DropComponent`)
    expect(dropBody2).toBe('')
  })

  it('prunes only the removed class when the file path contains @', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const scopedDir = join(tempDir, 'packages', '@company', 'prune')
    mkdirSync(scopedDir, { recursive: true })
    const stalePath = join(scopedDir, 'stale.component.ts')
    const originalSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-keep', template: '<keep/>' })
      export class KeepComponent {}
      @Component({ selector: 'app-drop', template: '<drop/>' })
      export class DropComponent {}
    `
    writeFileSync(stalePath, originalSource)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      originalSource,
      stalePath,
      {} as any,
    )

    writeFileSync(stalePath, originalSource.replace('<keep/>', '<keep-edited/>'))
    const ctx = createMockHmrContext(stalePath, [{ id: stalePath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const reducedSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-keep', template: '<keep-edited/>' })
      export class KeepComponent {}
    `
    writeFileSync(stalePath, reducedSource)
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      reducedSource,
      stalePath,
      {} as any,
    )

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]

    expect(await invokeAngularMiddleware(middleware, `${stalePath}@DropComponent`)).toBe('')
    const keepBody = await invokeAngularMiddleware(middleware, `${stalePath}@KeepComponent`)
    expect(keepBody).toContain('function KeepComponent_UpdateMetadata(KeepComponent')
    expect(keepBody).toContain('keep-edited')
  })

  it('triggers full reload when a multi-component .ts changes outside template/styles', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const multiReloadPath = join(appDir, 'multi-reload.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-r1', template: '<r1/>' })
      export class R1Component { value = 1; }
      @Component({ selector: 'app-r2', template: '<r2/>' })
      export class R2Component {}
    `
    writeFileSync(multiReloadPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      multiReloadPath,
      {} as any,
    )

    // Change a class member, NOT the template/styles. The stripped form will
    // differ from the cached one → full reload, no HMR.
    writeFileSync(multiReloadPath, source.replace('value = 1', 'value = 2'))

    const ctx = createMockHmrContext(multiReloadPath, [{ id: multiReloadPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const componentUpdates = mockServer._wsMessages.filter(
      (m: any) => m.event === 'angular:component-update',
    )
    expect(
      componentUpdates,
      'expected no component-update events for non-template change',
    ).toHaveLength(0)

    const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
    expect(fullReload, 'expected a full-reload event').toBeDefined()
  })

  // An editor's "save all" writes the template and the class one right after the other.
  it('triggers full reload for a class change while a template update is pending', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    const component = normalizePath(componentPath)
    const template = normalizePath(templatePath)
    await transformComponent(plugin, component)
    const save = (file: string) =>
      callHandleHotUpdate(plugin, createMockHmrContext(file, [{ id: file }], mockServer))
    const updates = () => mockServer._wsMessages.map((m: any) => m.event ?? m.type)
    try {
      writeFileSync(templatePath, '<h1>Hello!</h1>')
      await save(template)
      expect(updates()).toEqual(['angular:component-update'])

      // Saved with the same class: no reload.
      await save(component)
      expect(updates()).not.toContain('full-reload')

      writeFileSync(componentPath, COMPONENT_SOURCE.replace('{}', '{ added = 1 }'))
      expect(await save(component)).toEqual([])
      expect(updates().at(-1)).toBe('full-reload')

      // The reload compiles the new template, so no update is left to serve.
      const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]![0]
      expect(await invokeAngularMiddleware(middleware, `${component}@AppComponent`)).toBe('')
    } finally {
      writeFileSync(componentPath, COMPONENT_SOURCE)
      writeFileSync(templatePath, '<h1>Hello</h1>')
    }
  })

  it("triggers full reload when only another library's @Component template changes", async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // `Widget`'s `@Component` comes from another library, so it isn't
    // compiled: its template isn't one HMR can replace.
    const mixedPath = join(appDir, 'mixed.component.ts')
    const source = `
      import * as ng from '@angular/core';
      import { Component } from './widgets';
      @ng.Component({ selector: 'app-first', template: '<div>First</div>' })
      export class FirstComponent {}
      @Component({ selector: 'x-widget', template: '<div>Widget</div>' })
      export class Widget {}
    `
    writeFileSync(mixedPath, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      mixedPath,
      {} as any,
    )

    writeFileSync(mixedPath, source.replace('<div>Widget</div>', '<div>Widget Edited</div>'))

    const ctx = createMockHmrContext(mixedPath, [{ id: mixedPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const componentUpdates = mockServer._wsMessages.filter(
      (m: any) => m.event === 'angular:component-update',
    )
    expect(componentUpdates).toHaveLength(0)
    const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
    expect(fullReload, 'expected a full-reload event').toBeDefined()
  })

  // The compiler takes a `@Component` imported from `@angular/core` under any
  // name, so an inline template or styles edit to one HMRs whatever the
  // decorator is spelled as.
  it.each([
    ['a named import', `import { Component } from '@angular/core';`, 'Component'],
    ['an aliased import', `import { Component as Cmp } from '@angular/core';`, 'Cmp'],
    ['a namespace import', `import * as ng from '@angular/core';`, 'ng.Component'],
    ['a spaced namespace import', `import * as ng from '@angular/core';`, 'ng . Component'],
  ])(
    'dispatches HMR for an inline template / styles edit of a component decorated through %s',
    async (_, importLine, decorator) => {
      const plugin = getAngularPlugin()
      const mockServer = await setupPluginWithServer(plugin)

      const path = join(appDir, `spelled-${decorator.replace(/\W/g, '')}.component.ts`)
      const source = `
      ${importLine}
      @${decorator}({ selector: 'app-first', template: '<div>First</div>', styles: ['.a{}'] })
      export class FirstComponent {}
    `
      writeFileSync(path, source)

      if (!plugin.transform || typeof plugin.transform === 'function') {
        throw new Error('Expected plugin transform handler')
      }
      await plugin.transform.handler.call(
        { error() {}, warn() {}, addWatchFile() {} } as any,
        source,
        path,
        {} as any,
      )

      writeFileSync(
        path,
        source.replace('<div>First</div>', '<div>Edited</div>').replace('.a{}', '.b{}'),
      )
      const ctx = createMockHmrContext(path, [{ id: path }], mockServer)
      await callHandleHotUpdate(plugin, ctx)

      const componentIds = mockServer._wsMessages
        .filter((m: any) => m.event === 'angular:component-update')
        .map((m: any) => decodeURIComponent(m.data.id))
      expect(componentIds).toEqual([`${path}@FirstComponent`])
      const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
      expect(fullReload, 'expected no full-reload for inline template change').toBeUndefined()
    },
  )

  // Only the decorator the compiler took is emptied: another library's
  // `@Component` on the same class keeps its template, so editing it reloads.
  it.each([
    ['the compiled decorator', '<div>Angular</div>', 'hmr'],
    ["another library's decorator on the same class", '<div>Widget</div>', 'reload'],
  ])('edit to the template of %s', async (_, edited, expected) => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const path = join(appDir, `two-decorators-${expected}.component.ts`)
    const source = `
      import * as ng from '@angular/core';
      import { Component } from './widgets';
      @Component({ selector: 'x-widget', template: '<div>Widget</div>' })
      @ng.Component({ selector: 'app-first', template: '<div>Angular</div>' })
      export class FirstComponent {}
    `
    writeFileSync(path, source)

    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      path,
      {} as any,
    )

    writeFileSync(path, source.replace(edited, '<div>Edited</div>'))
    const ctx = createMockHmrContext(path, [{ id: path }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const updates = mockServer._wsMessages.filter(
      (m: any) => m.event === 'angular:component-update',
    )
    const fullReload = mockServer._wsMessages.find((m: any) => m.type === 'full-reload')
    if (expected === 'hmr') {
      expect(updates).toHaveLength(1)
      expect(fullReload).toBeUndefined()
    } else {
      expect(updates).toHaveLength(0)
      expect(fullReload).toBeDefined()
    }
  })

  it('consumes pending entry and shows the error when an update fails', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(templatePath, '<h1>Hello!</h2>')
    const componentHtmlFile = normalizePath(templatePath)
    const ctx = createMockHmrContext(componentHtmlFile, [{ id: componentHtmlFile }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    const updateMsg = mockServer._wsMessages.find(
      (m: any) => m.event === 'angular:component-update',
    )
    expect(updateMsg, 'expected angular:component-update to be dispatched').toBeDefined()
    const componentId = decodeURIComponent(updateMsg.data.id)

    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    expect(middleware, 'expected middleware to be registered').toBeDefined()

    try {
      const errorBody = await invokeAngularMiddleware(middleware, componentId)
      expect(expectFailedUpdate(mockServer, errorBody).message).toContain('NG5002')

      // The pending entry must have been consumed: without another event, the next request
      // compiles nothing, although that would give an update now.
      writeFileSync(templatePath, '<h1>Hello!</h1>')
      expect(await invokeAngularMiddleware(middleware, componentId)).toBe('')
    } finally {
      writeFileSync(templatePath, '<h1>Hello</h1>')
    }
  })

  it('keeps the pending entry and shows no error while the component is gone', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(templatePath, '<h1>Hello!</h1>')
    const componentHtmlFile = normalizePath(templatePath)
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(componentHtmlFile, [{ id: componentHtmlFile }], mockServer),
    )
    const updateMsg = mockServer._wsMessages.find(
      (m: any) => m.event === 'angular:component-update',
    )
    const componentId = decodeURIComponent(updateMsg.data.id)
    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]

    const hiddenPath = componentPath + '.hidden'
    renameSync(componentPath, hiddenPath)
    try {
      expect(await invokeAngularMiddleware(middleware, componentId)).toBe('')
      expect(mockServer._wsMessages).not.toContainEqual(expect.objectContaining({ type: 'error' }))
      renameSync(hiddenPath, componentPath)
      expect(await invokeAngularMiddleware(middleware, componentId)).toContain('Hello!')
    } finally {
      if (existsSync(hiddenPath)) renameSync(hiddenPath, componentPath)
      writeFileSync(templatePath, '<h1>Hello</h1>')
    }
  })

  it('names the templateUrl and position of a template error, like the transform', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(templatePath, '<h1>\n</h2>')
    try {
      const componentHtmlFile = normalizePath(templatePath)
      await callHandleHotUpdate(
        plugin,
        createMockHmrContext(componentHtmlFile, [{ id: componentHtmlFile }], mockServer),
      )
      const updateMsg = mockServer._wsMessages.find(
        (m: any) => m.event === 'angular:component-update',
      )
      const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
      const body = await invokeAngularMiddleware(middleware, decodeURIComponent(updateMsg.data.id))
      const { message, loc, frame } = expectFailedUpdate(mockServer, body)
      expect(message).toMatch(/^NG5002: .*\n\.\/app\.component\.html:2:1$/)
      expect(loc).toEqual({ file: templatePath, line: 2, column: 0 })
      expect(frame).toBe('1  |  <h1>\n2  |  </h2>\n   |  ^')
    } finally {
      writeFileSync(templatePath, '<h1>Hello</h1>')
    }
  })
})

describe('handleHotUpdate - Issue #185', () => {
  it('should let non-component CSS files pass through to Vite HMR', async () => {
    const plugin = getAngularPlugin()
    await setupPluginWithServer(plugin)

    // A global CSS file (not referenced by any component's styleUrls)
    const globalCssFile = normalizePath(join(tempDir, 'src', 'styles.css'))
    const mockModules = [{ id: globalCssFile }]
    const ctx = createMockHmrContext(globalCssFile, mockModules)

    const result = await callHandleHotUpdate(plugin, ctx)

    // Non-component CSS should NOT be swallowed — either undefined (pass through)
    // or the original modules array, but NOT an empty array
    if (result !== undefined) {
      expect(result).toEqual(mockModules)
    }
  })

  it('should dispatch angular:component-update for component CSS files', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(stylePath, 'h1 { color: blue; }')
    // The component's CSS file IS in styleComponentOwners
    const componentCssFile = normalizePath(stylePath)
    const mockModules = [{ id: componentCssFile }]
    const ctx = createMockHmrContext(componentCssFile, mockModules, mockServer)

    const result = await callHandleHotUpdate(plugin, ctx)

    // Component HMR is dispatched, and Vite's modules are preserved for the
    // default pipeline (e.g. a global stylesheet importing the same file).
    expect(result).toEqual(mockModules)
    expect(mockServer._wsMessages).toContainEqual(
      expect.objectContaining({ type: 'custom', event: 'angular:component-update' }),
    )
    writeFileSync(stylePath, 'h1 { color: red; }')
  })

  it('should dispatch angular:component-update for component template HTML files', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    writeFileSync(templatePath, '<h1>Hello!</h1>')
    // The component's HTML template IS in templateComponentOwners.
    // `_clientModule` mirrors Vite's mixed module node: `isSelfAccepting` is
    // a prototype getter there, so the flag lands on the client node.
    const componentHtmlFile = normalizePath(templatePath)
    const { module: templateModule, clientModule } = createMockTemplateModule(componentHtmlFile)
    const ctx = createMockHmrContext(componentHtmlFile, [templateModule], mockServer)

    const result = await callHandleHotUpdate(plugin, ctx)

    // Component HMR is dispatched, and the template module becomes its own
    // HMR boundary. Without that, Vite sends a `full-reload` for the changed
    // `.html` on top of the update we just dispatched — and that reload is
    // unconditional in `middlewareMode`, where its path is `*`.
    // See https://github.com/voidzero-dev/oxc-angular-compiler/issues/443.
    expect(result).toEqual([templateModule])
    expect(clientModule.isSelfAccepting).toBe(true)
    expect(mockServer._wsMessages).toContainEqual(
      expect.objectContaining({ type: 'custom', event: 'angular:component-update' }),
    )
    writeFileSync(templatePath, '<h1>Hello</h1>')
  })

  it('should not mark a postfixed variant of the template as self-accepting', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)
    await transformComponent(plugin)

    // Vite sets `file` to `cleanUrl(id)`, so a browser-imported
    // `./app.component.html?raw` is filed under the template's path and shows
    // up in `ctx.modules` alongside the node `addWatchFile` created.
    const componentHtmlFile = normalizePath(templatePath)
    const bare = createMockTemplateModule(componentHtmlFile)
    const raw = createMockTemplateModule(`${componentHtmlFile}?raw`, componentHtmlFile)
    const ctx = createMockHmrContext(componentHtmlFile, [bare.module, raw.module], mockServer)

    await callHandleHotUpdate(plugin, ctx)

    // Only the template itself becomes the boundary.
    expect(bare.clientModule.isSelfAccepting).toBe(true)
    // The `?raw` variant has real importers holding its value. Stopping
    // propagation there would leave them with a stale string, because the
    // browser has no `import.meta.hot.accept` handler for it.
    expect(raw.clientModule.isSelfAccepting).toBe(false)
  })

  it('should not mark non-component HTML as self-accepting', async () => {
    const plugin = getAngularPlugin()
    await setupPluginWithServer(plugin)

    // index.html must keep reloading the page — it is not hot-swappable.
    const indexHtml = normalizePath(join(tempDir, 'index.html'))
    const { module: indexModule, clientModule } = createMockTemplateModule(indexHtml)
    const ctx = createMockHmrContext(indexHtml, [indexModule])

    const result = await callHandleHotUpdate(plugin, ctx)

    expect(result).toEqual([indexModule])
    expect(clientModule.isSelfAccepting).toBe(false)
  })

  it('should not swallow non-resource HTML files', async () => {
    const plugin = getAngularPlugin()
    await setupPluginWithServer(plugin)

    // index.html is NOT a component template
    const indexHtml = normalizePath(join(tempDir, 'index.html'))
    const mockModules = [{ id: indexHtml }]
    const ctx = createMockHmrContext(indexHtml, mockModules)

    const result = await callHandleHotUpdate(plugin, ctx)

    // Non-component HTML should pass through, not be swallowed
    if (result !== undefined) {
      expect(result).toEqual(mockModules)
    }
  })

  it('should trigger full-reload for plain (non-component) .ts files', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // src/utils.ts is a plain TS module — Angular's runtime HMR can't
    // refresh captured module bindings, so the only correct fallback is a
    // full reload (matches Angular CLI behavior).
    const utilFile = normalizePath(join(tempDir, 'src', 'utils.ts'))
    const mockModules = [{ id: utilFile }]
    const ctx = createMockHmrContext(utilFile, mockModules, mockServer)

    const result = await callHandleHotUpdate(plugin, ctx)

    expect(result).toEqual([])
    expect(mockServer._wsMessages).toContainEqual(expect.objectContaining({ type: 'full-reload' }))
  })

  it('should ignore .ts files in node_modules', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const depFile = normalizePath(join(tempDir, 'node_modules', 'foo', 'index.ts'))
    const mockModules = [{ id: depFile }]
    const ctx = createMockHmrContext(depFile, mockModules, mockServer)

    const result = await callHandleHotUpdate(plugin, ctx)

    // Should fall through to Vite's default HMR — never trigger a reload
    // for vendor code.
    expect(mockServer._wsMessages).not.toContainEqual(
      expect.objectContaining({ type: 'full-reload' }),
    )
    if (result !== undefined) {
      expect(result).toEqual(mockModules)
    }
  })

  it('should not act when liveReload is disabled', async () => {
    const plugin = getAngularPlugin({ liveReload: false })
    const mockServer = await setupPluginWithServer(plugin)

    const utilFile = normalizePath(join(tempDir, 'src', 'utils.ts'))
    const ctx = createMockHmrContext(utilFile, [{ id: utilFile }], mockServer)

    await callHandleHotUpdate(plugin, ctx)

    // No HMR or full-reload should be sent when liveReload is off.
    expect(mockServer._wsMessages).toHaveLength(0)
  })

  it('should stop the update of a template when liveReload is disabled', async () => {
    const plugin = getAngularPlugin({ liveReload: false })
    const mockServer = await setupPluginWithServer(plugin)

    const watched = await transformComponent(plugin)

    // Without the graph edge, Vite would reload the page for an `.html` file
    // that has no module (path `*` in middleware mode). With it, Vite would
    // for the component that imports the template, unless the template accepts
    // the update.
    const file = normalizePath(templatePath)
    expect(new Set(watched)).toEqual(new Set([file]))
    const { module, clientModule } = createMockTemplateModule(file)
    const graphNode = Object.assign(module, { isSelfAccepting: false, importers: new Set() })
    const ctx = createMockHmrContext(file, [graphNode], mockServer)
    expect(await callHandleHotUpdate(plugin, ctx)).toEqual([graphNode])
    expect(clientModule.isSelfAccepting).toBe(true)
    expect(mockServer._wsMessages).toHaveLength(0)
  })

  it('should add a template graph edge when liveReload is enabled', async () => {
    const plugin = getAngularPlugin()
    await setupPluginWithServer(plugin)

    const watched = await transformComponent(plugin)

    expect(watched).toContain(normalizePath(templatePath))
  })
})

describe('handleHotUpdate for a templateUrl shared across component files - Issue #445', () => {
  const componentSource = (selector: string, className: string, templateUrl: string) => `
    import { Component } from '@angular/core';
    @Component({ selector: '${selector}', templateUrl: './${templateUrl}' })
    export class ${className} {}
  `

  async function transformSharedComponent(plugin: Plugin, source: string, path: string) {
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      path,
      {} as any,
    )
  }

  function componentUpdateIds(server: any): string[] {
    return server._wsMessages
      .filter((m: any) => m.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
  }

  it('dispatches HMR to every component file sharing the template', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sharedHtmlPath = join(appDir, 'shared-owners.component.html')
    const alphaPath = join(appDir, 'shared-owner-alpha.component.ts')
    const betaPath = join(appDir, 'shared-owner-beta.component.ts')
    writeFileSync(sharedHtmlPath, '<p>Shared</p>')

    const alphaSource = componentSource(
      'app-shared-a',
      'AlphaComponent',
      'shared-owners.component.html',
    )
    const betaSource = componentSource(
      'app-shared-b',
      'BetaComponent',
      'shared-owners.component.html',
    )
    writeFileSync(alphaPath, alphaSource)
    writeFileSync(betaPath, betaSource)

    await transformSharedComponent(plugin, alphaSource, alphaPath)
    await transformSharedComponent(plugin, betaSource, betaPath)

    // Editing the shared template must update BOTH owner files, not just the
    // last-transformed one.
    writeFileSync(sharedHtmlPath, '<p>Shared edited</p>')
    const ctx = createMockHmrContext(
      normalizePath(sharedHtmlPath),
      [{ id: normalizePath(sharedHtmlPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const componentIds = componentUpdateIds(mockServer)
    expect(componentIds).toContain(`${alphaPath}@AlphaComponent`)
    expect(componentIds).toContain(`${betaPath}@BetaComponent`)
  })

  it('dispatches HMR to remaining owners when one owner switches templates', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sharedHtmlPath = join(appDir, 'shared-prune.component.html')
    const betaOwnHtmlPath = join(appDir, 'shared-prune-own.component.html')
    const alphaPath = join(appDir, 'prune-owner-alpha.component.ts')
    const betaPath = join(appDir, 'prune-owner-beta.component.ts')
    writeFileSync(sharedHtmlPath, '<p>Shared</p>')
    writeFileSync(betaOwnHtmlPath, '<p>Own</p>')

    const alphaSource = componentSource(
      'app-prune-a',
      'AlphaComponent',
      'shared-prune.component.html',
    )
    const betaSource = componentSource(
      'app-prune-b',
      'BetaComponent',
      'shared-prune.component.html',
    )
    writeFileSync(alphaPath, alphaSource)
    writeFileSync(betaPath, betaSource)

    await transformSharedComponent(plugin, alphaSource, alphaPath)
    await transformSharedComponent(plugin, betaSource, betaPath)

    // Beta switches to its own template; its prune removes it from the owners
    // of the shared template.
    const betaSwitchedSource = componentSource(
      'app-prune-b',
      'BetaComponent',
      'shared-prune-own.component.html',
    )
    writeFileSync(betaPath, betaSwitchedSource)
    await transformSharedComponent(plugin, betaSwitchedSource, betaPath)

    // Editing the shared template must still update Alpha.
    writeFileSync(sharedHtmlPath, '<p>Shared edited</p>')
    const ctx = createMockHmrContext(
      normalizePath(sharedHtmlPath),
      [{ id: normalizePath(sharedHtmlPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const componentIds = componentUpdateIds(mockServer)
    expect(componentIds).toContain(`${alphaPath}@AlphaComponent`)
    expect(componentIds).not.toContain(`${betaPath}@BetaComponent`)
  })

  it('marks the shared template module self-accepting when dispatching to every owner', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sharedHtmlPath = join(appDir, 'shared-accept.component.html')
    const alphaPath = join(appDir, 'accept-owner-alpha.component.ts')
    const betaPath = join(appDir, 'accept-owner-beta.component.ts')
    writeFileSync(sharedHtmlPath, '<p>Shared</p>')

    const alphaSource = componentSource(
      'app-accept-a',
      'AlphaComponent',
      'shared-accept.component.html',
    )
    const betaSource = componentSource(
      'app-accept-b',
      'BetaComponent',
      'shared-accept.component.html',
    )
    writeFileSync(alphaPath, alphaSource)
    writeFileSync(betaPath, betaSource)

    await transformSharedComponent(plugin, alphaSource, alphaPath)
    await transformSharedComponent(plugin, betaSource, betaPath)

    writeFileSync(sharedHtmlPath, '<p>Shared, edited</p>')
    const normalizedShared = normalizePath(sharedHtmlPath)
    const { module: templateModule, clientModule } = createMockTemplateModule(normalizedShared)
    const ctx = createMockHmrContext(normalizedShared, [templateModule], mockServer)

    const result = await callHandleHotUpdate(plugin, ctx)

    // The multi-owner dispatch must keep the template as its own HMR boundary
    // (issue #443) while updating both owners.
    expect(result).toEqual([templateModule])
    expect(clientModule.isSelfAccepting).toBe(true)
    const componentIds = componentUpdateIds(mockServer)
    expect(componentIds).toContain(`${alphaPath}@AlphaComponent`)
    expect(componentIds).toContain(`${betaPath}@BetaComponent`)
  })

  it.each(['svg', 'htm', 'txt', 'xhtml'])(
    'dispatches HMR for an edited .%s templateUrl and compiles it again',
    async (extension) => {
      const plugin = getAngularPlugin()
      const mockServer = await setupPluginWithServer(plugin)
      const template = join(appDir, `icon.${extension}`)
      const owner = join(appDir, `icon-${extension}.component.ts`)
      const source = componentSource('app-icon', 'IconComponent', `icon.${extension}`)
      writeFileSync(template, '<svg><title>before</title></svg>')
      writeFileSync(owner, source)
      await transformSharedComponent(plugin, source, owner)

      writeFileSync(template, '<svg><title>after</title></svg>')
      const file = normalizePath(template)
      // An import of the file (`import url from './icon.svg'`) still gets Vite's update.
      const { module, clientModule } = createMockTemplateModule(`${file}?url`, file)
      const modules = await callHandleHotUpdate(
        plugin,
        createMockHmrContext(file, [module], mockServer),
      )
      expect(modules).toEqual([module])
      expect(clientModule.isSelfAccepting).toBe(false)
      expect(componentUpdateIds(mockServer)).toEqual([`${owner}@IconComponent`])

      const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]![0]
      const update = await invokeAngularMiddleware(middleware, `${owner}@IconComponent`)
      expect(update).toContain('after')
      expect(update).not.toContain('before')
    },
  )

  it('dispatches HMR for a templateUrl that does not end in .html', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // A templateUrl may point at ANY file — resolveResources reads it with no
    // extension check. Ownership must be tracked by ROLE (declared as a
    // templateUrl), not by file extension. This .css file is nobody's styleUrl.
    const oddTemplatePath = join(appDir, 'odd-tpl.view.css')
    const htmlTemplatePath = join(appDir, 'odd-guard.component.html')
    const oddOwnerPath = join(appDir, 'odd-owner.component.ts')
    const htmlOwnerPath = join(appDir, 'odd-guard.component.ts')
    writeFileSync(oddTemplatePath, '<p>ODD_TPL_MARKER</p>')
    writeFileSync(htmlTemplatePath, '<p>ODD_GUARD_MARKER</p>')

    const oddSource = componentSource('app-odd', 'OddComponent', 'odd-tpl.view.css')
    const htmlSource = componentSource(
      'app-odd-guard',
      'HtmlGuardComponent',
      'odd-guard.component.html',
    )
    writeFileSync(oddOwnerPath, oddSource)
    writeFileSync(htmlOwnerPath, htmlSource)

    await transformSharedComponent(plugin, oddSource, oddOwnerPath)
    await transformSharedComponent(plugin, htmlSource, htmlOwnerPath)

    // Editing the .css-named template must dispatch to its owner.
    writeFileSync(oddTemplatePath, '<p>ODD_TPL_MARKER edited</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(oddTemplatePath),
        [{ id: normalizePath(oddTemplatePath) }],
        mockServer,
      ),
    )
    expect(componentUpdateIds(mockServer)).toContain(`${oddOwnerPath}@OddComponent`)

    // Guard: a plain .html templateUrl still dispatches through the same path.
    writeFileSync(htmlTemplatePath, '<p>ODD_GUARD_MARKER edited</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(htmlTemplatePath),
        [{ id: normalizePath(htmlTemplatePath) }],
        mockServer,
      ),
    )
    expect(componentUpdateIds(mockServer)).toContain(`${htmlOwnerPath}@HtmlGuardComponent`)
  })
})

describe('handleHotUpdate for a resource used in two decorator roles - Issue #450', () => {
  async function transformDualComponent(plugin: Plugin, source: string, path: string) {
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      path,
      {} as any,
    )
  }

  function componentUpdateIds(server: any): string[] {
    return server._wsMessages
      .filter((m: any) => m.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
  }

  const styleOwnerSource = (selector: string, className: string, styleUrl: string) => `
    import { Component } from '@angular/core';
    @Component({ selector: '${selector}', template: '<p>inline</p>', styleUrls: ['./${styleUrl}'] })
    export class ${className} {}
  `

  const templateOwnerSource = (selector: string, className: string, templateUrl: string) => `
    import { Component } from '@angular/core';
    @Component({ selector: '${selector}', templateUrl: './${templateUrl}' })
    export class ${className} {}
  `

  /**
   * One file, two decorator roles: component A's styleUrl and component B's
   * templateUrl. Both owners must receive an update when it changes.
   *
   * The file holds template markup, not CSS: the template owner must compile,
   * and a styleUrl is registered as a direct style regardless of whether
   * preprocessing succeeds.
   */
  async function runDualRoleCase(
    plugin: Plugin,
    mockServer: any,
    prefix: string,
    transformTemplateOwnerFirst: boolean,
  ) {
    const dualPath = join(appDir, `${prefix}-dual.css`)
    const stylePath = join(appDir, `${prefix}-style-owner.component.ts`)
    const templatePath = join(appDir, `${prefix}-template-owner.component.ts`)
    writeFileSync(dualPath, '<p>DUAL_V1</p>')

    const styleSource = styleOwnerSource(
      `app-${prefix}-style`,
      'StyleOwnerComponent',
      `${prefix}-dual.css`,
    )
    const templateSource = templateOwnerSource(
      `app-${prefix}-template`,
      'TemplateOwnerComponent',
      `${prefix}-dual.css`,
    )
    writeFileSync(stylePath, styleSource)
    writeFileSync(templatePath, templateSource)

    if (transformTemplateOwnerFirst) {
      await transformDualComponent(plugin, templateSource, templatePath)
      await transformDualComponent(plugin, styleSource, stylePath)
    } else {
      await transformDualComponent(plugin, styleSource, stylePath)
      await transformDualComponent(plugin, templateSource, templatePath)
    }

    writeFileSync(dualPath, '<p>DUAL_V2</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(normalizePath(dualPath), [{ id: normalizePath(dualPath) }], mockServer),
    )

    return { stylePath, templatePath }
  }

  it('dispatches to the style owner and the template owner of the same file', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Template owner first: this order leaves the style owner as the only
    // member of styleComponentOwners, so forking on `isDirectStyle` skipped
    // the template owner entirely and it kept rendering the old template.
    const { stylePath, templatePath } = await runDualRoleCase(plugin, mockServer, 'dr', true)

    const ids = componentUpdateIds(mockServer)
    expect(ids).toContain(`${stylePath}@StyleOwnerComponent`)
    expect(ids).toContain(`${templatePath}@TemplateOwnerComponent`)
  })

  it('dispatches to both owners regardless of transform order', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Style owner first. The role sets are global and monotonic, so the
    // second-transformed file registers in BOTH owner maps and the style loop
    // alone happened to cover both. Pinned so the outcome stays order-independent.
    const { stylePath, templatePath } = await runDualRoleCase(plugin, mockServer, 'dro', false)

    const ids = componentUpdateIds(mockServer)
    expect(ids).toContain(`${stylePath}@StyleOwnerComponent`)
    expect(ids).toContain(`${templatePath}@TemplateOwnerComponent`)
  })

  it('dispatches exactly once per class when one file owns the resource in both roles', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Both classes live in ONE .ts file, so that file is registered as both a
    // style owner and a template owner. Dispatching per role would send two
    // events per class.
    const dualPath = join(appDir, 'same-file-dual.css')
    const ownerPath = join(appDir, 'same-file-owner.component.ts')
    writeFileSync(dualPath, '<p>SAME_FILE_V1</p>')

    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-sf-style', template: '<p>inline</p>', styleUrls: ['./same-file-dual.css'] })
      export class SameFileStyleComponent {}
      @Component({ selector: 'app-sf-template', templateUrl: './same-file-dual.css' })
      export class SameFileTemplateComponent {}
    `
    writeFileSync(ownerPath, source)
    await transformDualComponent(plugin, source, ownerPath)

    writeFileSync(dualPath, '<p>SAME_FILE_V2</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(normalizePath(dualPath), [{ id: normalizePath(dualPath) }], mockServer),
    )

    const ids = componentUpdateIds(mockServer)
    expect(ids).toContain(`${ownerPath}@SameFileStyleComponent`)
    expect(ids).toContain(`${ownerPath}@SameFileTemplateComponent`)
    expect(ids.filter((id) => id === `${ownerPath}@SameFileStyleComponent`)).toHaveLength(1)
    expect(ids.filter((id) => id === `${ownerPath}@SameFileTemplateComponent`)).toHaveLength(1)
  })

  it('dispatches exactly once per component for a plain shared styleUrl', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    // Guard: a style with no template role keeps its existing behavior — one
    // event per owning component, no duplicates.
    const sharedCssPath = join(appDir, 'plain-shared.component.css')
    const firstPath = join(appDir, 'plain-first.component.ts')
    const secondPath = join(appDir, 'plain-second.component.ts')
    writeFileSync(sharedCssPath, 'h1 { color: red; }')

    const firstSource = styleOwnerSource(
      'app-plain-first',
      'PlainFirstComponent',
      'plain-shared.component.css',
    )
    const secondSource = styleOwnerSource(
      'app-plain-second',
      'PlainSecondComponent',
      'plain-shared.component.css',
    )
    writeFileSync(firstPath, firstSource)
    writeFileSync(secondPath, secondSource)
    await transformDualComponent(plugin, firstSource, firstPath)
    await transformDualComponent(plugin, secondSource, secondPath)

    writeFileSync(sharedCssPath, 'h1 { color: blue; }')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(sharedCssPath),
        [{ id: normalizePath(sharedCssPath) }],
        mockServer,
      ),
    )

    const ids = componentUpdateIds(mockServer)
    expect(ids).toEqual([`${firstPath}@PlainFirstComponent`, `${secondPath}@PlainSecondComponent`])
  })
})

describe('@ng/component endpoint resolves the template per class', () => {
  async function transformSource(plugin: Plugin, source: string, path: string) {
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      path,
      {} as any,
    )
  }

  // The component-file branch queues `pendingHmrUpdates` under `ctx.file`
  // verbatim, and the endpoint looks the id up verbatim. Asserting the queued
  // id here turns a spelling mismatch into a named failure instead of an
  // unexplained empty body — the difference only shows up on Windows, where
  // a normalized path and a `join()` path are different strings.
  function expectDispatched(mockServer: any, componentId: string) {
    const ids = mockServer._wsMessages
      .filter((m: any) => m?.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
    expect(ids, 'expected the HMR dispatch to use the requested path spelling').toContain(
      componentId,
    )
  }

  function getMiddleware(mockServer: any) {
    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    expect(middleware, 'expected middleware to be registered').toBeDefined()
    return middleware
  }

  it('serves each templateUrl component its own template in a multi-templateUrl file', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const firstHtmlPath = join(appDir, 'pc-first.component.html')
    const secondHtmlPath = join(appDir, 'pc-second.component.html')
    const multiUrlPath = join(appDir, 'pc-multi-url.component.ts')
    writeFileSync(firstHtmlPath, '<p>PC_FIRST_MARKER</p>')
    writeFileSync(secondHtmlPath, '<p>PC_SECOND_MARKER</p>')

    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-pc-first', templateUrl: './pc-first.component.html' })
      export class FirstComponent {}
      @Component({ selector: 'app-pc-second', templateUrl: './pc-second.component.html' })
      export class SecondComponent {}
    `
    writeFileSync(multiUrlPath, source)
    await transformSource(plugin, source, multiUrlPath)

    // Edit the SECOND component's template; the fan-out queues both classes.
    writeFileSync(secondHtmlPath, '<p>PC_SECOND_MARKER edited</p>')
    const ctx = createMockHmrContext(
      normalizePath(secondHtmlPath),
      [{ id: normalizePath(secondHtmlPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    // SecondComponent's update module must be compiled from second.html, not
    // from the file's first templateUrl.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${multiUrlPath}@SecondComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PC_SECOND_MARKER')
    expect(body).not.toContain('PC_FIRST_MARKER')
  })

  it('does not serve the shared template to a sibling with its own template', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sharedHtmlPath = join(appDir, 'pc-shared.component.html')
    const ownHtmlPath = join(appDir, 'pc-own.component.html')
    const fileAPath = join(appDir, 'pc-owner-a.component.ts')
    const fileBPath = join(appDir, 'pc-owner-b.component.ts')
    writeFileSync(sharedHtmlPath, '<p>PC_SHARED_MARKER</p>')
    writeFileSync(ownHtmlPath, '<p>PC_OWN_MARKER</p>')

    // In fileA the shared template is declared FIRST, so templateUrls[0]
    // points at it for every class in the file.
    const fileASource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-pc-shared-a', templateUrl: './pc-shared.component.html' })
      export class SharedAComponent {}
      @Component({ selector: 'app-pc-own', templateUrl: './pc-own.component.html' })
      export class OwnComponent {}
    `
    const fileBSource = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-pc-shared-b', templateUrl: './pc-shared.component.html' })
      export class SharedBComponent {}
    `
    writeFileSync(fileAPath, fileASource)
    writeFileSync(fileBPath, fileBSource)
    await transformSource(plugin, fileASource, fileAPath)
    await transformSource(plugin, fileBSource, fileBPath)

    writeFileSync(sharedHtmlPath, '<p>PC_SHARED_MARKER edited</p>')
    const ctx = createMockHmrContext(
      normalizePath(sharedHtmlPath),
      [{ id: normalizePath(sharedHtmlPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    expect(
      mockServer._wsMessages.map((message) => decodeURIComponent(message.data.id)),
      'the owners of the shared template only',
    ).toEqual([`${fileAPath}@SharedAComponent`, `${fileBPath}@SharedBComponent`])
    writeFileSync(ownHtmlPath, '<p>PC_OWN_MARKER edited</p>')
    const ownHtml = normalizePath(ownHtmlPath)
    await callHandleHotUpdate(plugin, createMockHmrContext(ownHtml, [{ id: ownHtml }], mockServer))

    // The module of OwnComponent must be compiled from its OWN template, not
    // the shared one.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${fileAPath}@OwnComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PC_OWN_MARKER')
    expect(body).not.toContain('PC_SHARED_MARKER')
  })

  it('serves the inline template of a class whose sibling uses a templateUrl', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const extHtmlPath = join(appDir, 'pc-ext.component.html')
    const mixedPath = join(appDir, 'pc-mixed.component.ts')
    writeFileSync(extHtmlPath, '<p>PC_EXT_MARKER</p>')

    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-pc-ext', templateUrl: './pc-ext.component.html' })
      export class ExtComponent {}
      @Component({ selector: 'app-pc-inline', template: '<p>PC_INLINE_MARKER</p>' })
      export class InlineComponent {}
    `
    writeFileSync(mixedPath, source)
    await transformSource(plugin, source, mixedPath)

    // Edit only the inline template; the strip-equality branch queues both
    // classes in the file.
    const edited = source.replace('PC_INLINE_MARKER', 'PC_INLINE_MARKER edited')
    writeFileSync(mixedPath, edited)
    const ctx = createMockHmrContext(mixedPath, [{ id: mixedPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${mixedPath}@InlineComponent`)

    // InlineComponent must get its inline template — templateUrls.length > 0
    // for the FILE must not shadow the per-class inline branch.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mixedPath}@InlineComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PC_INLINE_MARKER')
    expect(body).not.toContain('PC_EXT_MARKER')
  })

  // ----------------------------------------------------------------
  // Issue #456 — a templateUrl the compiler folds but a text scan cannot
  // ----------------------------------------------------------------
  // The endpoint used to resolve `templateUrl` by scanning decorator text for
  // a string literal. A constant or an interpolated template literal holds
  // none, so the class fell through to the FILE's first external template —
  // which in both fixtures below belongs to the SIBLING declared before it.
  // The compiler folds these forms, so the per-class metadata does too.

  it('serves the template of a class whose `templateUrl` is a same-file constant', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sibHtmlPath = join(appDir, 'pc-cf-sib.component.html')
    const ownHtmlPath = join(appDir, 'pc-cf-own.component.html')
    const constPath = join(appDir, 'pc-cf.component.ts')
    writeFileSync(sibHtmlPath, '<p>PC_CF_SIB_MARKER</p>')
    writeFileSync(ownHtmlPath, '<p>PC_CF_OWN_MARKER</p>')

    // The sibling is declared FIRST, so the file-level `templateUrls[0]` is
    // its template — the exact thing the old fallback served this class.
    const source = `
      import { Component } from '@angular/core';
      const PC_CF_TEMPLATE = './pc-cf-own.component.html';
      @Component({ selector: 'app-pc-cf-sib', templateUrl: './pc-cf-sib.component.html' })
      export class CfSiblingComponent {}
      @Component({ selector: 'app-pc-cf-own', templateUrl: PC_CF_TEMPLATE })
      export class CfConstComponent {}
    `
    writeFileSync(constPath, source)
    await transformSource(plugin, source, constPath)

    writeFileSync(ownHtmlPath, '<p>PC_CF_OWN_MARKER edited</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(ownHtmlPath),
        [{ id: normalizePath(ownHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${constPath}@CfConstComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PC_CF_OWN_MARKER')
    expect(body).not.toContain('PC_CF_SIB_MARKER')
  })

  it('serves the template of a class whose `templateUrl` is interpolated', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithServer(plugin)

    const sibHtmlPath = join(appDir, 'pc-ti-sib.component.html')
    const ownHtmlPath = join(appDir, 'pc-ti-own.component.html')
    const interpPath = join(appDir, 'pc-ti.component.ts')
    writeFileSync(sibHtmlPath, '<p>PC_TI_SIB_MARKER</p>')
    writeFileSync(ownHtmlPath, '<p>PC_TI_OWN_MARKER</p>')

    const source = `
      import { Component } from '@angular/core';
      const PC_TI_DIR = '.';
      @Component({ selector: 'app-pc-ti-sib', templateUrl: './pc-ti-sib.component.html' })
      export class TiSiblingComponent {}
      @Component({ selector: 'app-pc-ti-own', templateUrl: \`\${PC_TI_DIR}/pc-ti-own.component.html\` })
      export class TiInterpComponent {}
    `
    writeFileSync(interpPath, source)
    await transformSource(plugin, source, interpPath)

    writeFileSync(ownHtmlPath, '<p>PC_TI_OWN_MARKER edited</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(ownHtmlPath),
        [{ id: normalizePath(ownHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${interpPath}@TiInterpComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PC_TI_OWN_MARKER')
    expect(body).not.toContain('PC_TI_SIB_MARKER')
  })
})

describe('@ng/component endpoint resolves the styles per class', () => {
  // preprocessCSS needs a REAL resolved config to run; the shared mock config
  // makes every external stylesheet fail to preprocess, which would hide what
  // these tests are about. Other tests in this file keep the mock.
  async function setupPluginWithRealConfig(plugin: Plugin) {
    const mockServer = createMockServer()

    await callPluginHook(
      plugin.config as Plugin['config'],
      {} as any,
      { command: 'serve', mode: 'development' } as any,
    )
    const resolved = await resolveConfig(
      { configFile: false, root: tempDir, logLevel: 'silent' },
      'serve',
    )
    await callPluginHook(plugin.configResolved as Plugin['configResolved'], resolved as any)

    if (typeof plugin.configureServer === 'function') {
      await (plugin.configureServer as Function)(mockServer)
    }
    ;(mockServer as any).__angularWatchTemplate = () => {}

    return mockServer
  }

  // Returns the transform result so a test can compare what the COMPILER
  // resolved against what the endpoint serves.
  async function transformSource(plugin: Plugin, source: string, path: string) {
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    return (await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      path,
      {} as any,
    )) as { code: string } | undefined
  }

  // The component-file branch queues `pendingHmrUpdates` under `ctx.file`
  // verbatim, and the endpoint looks the id up verbatim. Asserting the queued
  // id here turns a spelling mismatch into a named failure instead of an
  // unexplained empty body — the difference only shows up on Windows, where
  // a normalized path and a `join()` path are different strings.
  function expectDispatched(mockServer: any, componentId: string) {
    const ids = mockServer._wsMessages
      .filter((m: any) => m?.event === 'angular:component-update')
      .map((m: any) => decodeURIComponent(m.data.id))
    expect(ids, 'expected the HMR dispatch to use the requested path spelling').toContain(
      componentId,
    )
  }

  function getMiddleware(mockServer: any) {
    const middleware = (mockServer.middlewares.use as ReturnType<typeof vi.fn>).mock.calls[0]?.[0]
    expect(middleware, 'expected middleware to be registered').toBeDefined()
    return middleware
  }

  it('serves each component its own styleUrls in a multi-component file', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const firstCssPath = join(appDir, 'ps-first.component.css')
    const secondCssPath = join(appDir, 'ps-second.component.css')
    const multiPath = join(appDir, 'ps-multi.component.ts')
    writeFileSync(firstCssPath, '.PS_FIRST_MARKER { color: red; }')
    writeFileSync(secondCssPath, '.PS_SECOND_MARKER { color: blue; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-first',
        template: '<p>first</p>',
        styleUrls: ['./ps-first.component.css'],
      })
      export class FirstComponent {}
      @Component({
        selector: 'app-ps-second',
        template: '<p>second</p>',
        styleUrls: ['./ps-second.component.css'],
      })
      export class SecondComponent {}
    `
    writeFileSync(multiPath, source)
    await transformSource(plugin, source, multiPath)

    // Edit the SECOND component's stylesheet; the fan-out queues both classes.
    writeFileSync(secondCssPath, '.PS_SECOND_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(secondCssPath),
      [{ id: normalizePath(secondCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    // SecondComponent's update module must carry only its OWN stylesheet, not
    // the union of every styleUrl declared in the file.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${multiPath}@SecondComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_SECOND_MARKER')
    expect(body).not.toContain('PS_FIRST_MARKER')
  })

  it('serves the singular `styleUrl` of the requested class', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const soloCssPath = join(appDir, 'ps-solo.component.css')
    const otherCssPath = join(appDir, 'ps-other.component.css')
    const singularPath = join(appDir, 'ps-singular.component.ts')
    writeFileSync(soloCssPath, '.PS_SOLO_MARKER { color: red; }')
    writeFileSync(otherCssPath, '.PS_OTHER_MARKER { color: blue; }')

    // `styleUrl` (singular, Angular 17+) is a bare string, not an array.
    // It is declared SECOND here so the file-level list does not happen to
    // start with it.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-other',
        template: '<p>other</p>',
        styleUrl: './ps-other.component.css',
      })
      export class OtherComponent {}
      @Component({
        selector: 'app-ps-solo',
        template: '<p>solo</p>',
        styleUrl: './ps-solo.component.css',
      })
      export class SoloComponent {}
    `
    writeFileSync(singularPath, source)
    await transformSource(plugin, source, singularPath)

    writeFileSync(soloCssPath, '.PS_SOLO_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(soloCssPath),
      [{ id: normalizePath(soloCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${singularPath}@SoloComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_SOLO_MARKER')
    expect(body).not.toContain('PS_OTHER_MARKER')
  })

  it('serves the inline styles of a class whose sibling uses a styleUrl', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const extCssPath = join(appDir, 'ps-ext.component.css')
    const mixedPath = join(appDir, 'ps-mixed.component.ts')
    writeFileSync(extCssPath, '.PS_EXT_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-ext',
        template: '<p>ext</p>',
        styleUrls: ['./ps-ext.component.css'],
      })
      export class ExtComponent {}
      @Component({
        selector: 'app-ps-inline',
        template: '<p>inline</p>',
        styles: ['.PS_INLINE_MARKER { color: blue; }'],
      })
      export class InlineComponent {}
    `
    writeFileSync(mixedPath, source)
    await transformSource(plugin, source, mixedPath)

    // Edit only the inline styles; the strip-equality branch queues both
    // classes in the file.
    const edited = source.replace('color: blue', 'color: green')
    writeFileSync(mixedPath, edited)
    const ctx = createMockHmrContext(mixedPath, [{ id: mixedPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${mixedPath}@InlineComponent`)

    // InlineComponent must get its OWN inline styles — a sibling's styleUrl
    // making the FILE-level list non-empty must not shadow the inline branch.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mixedPath}@InlineComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_INLINE_MARKER')
    expect(body).not.toContain('PS_EXT_MARKER')
  })
  it('serves the styleUrls of a class whose array carries a comment', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const realCssPath = join(appDir, 'ps-commented.component.css')
    const commentedPath = join(appDir, 'ps-commented.component.ts')
    writeFileSync(realCssPath, '.PS_COMMENTED_MARKER { color: red; }')

    // An apostrophe inside a comment in the array body must not be mistaken
    // for a string delimiter, which would swallow the real entry.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-commented',
        template: '<p>commented</p>',
        styleUrls: [
          /* don't drop this */
          './ps-commented.component.css',
        ],
      })
      export class CommentedComponent {}
    `
    writeFileSync(commentedPath, source)
    await transformSource(plugin, source, commentedPath)

    writeFileSync(realCssPath, '.PS_COMMENTED_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(realCssPath),
      [{ id: normalizePath(realCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${commentedPath}@CommentedComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_COMMENTED_MARKER')
  })

  it('serves the inline styles of a class whose array carries a comment', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const inlineCommentPath = join(appDir, 'ps-inline-comment.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-inline-comment',
        template: '<p>inline</p>',
        styles: [
          /* it's fine */
          '.PS_INLINE_COMMENT_MARKER { color: red; }',
        ],
      })
      export class InlineCommentComponent {}
    `
    writeFileSync(inlineCommentPath, source)
    await transformSource(plugin, source, inlineCommentPath)

    const edited = source.replace('color: red', 'color: green')
    writeFileSync(inlineCommentPath, edited)
    // Editing the `.ts` itself takes the component-file branch, which keys
    // `componentsByFile` and `pendingHmrUpdates` on `ctx.file` verbatim. Use
    // the same spelling here, for `transform` above, and for the endpoint
    // request below: on Windows a normalized path and a `join()` path differ
    // as strings, and the lookup would miss. Real Vite hands both hooks the
    // same normalized spelling, so only a test can mix them.
    const ctx = createMockHmrContext(inlineCommentPath, [{ id: inlineCommentPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${inlineCommentPath}@InlineCommentComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${inlineCommentPath}@InlineCommentComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_INLINE_COMMENT_MARKER')
  })
  it('serves no styles to a class that declares none, even beside a styled sibling', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const styledCssPath = join(appDir, 'ps-bare-styled.component.css')
    const barePath = join(appDir, 'ps-bare.component.ts')
    writeFileSync(styledCssPath, '.PS_BARE_SIBLING_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-styled',
        template: '<p>styled</p>',
        styleUrls: ['./ps-bare-styled.component.css'],
      })
      export class StyledComponent {}
      @Component({
        selector: 'app-ps-bare',
        template: '<p>bare</p>',
      })
      export class BareComponent {}
    `
    writeFileSync(barePath, source)
    await transformSource(plugin, source, barePath)

    writeFileSync(styledCssPath, '.PS_BARE_SIBLING_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(styledCssPath),
      [{ id: normalizePath(styledCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, barePath, source, ['<p>bare</p>', '<p>bare!</p>'])

    // BareComponent declares no styles at all: it must get NONE, not the
    // file-level union of its sibling's scoped CSS.
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${barePath}@BareComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS_BARE_SIBLING_MARKER')
    // Served a new definition without styles. A copy of the live one would also
    // keep the sibling's CSS off this class, but only because it leaves whatever
    // was there — which is the #457 bug: a class that declares nothing must be
    // able to CLEAR styles it used to have, not merely avoid gaining new ones.
    expectNoStyles(body)
  })

  it('serves both inline styles and styleUrls when a class declares both', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const extCssPath = join(appDir, 'ps-merge-ext.component.css')
    const mergePath = join(appDir, 'ps-merge.component.ts')
    writeFileSync(extCssPath, '.PS_MERGE_EXTERNAL_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-merge',
        template: '<p>merge</p>',
        styles: ['.PS_MERGE_INLINE_MARKER { color: blue; }'],
        styleUrls: ['./ps-merge-ext.component.css'],
      })
      export class MergeComponent {}
    `
    writeFileSync(mergePath, source)
    await transformSource(plugin, source, mergePath)

    writeFileSync(extCssPath, '.PS_MERGE_EXTERNAL_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(extCssPath),
      [{ id: normalizePath(extCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mergePath}@MergeComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_MERGE_INLINE_MARKER')
    expect(body).toContain('PS_MERGE_EXTERNAL_MARKER')
    // ngtsc's order: the `styleUrl(s)` content first, then the decorator's own
    // inline `styles` (see `resolve_styles`).
    expect(body.indexOf('PS_MERGE_EXTERNAL_MARKER')).toBeLessThan(
      body.indexOf('PS_MERGE_INLINE_MARKER'),
    )
  })

  it('serves the folded stylesheet of a class whose `styleUrls` entry is a constant', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const constCssPath = join(appDir, 'ps-const.component.css')
    const constPath = join(appDir, 'ps-const.component.ts')
    writeFileSync(constCssPath, '.PS_CONST_MARKER { color: red; }')

    // The URL comes from a const. The extractor folds it, so the class's own
    // `styleUrls` already names the real path — no file-level guess needed.
    const source = `
      import { Component } from '@angular/core';
      const STYLE_URL = './ps-const.component.css';
      @Component({
        selector: 'app-ps-const',
        template: '<p>const</p>',
        styleUrls: [STYLE_URL],
      })
      export class ConstComponent {}
    `
    writeFileSync(constPath, source)
    await transformSource(plugin, source, constPath)

    writeFileSync(constCssPath, '.PS_CONST_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(constCssPath),
      [{ id: normalizePath(constCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${constPath}@ConstComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_CONST_MARKER')
  })

  it('serves the own stylesheet of a class whose singular `styleUrl` is a constant', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const ownCssPath = join(appDir, 'ps-singconst-own.component.css')
    const sibCssPath = join(appDir, 'ps-singconst-sib.component.css')
    const singConstPath = join(appDir, 'ps-singconst.component.ts')
    writeFileSync(ownCssPath, '.PS_SINGCONST_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS_SINGCONST_SIB_MARKER { color: red; }')

    // The extractor folds the const (verified: it reports ./own.css), which is
    // also what the component compiles with — so this class gets exactly that
    // stylesheet, and its styled sibling's never rides along.
    const source = `
      import { Component } from '@angular/core';
      const STYLE_URL = './ps-singconst-own.component.css';
      @Component({
        selector: 'app-ps-singconst',
        template: '<p>const</p>',
        styleUrl: STYLE_URL,
      })
      export class SingConstComponent {}
      @Component({
        selector: 'app-ps-singconst-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-singconst-sib.component.css'],
      })
      export class SingConstSiblingComponent {}
    `
    writeFileSync(singConstPath, source)
    await transformSource(plugin, source, singConstPath)

    writeFileSync(ownCssPath, '.PS_SINGCONST_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${singConstPath}@SingConstComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_SINGCONST_OWN_MARKER')
  })

  it('serves the own stylesheet of a class whose `styleUrls` key is escaped', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const ownCssPath = join(appDir, 'ps-esckey-own.component.css')
    const sibCssPath = join(appDir, 'ps-esckey-sib.component.css')
    const escKeyPath = join(appDir, 'ps-esckey.component.ts')
    writeFileSync(ownCssPath, '.PS_ESCKEY_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS_ESCKEY_SIB_MARKER { color: red; }')

    // `style\u0055rls` IS `styleUrls` to the TypeScript parser, and the Rust
    // extractor resolves it. Reading the key as absent said "this class has
    // no styles" and served none, stripping the component's CSS.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-esckey',
        template: '<p>esc</p>',
        style\\u0055rls: ['./ps-esckey-own.component.css'],
      })
      export class EscKeyComponent {}
      @Component({
        selector: 'app-ps-esckey-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-esckey-sib.component.css'],
      })
      export class EscKeySiblingComponent {}
    `
    writeFileSync(escKeyPath, source)
    await transformSource(plugin, source, escKeyPath)

    writeFileSync(ownCssPath, '.PS_ESCKEY_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    expectDispatched(mockServer, `${escKeyPath}@EscKeyComponent`)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${escKeyPath}@EscKeyComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_ESCKEY_OWN_MARKER')
    // Decoding the key gives an exact per-class answer, so unlike the
    // constant-valued fallback above, the sibling's CSS does not ride along.
    expect(body).not.toContain('PS_ESCKEY_SIB_MARKER')
  })

  it('serves no styles for an explicitly empty `styleUrls` array', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sibCssPath = join(appDir, 'ps-emptyurls-sib.component.css')
    const emptyUrlsPath = join(appDir, 'ps-emptyurls.component.ts')
    writeFileSync(sibCssPath, '.PS_EMPTYURLS_SIB_MARKER { color: red; }')

    // `styleUrls: []` is valid and definitive: this class has no styles. It
    // must not inherit the file-level union.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-emptyurls',
        template: '<p>empty</p>',
        styleUrls: [],
      })
      export class EmptyUrlsComponent {}
      @Component({
        selector: 'app-ps-emptyurls-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-emptyurls-sib.component.css'],
      })
      export class EmptyUrlsSiblingComponent {}
    `
    writeFileSync(emptyUrlsPath, source)
    await transformSource(plugin, source, emptyUrlsPath)

    writeFileSync(sibCssPath, '.PS_EMPTYURLS_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(sibCssPath),
      [{ id: normalizePath(sibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, emptyUrlsPath, source, [
      '<p>empty</p>',
      '<p>empty!</p>',
    ])

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${emptyUrlsPath}@EmptyUrlsComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS_EMPTYURLS_SIB_MARKER')
    // Definitive and empty: the module clears the class's styles outright.
    expectNoStyles(body)
  })

  it('serves no styles for an explicitly empty inline `styles` array', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sibCssPath = join(appDir, 'ps-emptyinline-sib.component.css')
    const emptyInlinePath = join(appDir, 'ps-emptyinline.component.ts')
    writeFileSync(sibCssPath, '.PS_EMPTYINLINE_SIB_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-emptyinline',
        template: '<p>empty</p>',
        styles: [],
      })
      export class EmptyInlineComponent {}
      @Component({
        selector: 'app-ps-emptyinline-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-emptyinline-sib.component.css'],
      })
      export class EmptyInlineSiblingComponent {}
    `
    writeFileSync(emptyInlinePath, source)
    await transformSource(plugin, source, emptyInlinePath)

    writeFileSync(sibCssPath, '.PS_EMPTYINLINE_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(sibCssPath),
      [{ id: normalizePath(sibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, emptyInlinePath, source, [
      '<p>empty</p>',
      '<p>empty!</p>',
    ])

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${emptyInlinePath}@EmptyInlineComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS_EMPTYINLINE_SIB_MARKER')
    // Definitive and empty: the module clears the class's styles outright.
    expectNoStyles(body)
  })

  // Vite hands `transform` forward-slash ids on every platform. The endpoint
  // must look the file up by that same spelling, not a re-resolved one, or on
  // Windows it serves nothing and never treats an empty style list as final.
  it('serves the module for a forward-slash (Vite-normalized) component id', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sibCssPath = normalizePath(join(appDir, 'ps-posix-sib.component.css'))
    const posixPath = normalizePath(join(appDir, 'ps-posix.component.ts'))
    writeFileSync(sibCssPath, '.PS_POSIX_SIB_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-ps-posix', template: '<p>posix</p>', styles: [] })
      export class PosixComponent {}
      @Component({
        selector: 'app-ps-posix-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-posix-sib.component.css'],
      })
      export class PosixSiblingComponent {}
    `
    writeFileSync(posixPath, source)
    await transformSource(plugin, source, posixPath)

    writeFileSync(sibCssPath, '.PS_POSIX_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(sibCssPath, [{ id: sibCssPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, posixPath, source, ['<p>posix</p>', '<p>posix!</p>'])
    expectDispatched(mockServer, `${posixPath}@PosixComponent`)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${posixPath}@PosixComponent`,
    )
    expect(body).toContain('function PosixComponent_UpdateMetadata(PosixComponent')
    expectNoStyles(body)
  })

  // Like ngtsc, the initializer names the file relative to `rootDirs`, and the
  // browser asks for the update under that name.
  it('knows a component by the path from the root', async () => {
    const plugin = getAngularPlugin({ liveReload: true, rootDirs: [appDir] })
    const mockServer = await setupPluginWithRealConfig(plugin)

    const htmlPath = normalizePath(join(appDir, 'ps-root.component.html'))
    const rootPath = normalizePath(join(appDir, 'ps-root.component.ts'))
    writeFileSync(htmlPath, '<p>one</p>')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-ps-root', templateUrl: './ps-root.component.html' })
      export class RootComponent {}
    `
    writeFileSync(rootPath, source)
    const transformed = await transformSource(plugin, source, rootPath)
    const id = 'ps-root.component.ts@RootComponent'
    expect(transformed?.code).toContain(`"${encodeURIComponent(id)}"`)

    writeFileSync(htmlPath, '<p>two</p>')
    const ctx = createMockHmrContext(htmlPath, [{ id: htmlPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)
    expectDispatched(mockServer, id)

    const body = await invokeAngularMiddleware(getMiddleware(mockServer), id)
    expect(body).toContain('function RootComponent_UpdateMetadata(RootComponent')
    expect(body).toContain('two')
  })

  // ngtsc's `getCanonicalFileName`, as on macOS and Windows.
  it('knows a component by its lowercase path if the disk ignores case', async () => {
    const plugin = getAngularPlugin({
      liveReload: true,
      rootDirs: [appDir],
      caseSensitiveFileNames: false,
    })
    const mockServer = await setupPluginWithRealConfig(plugin)

    const htmlPath = normalizePath(join(appDir, 'Ps-Case.component.html'))
    const casePath = normalizePath(join(appDir, 'Ps-Case.component.ts'))
    writeFileSync(htmlPath, '<p>one</p>')
    const source = `
      import { Component } from '@angular/core';
      @Component({ selector: 'app-ps-case', templateUrl: './Ps-Case.component.html' })
      export class CaseComponent {}
    `
    writeFileSync(casePath, source)
    const transformed = await transformSource(plugin, source, casePath)
    const id = 'ps-case.component.ts@CaseComponent'
    expect(transformed?.code).toContain(`"${encodeURIComponent(id)}"`)

    writeFileSync(htmlPath, '<p>two</p>')
    const ctx = createMockHmrContext(htmlPath, [{ id: htmlPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)
    expectDispatched(mockServer, id)

    const body = await invokeAngularMiddleware(getMiddleware(mockServer), id)
    expect(body).toContain('function CaseComponent_UpdateMetadata(CaseComponent')
    expect(body).toContain('two')
  })

  it('serves both entries of a `styleUrls` array mixing a constant with a literal', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const constCssPath = join(appDir, 'ps-mixed-const.component.css')
    const litCssPath = join(appDir, 'ps-mixed-lit.component.css')
    const mixedPath = join(appDir, 'ps-mixed.component.ts')
    writeFileSync(constCssPath, '.PS_MIXED_CONST_MARKER { color: red; }')
    writeFileSync(litCssPath, '.PS_MIXED_LIT_MARKER { color: red; }')

    // One entry is a const. The extractor folds it, so the resolved list is
    // both paths in order — the same list `resolve_styles` feeds the compiled
    // component. Returning just the literal would silently drop a stylesheet.
    const source = `
      import { Component } from '@angular/core';
      const MIXED_STYLE = './ps-mixed-const.component.css';
      @Component({
        selector: 'app-ps-mixed',
        template: '<p>mixed</p>',
        styleUrls: [MIXED_STYLE, './ps-mixed-lit.component.css'],
      })
      export class MixedComponent {}
    `
    writeFileSync(mixedPath, source)
    await transformSource(plugin, source, mixedPath)

    writeFileSync(litCssPath, '.PS_MIXED_LIT_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(litCssPath),
      [{ id: normalizePath(litCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mixedPath}@MixedComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_MIXED_LIT_MARKER')
    expect(body).toContain('PS_MIXED_CONST_MARKER')
  })

  it('serves the interpolated `styleUrl` of a class, folded like the compiler folds it', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const interpCssPath = join(appDir, 'ps-interp.component.css')
    const interpPath = join(appDir, 'ps-interp.component.ts')
    writeFileSync(interpCssPath, '.PS_INTERP_MARKER { color: red; }')

    // The extractor folds this to ./ps-interp.component.css; the raw source
    // slice `${DIR}/ps-interp.component.css` is not a real path.
    const source = `
      import { Component } from '@angular/core';
      const DIR = '.';
      @Component({
        selector: 'app-ps-interp',
        template: '<p>interp</p>',
        styleUrl: \`\${DIR}/ps-interp.component.css\`,
      })
      export class InterpComponent {}
    `
    writeFileSync(interpPath, source)
    await transformSource(plugin, source, interpPath)

    writeFileSync(interpCssPath, '.PS_INTERP_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(interpCssPath),
      [{ id: normalizePath(interpCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${interpPath}@InterpComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_INTERP_MARKER')
  })

  // Quoted metadata keys are valid TS, and the extractor resolves them
  // (verified: `'styleUrls'` reports its URL). Reading the key as absent
  // would make this class look styleless, which serves it nothing.
  it('serves the own styleUrls of a class whose key is single-quoted', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const quotedCssPath = join(appDir, 'ps-quoted-own.component.css')
    const quotedSibCssPath = join(appDir, 'ps-quoted-sib.component.css')
    const quotedPath = join(appDir, 'ps-quoted.component.ts')
    writeFileSync(quotedCssPath, '.PS_QUOTED_OWN_MARKER { color: red; }')
    writeFileSync(quotedSibCssPath, '.PS_QUOTED_SIB_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-quoted',
        template: '<p>quoted</p>',
        'styleUrls': ['./ps-quoted-own.component.css'],
      })
      export class QuotedKeyComponent {}
      @Component({
        selector: 'app-ps-quoted-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-quoted-sib.component.css'],
      })
      export class QuotedKeySiblingComponent {}
    `
    writeFileSync(quotedPath, source)
    await transformSource(plugin, source, quotedPath)

    writeFileSync(quotedCssPath, '.PS_QUOTED_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(quotedCssPath),
      [{ id: normalizePath(quotedCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${quotedPath}@QuotedKeyComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_QUOTED_OWN_MARKER')
    expect(body).not.toContain('PS_QUOTED_SIB_MARKER')
  })

  it('serves the own styleUrls of a class whose key is double-quoted', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const dqCssPath = join(appDir, 'ps-dquoted-own.component.css')
    const dqSibCssPath = join(appDir, 'ps-dquoted-sib.component.css')
    const dqPath = join(appDir, 'ps-dquoted.component.ts')
    writeFileSync(dqCssPath, '.PS_DQUOTED_OWN_MARKER { color: red; }')
    writeFileSync(dqSibCssPath, '.PS_DQUOTED_SIB_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-dquoted',
        template: '<p>dquoted</p>',
        "styleUrls": ['./ps-dquoted-own.component.css'],
      })
      export class DQuotedKeyComponent {}
      @Component({
        selector: 'app-ps-dquoted-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-dquoted-sib.component.css'],
      })
      export class DQuotedKeySiblingComponent {}
    `
    writeFileSync(dqPath, source)
    await transformSource(plugin, source, dqPath)

    writeFileSync(dqCssPath, '.PS_DQUOTED_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(dqCssPath),
      [{ id: normalizePath(dqCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${dqPath}@DQuotedKeyComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_DQUOTED_OWN_MARKER')
    expect(body).not.toContain('PS_DQUOTED_SIB_MARKER')
  })

  // ngtsc reads no computed key, not even one that is a string const of the
  // file: the component has no styles, and its update has none to serve.
  it('serves no stylesheet for a style field with a computed key', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const computedCssPath = join(appDir, 'ps-computed-own.component.css')
    const computedPath = join(appDir, 'ps-computed.component.ts')
    writeFileSync(computedCssPath, '.PS_COMPUTED_OWN_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      const K = 'styleUrls';
      @Component({
        selector: 'app-ps-computed',
        template: '<p>computed</p>',
        [K]: ['./ps-computed-own.component.css'],
      })
      export class ComputedKeyComponent {}
    `
    writeFileSync(computedPath, source)
    const transformed = await transformSource(plugin, source, computedPath)
    expect(transformed?.code).toContain('ComputedKeyComponent_Template')
    expect(transformed?.code).not.toContain('PS_COMPUTED_OWN_MARKER')

    writeFileSync(computedCssPath, '.PS_COMPUTED_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(computedCssPath),
      [{ id: normalizePath(computedCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${computedPath}@ComputedKeyComponent`,
    )
    expect(body).toBe('')
  })

  // A spread is the one unreadable form the compiler ALSO drops, so
  // "declares no styles" is what the compiled component actually gets.
  // Falling back here would hand this class its sibling's CSS instead.
  it('serves no styles for a spread-only decorator, matching the compiler', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const spreadSibCssPath = join(appDir, 'ps-spread-sib.component.css')
    const spreadPath = join(appDir, 'ps-spread.component.ts')
    writeFileSync(spreadSibCssPath, '.PS_SPREAD_SIB_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      const BASE = { selector: 'app-ps-spread' };
      @Component({
        template: '<p>spread</p>',
        ...BASE,
      })
      export class SpreadComponent {}
      @Component({
        selector: 'app-ps-spread-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-spread-sib.component.css'],
      })
      export class SpreadSiblingComponent {}
    `
    writeFileSync(spreadPath, source)
    await transformSource(plugin, source, spreadPath)

    writeFileSync(spreadSibCssPath, '.PS_SPREAD_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(spreadSibCssPath),
      [{ id: normalizePath(spreadSibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, spreadPath, source, [
      '<p>spread</p>',
      '<p>spread!</p>',
    ])

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${spreadPath}@SpreadComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS_SPREAD_SIB_MARKER')
  })

  // A spread INSIDE a `styleUrls` array is dropped by the compiler the same
  // way, before any constant is resolved — so this class compiles to exactly
  // the one path it spells out, and that is what it must be served.
  it('serves only the spelled-out entry of a styleUrls array with a spread', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const ownCssPath = join(appDir, 'ps-spreadarr-own.component.css')
    const sibCssPath = join(appDir, 'ps-spreadarr-sib.component.css')
    const spreadArrPath = join(appDir, 'ps-spreadarr.component.ts')
    writeFileSync(ownCssPath, '.PS_SPREADARR_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS_SPREADARR_SIB_MARKER { color: blue; }')

    const source = `
      import { Component } from '@angular/core';
      const SHARED = [];
      @Component({
        selector: 'app-ps-spreadarr',
        template: '<p>own</p>',
        styleUrls: [...SHARED, './ps-spreadarr-own.component.css'],
      })
      export class SpreadArrayComponent {}
      @Component({
        selector: 'app-ps-spreadarr-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-spreadarr-sib.component.css'],
      })
      export class SpreadArraySiblingComponent {}
    `
    writeFileSync(spreadArrPath, source)
    await transformSource(plugin, source, spreadArrPath)

    // Edit the SIBLING's stylesheet, and then the class itself.
    writeFileSync(sibCssPath, '.PS_SPREADARR_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(sibCssPath),
      [{ id: normalizePath(sibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, spreadArrPath, source, ['<p>own</p>', '<p>own!</p>'])

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${spreadArrPath}@SpreadArrayComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_SPREADARR_OWN_MARKER')
    expect(body).not.toContain('PS_SPREADARR_SIB_MARKER')
  })
  it('serves a styleUrls entry written with a JavaScript escape', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const escCssPath = join(appDir, 'ps-esc.component.css')
    const escSibCssPath = join(appDir, 'ps-esc-sib.component.css')
    const escPath = join(appDir, 'ps-esc.component.ts')
    writeFileSync(escCssPath, '.PS_ESC_OWN_MARKER { color: red; }')
    writeFileSync(escSibCssPath, '.PS_ESC_SIB_MARKER { color: blue; }')

    // `\u002e` is `.` — the cooked value is `./ps-esc.component.css`, which
    // is what the extractor reports and what the compiler resolves. A raw
    // source slice yields a path that does not exist.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-esc',
        template: '<p>esc</p>',
        styleUrls: ['\\u002e/ps-esc\\u002ecomponent.css'],
      })
      export class EscComponent {}
      @Component({
        selector: 'app-ps-esc-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-esc-sib.component.css'],
      })
      export class EscSiblingComponent {}
    `
    writeFileSync(escPath, source)
    await transformSource(plugin, source, escPath)

    writeFileSync(escSibCssPath, '.PS_ESC_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(escSibCssPath),
      [{ id: normalizePath(escSibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, escPath, source, ['<p>esc</p>', '<p>esc!</p>'])

    const body = await invokeAngularMiddleware(getMiddleware(mockServer), `${escPath}@EscComponent`)
    expect(body).not.toBe('')
    expect(body).toContain('PS_ESC_OWN_MARKER')
    expect(body).not.toContain('PS_ESC_SIB_MARKER')
  })

  it('ignores a commented-out decorator when picking the styles of a class', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const realCssPath = join(appDir, 'ps-cmt-real.component.css')
    const oldCssPath = join(appDir, 'ps-cmt-old.component.css')
    const cmtSibCssPath = join(appDir, 'ps-cmt-sib.component.css')
    const cmtPath = join(appDir, 'ps-cmt.component.ts')
    writeFileSync(realCssPath, '.PS_CMT_REAL_MARKER { color: red; }')
    writeFileSync(oldCssPath, '.PS_CMT_OLD_MARKER { color: blue; }')
    writeFileSync(cmtSibCssPath, '.PS_CMT_SIB_MARKER { color: teal; }')

    // A leftover commented decorator sits between the real one and the class.
    // Enumeration must not pair the class with the commented occurrence.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps-cmt',
        template: '<p>cmt</p>',
        styleUrls: ['./ps-cmt-real.component.css'],
      })
      // @Component({ styleUrl: './ps-cmt-old.component.css' })
      export class CommentedComponent {}
      @Component({
        selector: 'app-ps-cmt-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-cmt-sib.component.css'],
      })
      export class CommentedSiblingComponent {}
    `
    writeFileSync(cmtPath, source)
    await transformSource(plugin, source, cmtPath)

    writeFileSync(cmtSibCssPath, '.PS_CMT_SIB_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(cmtSibCssPath),
      [{ id: normalizePath(cmtSibCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    await editComponents(plugin, mockServer, cmtPath, source, ['<p>cmt</p>', '<p>cmt!</p>'])

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${cmtPath}@CommentedComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_CMT_REAL_MARKER')
    expect(body).not.toContain('PS_CMT_OLD_MARKER')
    expect(body).not.toContain('PS_CMT_SIB_MARKER')
  })
  it('serves the own stylesheet of a class using a shorthand `styleUrl`', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const ownCssPath = join(appDir, 'ps-shorthand-own.component.css')
    const sibCssPath = join(appDir, 'ps-shorthand-sib.component.css')
    const shorthandPath = join(appDir, 'ps-shorthand.component.ts')
    writeFileSync(ownCssPath, '.PS_SHORTHAND_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS_SHORTHAND_SIB_MARKER { color: red; }')

    // A shorthand `styleUrl,` is a style field backed by a same-file const;
    // the extractor folds it (verified: ./ps-shorthand-own.component.css).
    const source = `
      import { Component } from '@angular/core';
      const styleUrl = './ps-shorthand-own.component.css';
      @Component({
        selector: 'app-ps-shorthand',
        template: '<p>shorthand</p>',
        styleUrl,
      })
      export class ShorthandComponent {}
      @Component({
        selector: 'app-ps-shorthand-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps-shorthand-sib.component.css'],
      })
      export class ShorthandSiblingComponent {}
    `
    writeFileSync(shorthandPath, source)
    await transformSource(plugin, source, shorthandPath)

    writeFileSync(ownCssPath, '.PS_SHORTHAND_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)
    expectDispatched(mockServer, `${shorthandPath}@ShorthandComponent`)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${shorthandPath}@ShorthandComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS_SHORTHAND_OWN_MARKER')
    // The sibling's stylesheet used to ride along here, because the endpoint
    // fell back to the file-level union for any field it could not read.
    // That was the #456 contamination; the per-class metadata removes it.
    expect(body).not.toContain('PS_SHORTHAND_SIB_MARKER')
  })

  // ----------------------------------------------------------------
  // Issue #457 — a component that LOSES its last style must be cleared
  // ----------------------------------------------------------------
  // The HMR module opens with `...ClassName.\u0275cmp`, so any property it
  // does not emit keeps its previous value. Omitting `styles` therefore
  // leaves the old CSS applied until a full reload. An empty answer has to
  // travel all the way to a definition without styles.
  //
  // The counterweight is that a FAILED read is not an empty one: an editor's
  // atomic write leaves a window where the stylesheet is missing, and
  // reporting the component styleless there would wipe live CSS. Those cases
  // must still omit the key.

  it('clears an inline `styles` array that lost its last entry', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const inlineDropPath = join(appDir, 'ps457-inline-drop.component.ts')
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-inline-drop',
        template: '<p>drop</p>',
        styles: ['.PS457_INLINE_MARKER { color: red; }'],
      })
      export class InlineDropComponent {}
    `
    writeFileSync(inlineDropPath, source)
    await transformSource(plugin, source, inlineDropPath)

    // The last inline style is removed. No styles is a definitive answer.
    const edited = source.replace(`['.PS457_INLINE_MARKER { color: red; }']`, '[]')
    writeFileSync(inlineDropPath, edited)
    const ctx = createMockHmrContext(inlineDropPath, [{ id: inlineDropPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${inlineDropPath}@InlineDropComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${inlineDropPath}@InlineDropComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS457_INLINE_MARKER')
    expectNoStyles(body)
  })

  it('clears the styles of a class whose only stylesheet became empty', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const emptyCssPath = join(appDir, 'ps457-empty.component.css')
    const emptyPath = join(appDir, 'ps457-empty.component.ts')
    writeFileSync(emptyCssPath, '.PS457_EMPTY_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-empty',
        template: '<p>empty</p>',
        styleUrls: ['./ps457-empty.component.css'],
      })
      export class EmptyCssComponent {}
    `
    writeFileSync(emptyPath, source)
    await transformSource(plugin, source, emptyPath)

    // Read successfully, holds nothing: definitively styleless.
    writeFileSync(emptyCssPath, '')
    const ctx = createMockHmrContext(
      normalizePath(emptyCssPath),
      [{ id: normalizePath(emptyCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${emptyPath}@EmptyCssComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS457_EMPTY_MARKER')
    expectNoStyles(body)
  })

  it('clears the styles of a class whose only stylesheet became whitespace', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const wsCssPath = join(appDir, 'ps457-ws.component.css')
    const wsPath = join(appDir, 'ps457-ws.component.ts')
    writeFileSync(wsCssPath, '.PS457_WS_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-ws',
        template: '<p>ws</p>',
        styleUrls: ['./ps457-ws.component.css'],
      })
      export class WhitespaceCssComponent {}
    `
    writeFileSync(wsPath, source)
    await transformSource(plugin, source, wsPath)

    // Angular drops whitespace-only styles (`style.trim().length > 0`), so a
    // file holding only blank lines is styleless too, not "unknown".
    writeFileSync(wsCssPath, '\n   \n\t\n')
    const ctx = createMockHmrContext(
      normalizePath(wsCssPath),
      [{ id: normalizePath(wsCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${wsPath}@WhitespaceCssComponent`,
    )
    expect(body).not.toBe('')
    expect(body).not.toContain('PS457_WS_MARKER')
    expectNoStyles(body)
  })

  it('keeps the styles of a class whose stylesheet cannot be read', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const goneCssPath = join(appDir, 'ps457-gone.component.css')
    const gonePath = join(appDir, 'ps457-gone.component.ts')
    writeFileSync(goneCssPath, '.PS457_GONE_MARKER { color: red; }')

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-gone',
        template: '<p>gone</p>',
        styleUrls: ['./ps457-gone.component.css'],
      })
      export class GoneCssComponent {}
    `
    writeFileSync(gonePath, source)
    await transformSource(plugin, source, gonePath)

    // A read failure is not evidence of stylelessness: no module that changes
    // `styles` may be served, which leaves the live CSS on.
    rmSync(goneCssPath, { force: true })
    const ctx = createMockHmrContext(
      normalizePath(goneCssPath),
      [{ id: normalizePath(goneCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${gonePath}@GoneCssComponent`,
    )
    expect(expectFailedUpdate(mockServer, body).message).toBe(
      "NG2008: Could not find stylesheet file './ps457-gone.component.css'.",
    )
  })

  it('serves the styles of a class whose `styles` names an array constant', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const constPath = join(appDir, 'ps457-const.component.ts')
    // `styles` is evaluated statically, so `styles: PS457_STYLES` compiles with
    // the constant's styles, and the update carries the same ones.
    const source = `
      import { Component } from '@angular/core';
      const PS457_STYLES = ['.PS457_CONST_MARKER { color: red; }'];
      @Component({
        selector: 'app-ps457-const',
        template: '<p>one</p>',
        styles: PS457_STYLES,
      })
      export class ConstStylesComponent {}
    `
    writeFileSync(constPath, source)
    await transformSource(plugin, source, constPath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(constPath, edited)
    const ctx = createMockHmrContext(constPath, [{ id: constPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${constPath}@ConstStylesComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${constPath}@ConstStylesComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS457_CONST_MARKER[_ngcontent-%COMP%]')
  })
  it('serves an array-constant `styles` beside an empty sibling stylesheet', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const fbEmptyCssPath = join(appDir, 'ps457-fb-empty.component.css')
    const fbEmptyPath = join(appDir, 'ps457-fb-empty.component.ts')
    // Empty, but read SUCCESSFULLY — it contributes an empty string, which is
    // the exact shape the class-level branch treats as a definitive clear.
    writeFileSync(fbEmptyCssPath, '')

    // Two classes. `FbEmptyOwnerComponent` declares `styles: PS457_FB_STYLES`,
    // an array constant, and compiles with its styles. What this pins is that
    // the SIBLING has no say: its stylesheet is neither consulted for this
    // class's answer nor able to turn it into something else.
    const source = `
      import { Component } from '@angular/core';
      const PS457_FB_STYLES = ['.PS457_FB_MARKER { color: red; }'];
      @Component({
        selector: 'app-ps457-fb-empty',
        template: '<p>one</p>',
        styles: PS457_FB_STYLES,
      })
      export class FbEmptyOwnerComponent {}
      @Component({
        selector: 'app-ps457-fb-empty-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps457-fb-empty.component.css'],
      })
      export class FbEmptySiblingComponent {}
    `
    writeFileSync(fbEmptyPath, source)
    await transformSource(plugin, source, fbEmptyPath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(fbEmptyPath, edited)
    const ctx = createMockHmrContext(fbEmptyPath, [{ id: fbEmptyPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${fbEmptyPath}@FbEmptyOwnerComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${fbEmptyPath}@FbEmptyOwnerComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS457_FB_MARKER[_ngcontent-%COMP%]')
    expect(body).not.toContain('styles: []')
  })

  it('serves an array-constant `styles` beside a whitespace sibling stylesheet', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const fbWsCssPath = join(appDir, 'ps457-fb-ws.component.css')
    const fbWsPath = join(appDir, 'ps457-fb-ws.component.ts')
    // Whitespace-only reads back as a whitespace-only string, which the
    // binding drops just like an empty one — same sibling, one step later.
    writeFileSync(fbWsCssPath, '\n   \n\t\n')

    const source = `
      import { Component } from '@angular/core';
      const PS457_FB_WS_STYLES = ['.PS457_FB_WS_MARKER { color: red; }'];
      @Component({
        selector: 'app-ps457-fb-ws',
        template: '<p>one</p>',
        styles: PS457_FB_WS_STYLES,
      })
      export class FbWsOwnerComponent {}
      @Component({
        selector: 'app-ps457-fb-ws-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps457-fb-ws.component.css'],
      })
      export class FbWsSiblingComponent {}
    `
    writeFileSync(fbWsPath, source)
    await transformSource(plugin, source, fbWsPath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(fbWsPath, edited)
    const ctx = createMockHmrContext(fbWsPath, [{ id: fbWsPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${fbWsPath}@FbWsOwnerComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${fbWsPath}@FbWsOwnerComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS457_FB_WS_MARKER[_ngcontent-%COMP%]')
    expect(body).not.toContain('styles: []')
  })

  // An update defines `styles` as a whole: one with only the stylesheets that
  // could be read would remove the CSS of the others from the page. So nothing
  // is served while one is missing, and the page says why an edit of a healthy
  // sibling does not show. (The transform fails for such a class, too: with
  // Vite, a page only has it when the stylesheet was deleted afterwards.)

  it('serves nothing for a class whose other stylesheet is missing', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const partialOkCssPath = join(appDir, 'ps457-partial-ok.component.css')
    const partialGoneCssPath = join(appDir, 'ps457-partial-gone.component.css')
    const partialPath = join(appDir, 'ps457-partial.component.ts')
    writeFileSync(partialOkCssPath, '.PS457_PARTIAL_MARKER { color: red; }')
    // Never written: this one is unreadable on every attempt, so the read is
    // permanently incomplete and there is nothing a retry could recover.
    rmSync(partialGoneCssPath, { force: true })

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-partial',
        template: '<p>partial</p>',
        styleUrls: [
          './ps457-partial-ok.component.css',
          './ps457-partial-gone.component.css',
        ],
      })
      export class PartialCssComponent {}
    `
    writeFileSync(partialPath, source)
    await transformSource(plugin, source, partialPath)

    // The user edits the HEALTHY stylesheet.
    writeFileSync(partialOkCssPath, '.PS457_PARTIAL_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(partialOkCssPath),
      [{ id: normalizePath(partialOkCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${partialPath}@PartialCssComponent`,
    )
    expect(expectFailedUpdate(mockServer, body).message).toBe(
      "NG2008: Could not find stylesheet file './ps457-partial-gone.component.css'.",
    )
  })

  it('serves nothing for a class with inline styles whose styleUrl is missing', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const inlineKeptCssPath = join(appDir, 'ps457-inline-kept.component.css')
    const inlineKeptPath = join(appDir, 'ps457-inline-kept.component.ts')
    rmSync(inlineKeptCssPath, { force: true })

    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-inline-kept',
        template: '<p>one</p>',
        styles: ['.PS457_INLINE_KEPT_MARKER { color: red; }'],
        styleUrls: ['./ps457-inline-kept.component.css'],
      })
      export class InlineKeptComponent {}
    `
    writeFileSync(inlineKeptPath, source)
    await transformSource(plugin, source, inlineKeptPath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(inlineKeptPath, edited)
    const ctx = createMockHmrContext(inlineKeptPath, [{ id: inlineKeptPath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${inlineKeptPath}@InlineKeptComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${inlineKeptPath}@InlineKeptComponent`,
    )
    expect(expectFailedUpdate(mockServer, body).message).toBe(
      "NG2008: Could not find stylesheet file './ps457-inline-kept.component.css'.",
    )
  })

  it('serves nothing for a class whose only stylesheet is missing', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const onlyGoneCssPath = join(appDir, 'ps457-only-gone.component.css')
    const onlyGonePath = join(appDir, 'ps457-only-gone.component.ts')
    rmSync(onlyGoneCssPath, { force: true })

    // `styles: []` here would clear the CSS the missing stylesheet used to
    // supply.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps457-only-gone',
        template: '<p>one</p>',
        styleUrls: ['./ps457-only-gone.component.css'],
      })
      export class OnlyGoneComponent {}
    `
    writeFileSync(onlyGonePath, source)
    await transformSource(plugin, source, onlyGonePath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(onlyGonePath, edited)
    const ctx = createMockHmrContext(onlyGonePath, [{ id: onlyGonePath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${onlyGonePath}@OnlyGoneComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${onlyGonePath}@OnlyGoneComponent`,
    )
    expect(expectFailedUpdate(mockServer, body).message).toBe(
      "NG2008: Could not find stylesheet file './ps457-only-gone.component.css'.",
    )
  })

  // ----------------------------------------------------------------
  // Issue #456 — styles the compiler folds but a text scan cannot read
  // ----------------------------------------------------------------
  // A constant, an interpolated template literal or a constant mixed into an
  // array holds no readable string literal in the decorator TEXT, so the old
  // endpoint declared the class's styles unknown and served the FILE-LEVEL
  // union instead. In every fixture below a styled SIBLING is declared first,
  // so that union carried its stylesheet straight onto this class.
  //
  // `extract_component_metadata` folds all of these — it is the same call,
  // with the same `collect_string_consts` table, that `transform.rs` uses to
  // build the `\u0275cmp` — so the per-class answer is now definitive.

  it('serves the own stylesheet of a class whose `styleUrls` entry is interpolated', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const themesDir = join(appDir, 'themes')
    mkdirSync(themesDir, { recursive: true })
    const ownCssPath = join(themesDir, 'ps456-dir-own.component.css')
    const sibCssPath = join(appDir, 'ps456-dir-sib.component.css')
    const dirPath = join(appDir, 'ps456-dir.component.ts')
    writeFileSync(ownCssPath, '.PS456_DIR_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS456_DIR_SIB_MARKER { color: blue; }')

    const source = `
      import { Component } from '@angular/core';
      const PS456_DIR = './themes';
      @Component({
        selector: 'app-ps456-dir-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps456-dir-sib.component.css'],
      })
      export class DirSiblingComponent {}
      @Component({
        selector: 'app-ps456-dir-own',
        template: '<p>own</p>',
        styleUrls: [\`\${PS456_DIR}/ps456-dir-own.component.css\`],
      })
      export class DirOwnComponent {}
    `
    writeFileSync(dirPath, source)
    await transformSource(plugin, source, dirPath)

    writeFileSync(ownCssPath, '.PS456_DIR_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${dirPath}@DirOwnComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS456_DIR_OWN_MARKER')
    expect(body).toContain('green')
    expect(body).not.toContain('PS456_DIR_SIB_MARKER')
  })

  it('serves both entries when a `styleUrls` array mixes a constant with its own literal', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sharedCssPath = join(appDir, 'ps456-shared.component.css')
    const ownCssPath = join(appDir, 'ps456-mix-own.component.css')
    const sibCssPath = join(appDir, 'ps456-mix-sib.component.css')
    const mixPath = join(appDir, 'ps456-mix.component.ts')
    writeFileSync(sharedCssPath, '.PS456_SHARED_MARKER { color: red; }')
    writeFileSync(ownCssPath, '.PS456_MIX_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS456_MIX_SIB_MARKER { color: blue; }')

    const source = `
      import { Component } from '@angular/core';
      const PS456_SHARED = './ps456-shared.component.css';
      @Component({
        selector: 'app-ps456-mix-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps456-mix-sib.component.css'],
      })
      export class MixSiblingComponent {}
      @Component({
        selector: 'app-ps456-mix-own',
        template: '<p>own</p>',
        styleUrls: [PS456_SHARED, './ps456-mix-own.component.css'],
      })
      export class MixOwnComponent {}
    `
    writeFileSync(mixPath, source)
    await transformSource(plugin, source, mixPath)

    writeFileSync(ownCssPath, '.PS456_MIX_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mixPath}@MixOwnComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS456_SHARED_MARKER')
    expect(body).toContain('PS456_MIX_OWN_MARKER')
    expect(body).not.toContain('PS456_MIX_SIB_MARKER')
    // Resolved in declaration order, the order `resolve_styles` appends them.
    expect(body.indexOf('PS456_SHARED_MARKER')).toBeLessThan(body.indexOf('PS456_MIX_OWN_MARKER'))
  })

  it('serves the folded inline `styles` of a class beside a styled sibling', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sibCssPath = join(appDir, 'ps456-inline-sib.component.css')
    const inlinePath = join(appDir, 'ps456-inline.component.ts')
    writeFileSync(sibCssPath, '.PS456_INLINE_SIB_MARKER { color: blue; }')

    // A STRING const — the kind `collect_string_consts` folds — used as the
    // one entry of an inline `styles` array.
    const source = `
      import { Component } from '@angular/core';
      const PS456_INLINE_STYLE = '.PS456_INLINE_OWN_MARKER { color: red; }';
      @Component({
        selector: 'app-ps456-inline-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps456-inline-sib.component.css'],
      })
      export class InlineSiblingComponent {}
      @Component({
        selector: 'app-ps456-inline-own',
        template: '<p>one</p>',
        styles: [PS456_INLINE_STYLE],
      })
      export class InlineOwnComponent {}
    `
    writeFileSync(inlinePath, source)
    await transformSource(plugin, source, inlinePath)

    const edited = source.replace('<p>one</p>', '<p>two</p>')
    writeFileSync(inlinePath, edited)
    const ctx = createMockHmrContext(inlinePath, [{ id: inlinePath }], mockServer)
    await callHandleHotUpdate(plugin, ctx)

    expectDispatched(mockServer, `${inlinePath}@InlineOwnComponent`)
    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${inlinePath}@InlineOwnComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('PS456_INLINE_OWN_MARKER')
    expect(body).not.toContain('PS456_INLINE_SIB_MARKER')
  })

  // The invariant the whole design rests on: what the metadata resolves IS
  // what the component compiles with. This test pins both sides at once —
  // it compares the styles the plugin's own transform baked into the class's
  // `\u0275cmp` against the styles the endpoint serves for that class. If the
  // extractor and the compiler ever disagree, one of these two halves moves
  // and the test fails.
  it('serves exactly the styles the compiler resolved for a const-folded `styleUrls`', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const themesDir = join(appDir, 'themes')
    mkdirSync(themesDir, { recursive: true })
    const ownCssPath = join(themesDir, 'ps456-inv-own.component.css')
    const sibCssPath = join(appDir, 'ps456-inv-sib.component.css')
    const invPath = join(appDir, 'ps456-inv.component.ts')
    writeFileSync(ownCssPath, '.PS456_INV_OWN_MARKER { color: red; }')
    writeFileSync(sibCssPath, '.PS456_INV_SIB_MARKER { color: blue; }')

    const source = `
      import { Component } from '@angular/core';
      const PS456_INV_DIR = './themes';
      @Component({
        selector: 'app-ps456-inv-sib',
        template: '<p>sib</p>',
        styleUrls: ['./ps456-inv-sib.component.css'],
      })
      export class InvSiblingComponent {}
      @Component({
        selector: 'app-ps456-inv-own',
        template: '<p>own</p>',
        styleUrls: [\`\${PS456_INV_DIR}/ps456-inv-own.component.css\`],
      })
      export class InvOwnComponent {}
    `
    writeFileSync(invPath, source)
    const transformed = await transformSource(plugin, source, invPath)

    // What the COMPILER produced for this class. Everything from its own
    // `class` keyword to the end of the emitted file belongs to it: the
    // sibling is declared first, so nothing of the sibling's follows.
    const compiled = transformed?.code ?? ''
    const ownStart = compiled.indexOf('class InvOwnComponent')
    expect(ownStart, 'expected the transform to emit InvOwnComponent').toBeGreaterThan(-1)
    const compiledOwn = compiled.slice(ownStart)
    expect(compiledOwn).toContain('PS456_INV_OWN_MARKER')
    expect(compiledOwn).not.toContain('PS456_INV_SIB_MARKER')

    // What the ENDPOINT serves for the same class must agree.
    writeFileSync(ownCssPath, '.PS456_INV_OWN_MARKER { color: green; }')
    const ctx = createMockHmrContext(
      normalizePath(ownCssPath),
      [{ id: normalizePath(ownCssPath) }],
      mockServer,
    )
    await callHandleHotUpdate(plugin, ctx)

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${invPath}@InvOwnComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('PS456_INV_OWN_MARKER')
    expect(body).not.toContain('PS456_INV_SIB_MARKER')
  })

  // ----------------------------------------------------------------
  // The endpoint re-parses the file from DISK; `transform` compiled the
  // `code` Vite handed it. Those are different byte streams whenever an
  // upstream `load` / `transform: { order: 'pre' }` rewrote the module.
  //
  // For every form the extractor cannot evaluate, the disk parse yields NO
  // styles — which, taken as definitive, emits `styles: []` and wipes CSS
  // the component really does have. So an empty answer may only clear when
  // the stripped disk source matches the stripped source the component
  // compiled from; otherwise it is unknown and `styles` is omitted.
  // ----------------------------------------------------------------

  it('serves the styles of a class whose disk `styles` names an array constant the transform never saw', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const arrHtmlPath = join(appDir, 'ps458-arr.component.html')
    const arrPath = join(appDir, 'ps458-arr.component.ts')
    writeFileSync(arrHtmlPath, '<p>one</p>')

    // What is ON DISK: an array constant, which evaluates to the same styles
    // the rewritten code compiled with.
    const diskSource = `
      import { Component } from '@angular/core';
      const PS458_ARR = ['.PS458_ARR_MARKER { color: red; }'];
      @Component({
        selector: 'app-ps458-arr',
        templateUrl: './ps458-arr.component.html',
        styles: PS458_ARR,
      })
      export class ArrConstComponent {}
    `
    writeFileSync(arrPath, diskSource)

    // What VITE HANDS `transform`: an upstream rewrite already expanded the
    // reference, so the compiled component really does carry the style.
    const transformCode = diskSource.replace(
      'styles: PS458_ARR',
      `styles: ['.PS458_ARR_MARKER { color: red; }']`,
    )
    const transformed = await transformSource(plugin, transformCode, arrPath)
    expect(transformed?.code ?? '', 'expected the compile to carry the style').toContain(
      'PS458_ARR_MARKER',
    )

    // Edit the external template alone — nothing about the styles changed.
    writeFileSync(arrHtmlPath, '<p>two</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(arrHtmlPath),
        [{ id: normalizePath(arrHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${arrPath}@ArrConstComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS458_ARR_MARKER[_ngcontent-%COMP%]')
    expect(body).not.toContain('styles: []')
  })

  it('serves the styles of a class whose disk `styles` names an imported constant', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const impHtmlPath = join(appDir, 'ps458-imp.component.html')
    const impPath = join(appDir, 'ps458-imp.component.ts')
    writeFileSync(impHtmlPath, '<p>one</p>')
    writeFileSync(
      join(appDir, 'ps458-imp-styles.ts'),
      `export const PS458_IMP = ['.PS458_IMP_MARKER { color: red; }'];\n`,
    )

    // The update is compiled with the transform's options, so
    // `resolveImportedValues` follows the import for it too and the update
    // carries the styles the component was compiled with.
    const diskSource = `
      import { Component } from '@angular/core';
      import { PS458_IMP } from './ps458-imp-styles';
      @Component({
        selector: 'app-ps458-imp',
        templateUrl: './ps458-imp.component.html',
        styles: PS458_IMP,
      })
      export class ImportedConstComponent {}
    `
    writeFileSync(impPath, diskSource)

    const transformed = await transformSource(plugin, diskSource, impPath)
    expect(transformed?.code ?? '').toContain('PS458_IMP_MARKER')

    writeFileSync(impHtmlPath, '<p>two</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(impHtmlPath),
        [{ id: normalizePath(impHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${impPath}@ImportedConstComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS458_IMP_MARKER[_ngcontent-%COMP%]')
  })

  it('serves both style lists of a class mixing imported `styles` with `styleUrls`', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const mixHtmlPath = join(appDir, 'ps458-mix.component.html')
    const mixPath = join(appDir, 'ps458-mix.component.ts')
    writeFileSync(mixHtmlPath, '<p>one</p>')
    writeFileSync(
      join(appDir, 'ps458-mix-styles.ts'),
      `export const PS458_MIX = ['.PS458_MIX_MARKER { color: red; }'];\n`,
    )
    writeFileSync(join(appDir, 'ps458-mix.css'), '.PS458_MIX_EXT { color: blue; }\n')

    // The transform resolves the import and compiles BOTH style lists, and
    // the update, compiled with the same options, does too: serving only the
    // external CSS would drop the imported inline styles.
    const diskSource = `
      import { Component } from '@angular/core';
      import { PS458_MIX } from './ps458-mix-styles';
      @Component({
        selector: 'app-ps458-mix',
        templateUrl: './ps458-mix.component.html',
        styles: PS458_MIX,
        styleUrls: ['./ps458-mix.css'],
      })
      export class MixedStylesComponent {}
    `
    writeFileSync(mixPath, diskSource)

    const transformed = await transformSource(plugin, diskSource, mixPath)
    expect(transformed?.code ?? '').toContain('PS458_MIX_MARKER')
    expect(transformed?.code ?? '').toContain('PS458_MIX_EXT')

    writeFileSync(mixHtmlPath, '<p>two</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(mixHtmlPath),
        [{ id: normalizePath(mixHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${mixPath}@MixedStylesComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    const inline = body.indexOf('.PS458_MIX_MARKER[_ngcontent-%COMP%]')
    const external = body.indexOf('.PS458_MIX_EXT[_ngcontent-%COMP%]')
    expect(external).toBeGreaterThan(-1)
    expect(inline).toBeGreaterThan(external)
  })

  it('serves the styles of a class whose disk `styles` is a `.concat(...)` call', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const catHtmlPath = join(appDir, 'ps458-cat.component.html')
    const catPath = join(appDir, 'ps458-cat.component.ts')
    writeFileSync(catHtmlPath, '<p>one</p>')

    // A call the strip cannot read (its value has no `[` / quote opener), but
    // one that evaluates statically, to the styles the rewritten code has.
    const diskSource = `
      import { Component } from '@angular/core';
      const PS458_CAT_BASE = ['.PS458_CAT_MARKER { color: red; }'];
      @Component({
        selector: 'app-ps458-cat',
        templateUrl: './ps458-cat.component.html',
        styles: PS458_CAT_BASE.concat(['.PS458_CAT_EXTRA { color: blue; }']),
      })
      export class ConcatStylesComponent {}
    `
    writeFileSync(catPath, diskSource)

    const transformCode = diskSource.replace(
      `styles: PS458_CAT_BASE.concat(['.PS458_CAT_EXTRA { color: blue; }']),`,
      `styles: ['.PS458_CAT_MARKER { color: red; }', '.PS458_CAT_EXTRA { color: blue; }'],`,
    )
    const transformed = await transformSource(plugin, transformCode, catPath)
    expect(transformed?.code ?? '').toContain('PS458_CAT_MARKER')

    writeFileSync(catHtmlPath, '<p>two</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(catHtmlPath),
        [{ id: normalizePath(catHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${catPath}@ConcatStylesComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expect(body).toContain('.PS458_CAT_MARKER[_ngcontent-%COMP%]')
    expect(body).toContain('.PS458_CAT_EXTRA[_ngcontent-%COMP%]')
  })

  // The counterweight: when the endpoint IS looking at the source the
  // component compiled from, a genuinely styleless class must still clear.
  // The gate adds evidence for the destructive answer; it does not retire it.
  it('still clears via the external-resource path when the disk source is the compiled one', async () => {
    const plugin = getAngularPlugin()
    const mockServer = await setupPluginWithRealConfig(plugin)

    const sameHtmlPath = join(appDir, 'ps458-same.component.html')
    const samePath = join(appDir, 'ps458-same.component.ts')
    writeFileSync(sameHtmlPath, '<p>one</p>')

    // Disk and transform code are byte-identical, and the class has already
    // lost its last inline style. Nothing is unknown here.
    const source = `
      import { Component } from '@angular/core';
      @Component({
        selector: 'app-ps458-same',
        templateUrl: './ps458-same.component.html',
        styles: [],
      })
      export class SameSourceComponent {}
    `
    writeFileSync(samePath, source)
    await transformSource(plugin, source, samePath)

    writeFileSync(sameHtmlPath, '<p>two</p>')
    await callHandleHotUpdate(
      plugin,
      createMockHmrContext(
        normalizePath(sameHtmlPath),
        [{ id: normalizePath(sameHtmlPath) }],
        mockServer,
      ),
    )

    const body = await invokeAngularMiddleware(
      getMiddleware(mockServer),
      `${samePath}@SameSourceComponent`,
    )
    expect(body).not.toBe('')
    expect(body).toContain('two')
    expectNoStyles(body)
  })
})

describe('a template edited while its component fails to compile', () => {
  it('is compiled from the edited file once the component compiles again', async () => {
    const dir = join(tempDir, 'src', 'stale')
    mkdirSync(dir, { recursive: true })
    const template = join(dir, 'stale.component.html')
    const component = join(dir, 'stale.component.ts')
    const source = `
      import { Component } from '@angular/core';

      @Component({ selector: 'app-stale', templateUrl: './stale.component.html' })
      export class StaleComponent {}
    `
    writeFileSync(component, source)
    writeFileSync(template, '<h1>Before</h1>')

    const plugin = getAngularPlugin()
    const server = await setupPluginWithServer(plugin)
    const transform = async (code: string) => {
      if (!plugin.transform || typeof plugin.transform === 'function') {
        throw new Error('Expected plugin transform handler')
      }
      return (await plugin.transform.handler.call(
        { error() {}, warn() {}, addWatchFile() {} } as any,
        code,
        component,
        {} as any,
      )) as { code: string } | undefined
    }

    expect((await transform(source))?.code).toContain('Before')

    // the component stops compiling, and its template is edited meanwhile
    await transform(
      source.replace('export class StaleComponent {}', 'export class StaleComponent { x = ; }'),
    ).catch(() => {})
    writeFileSync(template, '<h1>After</h1>')
    await callHandleHotUpdate(plugin, createMockHmrContext(template, [], server))

    const fixed = (await transform(source))?.code
    expect(fixed).toContain('After')
    expect(fixed).not.toContain('Before')
  })
})

describe('a component without HMR code', () => {
  it('takes a reload of the page for its template and stylesheet', async () => {
    const component = join(appDir, 'in-namespace.component.ts')
    const template = join(appDir, 'in-namespace.component.html')
    const style = join(appDir, 'in-namespace.component.css')
    const source = `
      import { Component } from '@angular/core';
      export namespace N {
        @Component({
          selector: 'app-in-namespace',
          templateUrl: './in-namespace.component.html',
          styleUrl: './in-namespace.component.css',
        })
        export class InNamespace {}
      }
      @Component({ selector: 'app-beside', template: 'beside' })
      export class Beside {}
    `
    writeFileSync(component, source)
    writeFileSync(template, '<h1>Before</h1>')
    writeFileSync(style, 'h1 { color: red }')

    const plugin = getAngularPlugin()
    const server = await setupPluginWithServer(plugin)
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    const { code } = (await plugin.transform.handler.call(
      { error() {}, warn() {}, addWatchFile() {} } as any,
      source,
      component,
      {} as any,
    )) as { code: string }
    expect(code).toContain('Beside_HmrLoad')
    expect(code).not.toContain('InNamespace_HmrLoad')

    for (const file of [template, style]) {
      server._wsMessages.length = 0
      writeFileSync(file, file === style ? 'h1 { color: blue }' : '<h1>After</h1>')
      await callHandleHotUpdate(plugin, createMockHmrContext(file, [], server))
      expect(server._wsMessages).toEqual([{ type: 'full-reload', path: '*' }])
    }
  })
})
