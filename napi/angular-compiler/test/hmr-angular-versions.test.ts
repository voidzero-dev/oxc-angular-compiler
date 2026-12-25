/**
 * The HMR code and the update module have the form of the installed Angular version, the plugin
 * serves the update for the URL that the code of each form asks for, and it reloads the page for
 * a component that the version can't update.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

import * as core from '@angular/core'
import { normalizePath, resolveConfig } from 'vite'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

import { generateHmrModule } from '../index.js'
import { angular } from '../vite-plugin/index.js'

let root: string

beforeAll(() => {
  root = realpathSync.native(mkdtempSync(join(tmpdir(), 'hmr-versions-')))
  mkdirSync(join(root, 'src'))
})

afterAll(() => {
  rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

const versionOf = (version: string) => {
  const [release, prerelease] = version.split('-')
  const [major, minor, patch] = release.split('.').map(Number)
  return { major, minor, patch, prerelease }
}

/** The plugin for `version` in a development server, which records its messages. */
async function serve(version: string) {
  const plugin = angular({
    angularVersion: versionOf(version),
    caseSensitiveFileNames: true,
    liveReload: true,
    workspaceRoot: root,
  }).find(({ name }) => name === '@oxc-angular/vite') as any
  const messages: any[] = []
  const middlewares: any[] = []
  const server = {
    watcher: { unwatch() {}, on: vi.fn(), prependListener: vi.fn(), emit: vi.fn() },
    ws: { send: (message: any) => messages.push(message), on: vi.fn() },
    moduleGraph: { getModuleById: () => null, invalidateModule() {} },
    middlewares: { use: (middleware: any) => middlewares.push(middleware) },
    config: { root },
  }
  await plugin.config({}, { command: 'serve', mode: 'development' })
  plugin.configResolved(
    await resolveConfig({ configFile: false, root, logLevel: 'silent' }, 'serve'),
  )
  await plugin.configureServer(server)
  const transform = async (file: string, code: string) => {
    const context = { error() {}, warn() {}, addWatchFile() {} }
    const id = normalizePath(file)
    return ((await plugin.transform.handler.call(context, code, id)) as { code: string }).code
  }
  const edit = async (file: string) => {
    messages.length = 0
    const context = { file: normalizePath(file), modules: [], read: async () => '', server }
    await plugin.handleHotUpdate(context)
    return messages
  }
  const get = (url: string) =>
    new Promise<string | undefined>((done) => {
      const response = { setHeader() {}, end: (body = '') => done(body) }
      middlewares[0]({ url }, response, () => done(undefined))
    })
  return { transform, edit, get }
}

/** The default export of a module with `code`. */
async function evaluate(name: string, code: string) {
  const path = join(root, `${name}.mjs`)
  writeFileSync(path, code)
  return (await import(/* @vite-ignore */ pathToFileURL(path).href)).default
}

/** Runs the HMR code of `code` as the module at `url` of a page. */
async function load(name: string, code: string, url: string) {
  const initializer = code
    .slice(code.lastIndexOf('(() =>', code.indexOf('_HmrLoad')))
    .replace(/\bimport\(/g, 'load(')
    .replaceAll('import.meta', 'meta')
  const loads: { url: string; finish: (module: unknown) => void }[] = []
  const listeners = new Map<string, (data: unknown) => void>()
  const replaced: any[][] = []
  const names = {
    meta: {
      url,
      hot: { accept() {}, on: (event: string, listener: any) => listeners.set(event, listener) },
    },
    load: (specifier: string) =>
      new Promise((finish) => loads.push({ url: new URL(specifier, url).href, finish })),
    ngDevMode: true,
    i0: { ...core, ɵɵreplaceMetadata: (...args: unknown[]) => replaced.push(args) },
    i1: { Dep: 'the class Dep' },
    X: class X {},
    k: 'the value of k',
    Component: core.Component,
  }
  const run = await evaluate(
    name,
    `export default ({ ${Object.keys(names).join()} }) => ${initializer}`,
  )
  run(names)
  return { type: names.X, listeners, loads, replaced }
}

const SOURCE = `import { Component } from '@angular/core'
import { Dep } from './dep'
const k = 1
@Component({ selector: 'x-x', templateUrl: './x.html', providers: [{ provide: 'k', useValue: k }] })
export class X { constructor(dep: Dep) {} }
`

describe('the HMR code by Angular version', () => {
  it.each([
    ['19.0.1', '/@ng/component?c=', false],
    ['19.0.2', '/@ng/component?c=', false],
    ['19.1.0', '/@ng/component?c=', false],
    ['19.1.2', '/base/src/@ng/component?c=', false],
    ['19.1.6', '/base/src/@ng/component?c=', true],
    ['19.2.11', '/base/src/@ng/component?c=', true],
    ['19.2.12', '/base/src/@ng/component?c=', true],
    ['20.0.0-rc.1', '/base/src/@ng/component?c=', true],
    ['20.0.0', '/base/src/@ng/component?c=', true],
  ])('of %s loads an update that defines the component', async (version, route, passesId) => {
    const { transform, edit, get } = await serve(version)
    const file = join(root, 'src', 'x.ts')
    const template = join(root, 'src', 'x.html')
    writeFileSync(file, SOURCE)
    writeFileSync(template, 'one')
    const code = await transform(file, SOURCE)
    writeFileSync(template, 'two')
    const [message, ...rest] = await edit(template)
    expect(rest).toEqual([])
    expect(message).toMatchObject({ event: 'angular:component-update' })
    const { id, timestamp } = message.data

    const page = await load(`x-${version}`, code, 'http://localhost:4200/base/src/x.ts')
    expect([...page.listeners.keys()]).toEqual(
      passesId ? ['angular:component-update', 'angular:invalidate'] : ['angular:component-update'],
    )
    // The load of the page itself.
    expect(page.loads.splice(0)).toHaveLength(1)
    const update = page.listeners.get('angular:component-update')!
    update({ id: 'another', timestamp })
    expect(page.loads).toHaveLength(0)
    update({ id, timestamp })
    expect(page.loads).toHaveLength(1)
    const { url, finish } = page.loads[0]
    expect(url).toBe(`http://localhost:4200${route}${id}&t=${timestamp}`)

    const module = await get(url.slice('http://localhost:4200'.length))
    expect(module).toContain('"two"')
    const updateMetadata = await evaluate(`update-${version}`, module!)
    finish({ default: updateMetadata })
    await vi.waitFor(() => expect(page.replaced).toHaveLength(1))

    const [type, callback, environment, locals, ...more] = page.replaced[0]
    expect(type).toBe(page.type)
    expect(callback).toBe(updateMetadata)
    expect(more).toEqual(passesId ? [expect.objectContaining({ url: expect.any(String) }), id] : [])
    // What `ɵɵreplaceMetadata` does first, in all versions.
    callback.apply(null, [type, environment, ...locals])
    expect(type.ɵcmp.selectors).toEqual([['x-x']])
    expect(type.ɵcmp.template.toString()).toContain('"two"')
    expect(type.ɵfac.toString()).toMatch(/ɵɵdirectiveInject\(ɵhmr1\.Dep\)/)
  })

  it.each([
    ['19.0.0', 'Emulated', 'full-reload'],
    ['19.0.1', 'Emulated', 'angular:component-update'],
    ['19.1.1', 'ShadowDom', 'full-reload'],
    ['19.1.2', 'ShadowDom', 'angular:component-update'],
  ])('of %s for %s: an edit is a %s', async (version, encapsulation, event) => {
    const { transform, edit, get } = await serve(version)
    const files = Object.fromEntries(
      ['x.ts', 'x.html', 'x.css'].map((name) => [name, join(root, 'src', name)]),
    )
    // The other component of the file has HMR code from 19.0.1 on.
    const source = `import { Component, ViewEncapsulation } from '@angular/core'
@Component({
  selector: 'x-x', templateUrl: './x.html', styleUrl: './x.css', styles: 'i { left: 0 }',
  encapsulation: ViewEncapsulation.${encapsulation},
}) export class X {}
@Component({ selector: 'y-y', template: 'y' }) export class Y {}
`
    writeFileSync(files['x.ts'], source)
    writeFileSync(files['x.html'], '<b>one</b>')
    writeFileSync(files['x.css'], 'b { color: red }')
    const code = await transform(files['x.ts'], source)
    const isUpdate = event !== 'full-reload'
    expect(code.includes('X_HmrLoad')).toBe(isUpdate)
    expect(code.includes('Y_HmrLoad')).toBe(version !== '19.0.0')

    // The classes that an edit updates, or the reload. The page loads each update.
    const updated = async (file: string, text: string) => {
      writeFileSync(files[file], text)
      const sent: string[] = []
      for (const { type, event, data } of await edit(files[file])) {
        sent.push(event === undefined ? type : decodeURIComponent(data.id).split('@')[1])
        if (data) expect(await get(`/@ng/component?c=${data.id}&t=${data.timestamp}`)).not.toBe('')
      }
      return sent
    }
    expect(await updated('x.html', '<b>two</b>')).toEqual(isUpdate ? ['X'] : [event])
    expect(await updated('x.css', 'b { color: blue }')).toEqual(isUpdate ? ['X'] : [event])
    // Nothing tells whether it is what a component without HMR code has.
    expect(await updated('x.html', '<b>two</b>')).toEqual(isUpdate ? [] : [event])
    // An edit of `Y` alone, and one of `X` alone.
    const edited = source.replace("template: 'y'", "template: 'z'")
    expect(await updated('x.ts', edited)).toEqual(version === '19.0.0' ? [event] : ['Y'])
    expect(await updated('x.ts', edited.replace('left: 0', 'left: 1px'))).toEqual(
      isUpdate ? ['X'] : [event],
    )
  })

  it('is that of `generateHmrModule` with a version', () => {
    const module = (version?: string) =>
      generateHmrModule(
        'x.ts@X',
        '',
        [],
        undefined,
        undefined,
        version === undefined ? undefined : versionOf(version),
      )
    expect(module('19.0.1')).toContain('function X_UpdateMetadata(X, i0) {\n  X.ɵcmp')
    for (const version of [undefined, '19.0.2']) {
      expect(module(version)).toContain(
        'function X_UpdateMetadata(X, ɵɵnamespaces) {\n  const i0 = ɵɵnamespaces[0];\n  X.ɵcmp',
      )
    }
  })
})
