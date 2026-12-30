/**
 * What Vite's dev server does with the plugin when very many files change at once, as when another
 * branch is checked out: the work for each of them must not grow with the number of files. The
 * tests count the work of 20 to 100 files, which would be that number squared.
 */
import { EventEmitter } from 'node:events'
import { mkdtempSync, realpathSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import fsp from 'node:fs/promises'
import { createServer as createHttpServer } from 'node:http'
import { syncBuiltinESMExports } from 'node:module'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import {
  createServer,
  normalizePath,
  type FullReloadPayload,
  type HotPayload,
  type InlineConfig,
  type ViteDevServer,
} from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { FileChanges } from '../vite-plugin/utils/file-changes.js'
import { SharedRuns } from '../vite-plugin/utils/shared-runs.js'

const spies = vi.hoisted(() => ({
  normalizePath: undefined as unknown as ReturnType<typeof vi.fn>,
}))

vi.mock('vite', async (importOriginal) => {
  const actual = await importOriginal<typeof import('vite')>()
  spies.normalizePath = vi.fn(actual.normalizePath)
  return { ...actual, normalizePath: spies.normalizePath }
})

vi.setConfig({ testTimeout: 60_000 })

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

/** The files that `file` gives for each number below `count`. */
const many = (count: number, file: (n: number) => Record<string, string>) =>
  Object.assign({}, ...Array.from({ length: count }, (_, n) => file(n))) as Record<string, string>

const component = (metadata: string) => `import { Component } from '@angular/core';
@Component({ ${metadata} })
export class A {}
`

/** Starts a dev server for a new project of `files`. */
async function start(
  files: Record<string, string>,
  options: PluginOptions = {},
  config: InlineConfig = {},
) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'many-file-changes-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  const write = (files: Record<string, string>) => {
    for (const [file, content] of Object.entries(files)) writeFileSync(join(root, file), content)
  }
  write(files)

  let handled = () => {}
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    optimizeDeps: { noDiscovery: true },
    ...config,
    server: {
      middlewareMode: true,
      ws: false,
      preTransformRequests: false,
      // The events come from `edit`.
      watch: { ignored: ['**'] },
      async hotUpdateEnvironments(server, hmr) {
        await Promise.all(Object.values(server.environments).map((environment) => hmr(environment)))
        handled()
      },
    },
    plugins: [
      {
        // Nothing to resolve packages from in the temp root.
        name: 'external-packages',
        resolveId: (source) =>
          source.startsWith('@angular/') ? { id: source, external: true } : null,
      },
      angular({ workspaceRoot: root, zoneless: true, ...options }),
    ],
  })
  cleanups.push(() => server.close())
  const http = createHttpServer(server.middlewares).listen(0, '127.0.0.1')
  await new Promise((done) => http.once('listening', done))
  cleanups.push(() => http.close())
  const { port } = http.address() as AddressInfo

  const { client, ssr } = server.environments
  return {
    root,
    server,
    write,
    /** Writes `files`, reports them like the watcher, all at once, and waits until Vite is done. */
    edit: async (files: Record<string, string>) => {
      write(files)
      let left = Object.keys(files).length
      const done = new Promise<void>((resolve) => {
        handled = () => --left === 0 && resolve()
      })
      for (const file of Object.keys(files)) {
        server.watcher.emit('change', normalizePath(join(root, file)))
      }
      await done
    },
    load: async (files: Record<string, string>, environment = client) => {
      for (const file of Object.keys(files)) await environment.transformRequest(`/${file}`)
    },
    update: async (id: string) => {
      const query = `c=${encodeURIComponent(id)}&t=${Date.now()}`
      return (await fetch(`http://127.0.0.1:${port}/@ng/component?${query}`)).text()
    },
    toPage: vi.spyOn(client.hot, 'send'),
    toRunner: vi.spyOn(ssr.hot, 'send'),
    ssr,
  }
}

const namesOf = ({ mock }: { mock: { calls: unknown[][] } }) =>
  mock.calls.map(([message]) => {
    const payload = message as HotPayload
    return 'event' in payload ? payload.event : payload.type
  })

/**
 * Counts how often each file in `root` is read with `readFile`, and how many are read at once. `hold`
 * has the next read of a file wait for `release`. The server of an earlier test may still read a file
 * of the same name in its own folder.
 */
function spyOnReads(root: string) {
  const reads = new Map<string, number>()
  const held = new Map<string, () => Promise<void>>()
  const most = { atOnce: 0 }
  let reading = 0
  const { readFile } = fsp
  const spy = vi.spyOn(fsp, 'readFile').mockImplementation((async (
    ...args: Parameters<typeof readFile>
  ) => {
    const path = args[0] as string
    if (normalizePath(dirname(path)) !== root) return readFile(...args)
    const file = basename(path)
    reads.set(file, (reads.get(file) ?? 0) + 1)
    most.atOnce = Math.max(most.atOnce, ++reading)
    const wait = held.get(file)
    held.delete(file)
    try {
      await wait?.()
      return await readFile(...args)
    } finally {
      reading--
    }
  }) as typeof readFile)
  syncBuiltinESMExports()
  cleanups.push(() => {
    spy.mockRestore()
    syncBuiltinESMExports()
  })
  const hold = (file: string) => {
    let release = () => {}
    const released = new Promise<void>((resolve) => (release = resolve))
    const isRead = new Promise<void>((resolve) => {
      held.set(file, () => {
        resolve()
        return released
      })
    })
    return { isRead, release }
  }
  return { reads, most, hold }
}

function useFakeTimers(): void {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] })
  cleanups.push(() => vi.useRealTimers())
}

describe('many files that change at once', () => {
  it('are each read twice, and only some at the same time', async () => {
    const files = many(100, (n) => ({ [`s${n}.ts`]: 'export const value = 1' }))
    const { edit, server } = await start(files)
    const { reads, most } = spyOnReads(server.config.root)
    useFakeTimers()
    await edit(files)
    const total = () => [...reads.values()].reduce((sum, count) => sum + count, 0)
    expect(total()).toBe(100)
    // The watcher may have dropped a second change of each.
    await vi.advanceTimersByTimeAsync(100)
    vi.useRealTimers()
    await vi.waitFor(() => expect(total()).toBeGreaterThanOrEqual(200), 10_000)
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(new Set(reads.values())).toEqual(new Set([2]))
    expect(most.atOnce).toBeLessThanOrEqual(10)
  })

  it('are not all looked at for each module that has been compiled', async () => {
    const readersOf = vi.fn((file: string) => new Set([file.replace('.html', '.ts')]))
    const changes = new FileChanges(readersOf, async () => {})
    const server = { watcher: new EventEmitter() } as unknown as ViteDevServer
    const modules = Array.from({ length: 100 }, (_, n) => `/${n}.ts`)
    const compilations = modules.map(() => changes.start())
    for (const n of modules.keys()) {
      await changes.add(`/${n}.html`, false, server)
      changes.addMissing(`/missing-${n}.html`)
    }
    readersOf.mockClear()
    for (const [n, compilation] of compilations.entries()) {
      // Two stylesheets can be built from the same one.
      const files = [`/${n}.html`, `/missing-${n}.css`, `/${n}.html`]
      changes.end(compilation, [modules[n]!], () => files, false, server)
    }
    expect(readersOf).toHaveBeenCalledTimes(100)
  })

  // Each time, it evaluates the whole app.
  it.each([
    ['templates', 'html', 'text-2', false],
    ['scripts', 'ts', component("template: ''").replace('{}', '{ value = 1 }'), true],
  ])(
    'let the module runner load the app a few times: %s',
    async (_, type, content, reloadsPage) => {
      const components = many(20, (n) => ({
        [`a${n}.ts`]: component(`templateUrl: './a${n}.html'`),
      }))
      const templates = many(20, (n) => ({ [`a${n}.html`]: 'text-1' }))
      const { edit, load, ssr, toPage, toRunner } = await start({ ...components, ...templates })
      await load(components)
      await load(components, ssr)
      // Vite tells it of each template, too, but it has no module of these to load the importers of.
      const reloads = () =>
        toRunner.mock.calls.filter(([message]) => {
          const { type, triggeredBy } = message as unknown as FullReloadPayload
          return type === 'full-reload' && !triggeredBy?.endsWith('.html')
        }).length
      useFakeTimers()
      toPage.mockClear()
      await edit(many(20, (n) => ({ [`a${n}.${type}`]: content })))
      expect(reloads()).toBe(5)
      expect(namesOf(toPage).includes('full-reload')).toBe(reloadsPage)

      // Once more, with all of them, and then the page if it may have what was rendered before that.
      toPage.mockClear()
      await vi.advanceTimersByTimeAsync(100)
      expect(reloads()).toBe(6)
      expect(namesOf(toPage)).toEqual(reloadsPage ? ['full-reload'] : [])

      // As ever for an edit after that.
      await edit({ 'a0.html': 'text-3' })
      expect(reloads()).toBe(7)
      await vi.advanceTimersByTimeAsync(100)
      expect(reloads()).toBe(7)
    },
  )

  it('have the components of a server evaluated once more, not for each file', async () => {
    const components = many(40, (n) => ({ [`a${n}.ts`]: component(`templateUrl: './a${n}.html'`) }))
    const templates = many(40, (n) => ({ [`a${n}.html`]: 'text-1' }))
    const { edit, load, ssr } = await start({ ...components, ...templates })
    await load(components, ssr)
    const invalidate = vi.spyOn(ssr.moduleGraph, 'invalidateModule')
    await edit(many(40, (n) => ({ [`a${n}.html`]: 'text-2' })))
    expect(invalidate.mock.calls.length).toBeLessThan(40 * 10)
    for (const file of Object.keys(components)) {
      const [mod] = ssr.moduleGraph.getModulesByFile(normalizePath(join(ssr.config.root, file)))!
      expect(mod!.transformResult).toBeNull()
    }
  })

  it('compile the stylesheets that use them a few times', async () => {
    const partials = (value: number) =>
      many(20, (n) => ({ [`_p${n}.scss`]: `$v${n}: ${value}px;` }))
    const names = [...Array(20).keys()]
    const style = `${names.map((n) => `@use "./p${n}";`).join('')}
b { margin: ${names.map((n) => `p${n}.$v${n}`).join(' + ')} }`
    const compiled = vi.fn()
    let wait: Promise<void> | undefined
    const plugin = {
      postcssPlugin: 'count',
      async Once() {
        compiled()
        await wait
      },
    }
    const { edit, load, server, update, toPage } = await start(
      {
        'a.ts': component("template: '<b></b>', styleUrl: './a.scss'"),
        'b.ts': component("template: '<b></b>', styles: '@use \"./a\";'"),
        'a.scss': style,
        ...partials(1),
      },
      { inlineStylesExtension: 'scss' },
      { css: { postcss: { plugins: [plugin] } } },
    )
    await load({ 'a.ts': '', 'b.ts': '' })
    compiled.mockClear()
    toPage.mockClear()
    // Until all of them are waiting for that.
    const { reads } = spyOnReads(server.config.root)
    wait = vi
      .waitFor(() => names.forEach((n) => expect(reads.has(`_p${n}.scss`)).toBe(true)), 10_000)
      .then(() => new Promise((resolve) => setTimeout(resolve, 100)))
    await edit(partials(2))
    // Not 20 times each.
    expect(compiled.mock.calls.length).toBeLessThan(2 * 10)
    const updates = namesOf(toPage)
    expect(new Set(updates)).toEqual(new Set(['angular:component-update']))
    expect(updates.length).toBeLessThan(2 * 10)
    expect(await update('a.ts@A')).toContain('margin: 40px')
    expect(await update('b.ts@A')).toContain('margin: 40px')
  })

  it('share a run that begins after them', async () => {
    const runs = new SharedRuns<number>()
    const ends: (() => void)[] = []
    const run = vi.fn(async () => {
      const n = run.mock.calls.length
      await new Promise<void>((resolve) => ends.push(resolve))
      return n
    })
    const results = Array.from({ length: 20 }, () => runs.run('a', run))
    expect(run).toHaveBeenCalledTimes(2)
    ends[0]!()
    expect(await results[0]).toBe(1)
    await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(3))
    for (const end of ends) end()
    expect(await Promise.all(results)).toEqual([1, 2, ...Array(18).fill(3)])
  })

  it('are not all compared for each update that fails', async () => {
    const components = many(30, (n) => ({ [`a${n}.ts`]: component(`templateUrl: './a${n}.html'`) }))
    const templates = many(30, (n) => ({ [`a${n}.html`]: 'text-1' }))
    const { edit, load, update, toPage } = await start({ ...components, ...templates })
    await load(components)
    await edit(many(30, (n) => ({ [`a${n}.html`]: '<b' })))
    toPage.mockClear()
    const stringify = vi.spyOn(JSON, 'stringify')
    cleanups.push(() => stringify.mockRestore())
    for (const file of Object.keys(components)) expect(await update(`${file}@A`)).toBe('')
    const places = stringify.mock.calls.filter(
      ([value]) => typeof value === 'object' && value && 'line' in value && 'column' in value,
    )
    expect(namesOf(toPage)).toEqual(Array(30).fill('error'))
    expect(places.length).toBeLessThan(30 * 3)
  })

  it.each([
    ['', 'b { top: 0 }'],
    [' that has an error', 'b { top: $no }'],
  ])('are not looked for in each stylesheet of JIT mode%s', async (_, style) => {
    const components = many(40, (n) => ({
      [`a${n}.ts`]: component(`template: '', styleUrl: './a${n}.scss'`),
    }))
    const styles = many(40, (n) => ({ [`a${n}.scss`]: style }))
    const scripts = many(40, (n) => ({ [`s${n}.css`]: 'b { top: 0 }' }))
    const { edit, load, server } = await start(
      { ...components, ...styles, ...scripts },
      { jit: true },
    )
    const { client } = server.environments
    await load(components)
    for (const file of Object.keys(components)) {
      const { code } = (await client.transformRequest(`/${file}`))!
      const [, url] = /from "([^"]*angular:jit[^"]*)"/.exec(code)!
      // As Vite's middleware does.
      const id = url!.replace('/@id/__x00__', '\0').replace('?import&', '?')
      await client.transformRequest(id).catch(() => {})
    }
    spies.normalizePath.mockClear()
    await edit(scripts)
    expect(spies.normalizePath.mock.calls.length).toBeLessThan(40 * 40)
  })
})

// The watcher drops the event of the second time. Files are read later when many others are, too.
describe('a file that is saved twice in a moment while many others change', () => {
  it.each([
    ['another text', 'text-2'],
    ['the text it had', 'text'],
  ])('gives %s to what was compiled before it was read', async (_, last) => {
    const script = (text: string) => ({ 'text.ts': `export const TEXT = '${text}'` })
    const { edit, root, server, write } = await start({
      'a.ts': `import { TEXT } from './text'\n${component('template: TEXT')}`,
      ...script('text'),
    })
    const { client } = server.environments
    const code = async () => (await client.transformRequest('/a.ts'))!.code
    expect(await code()).toContain('"text"')
    const { isRead, release } = spyOnReads(normalizePath(root)).hold('text.ts')
    const edited = edit(script('first'))
    await isRead
    expect(await code()).toContain('"first"')
    write(script(last))
    release()
    await edited
    await vi.waitFor(async () => expect(await code()).toContain(`"${last}"`), 10_000)
  })

  it('is told to a new component that ends while others are read again', async () => {
    const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'many-file-changes-')))
    cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const [template, script] = ['a.html', 's.ts'].map((file) => normalizePath(join(root, file)))
    const readers: string[] = []
    const changes = new FileChanges(
      (file) => new Set(file === template ? readers : []),
      async () => {},
    )
    const server = { watcher: new EventEmitter() } as unknown as ViteDevServer
    const reported = vi.fn()
    server.watcher.on('change', reported)
    const { reads, hold } = spyOnReads(normalizePath(root))
    useFakeTimers()

    writeFileSync(template!, 'first')
    writeFileSync(script!, 'text')
    const told = [
      await changes.add(template!, false, server),
      await changes.add(script!, true, server),
    ]
    for (const { setTold } of told) setTold()
    const compilation = changes.start()
    writeFileSync(template!, 'second')
    const { release } = hold('s.ts')
    await vi.advanceTimersByTimeAsync(60)
    expect(reads.get('s.ts')).toBe(2)
    readers.push('/a.ts')
    changes.end(compilation, ['/a.ts'], () => [template!], false, server)
    release()
    // Until that is done. It is what decides here, before any other timer.
    await sleep(50)
    await vi.waitFor(() => expect(reported).toHaveBeenCalledWith(template), 10_000)
  })

  it('gives the last text to a script that was loaded for the first time before it was read', async () => {
    const script = (text: string) => ({ 'text.ts': `export const TEXT = '${text}'` })
    const { edit, root, server, write } = await start(script('text'))
    const code = async () => (await server.environments.client.transformRequest('/text.ts'))!.code
    const { isRead, release } = spyOnReads(normalizePath(root)).hold('text.ts')
    const edited = edit(script('first'))
    await isRead
    expect(await code()).toContain('"first"')
    write(script('text'))
    release()
    await edited
    await vi.waitFor(async () => expect(await code()).toContain('"text"'), 10_000)
  })

  it('gives the last text of a template that is created', async () => {
    const { root, server, write } = await start({ 'a.ts': component("templateUrl: './a.html'") })
    const { client } = server.environments
    const code = async () => (await client.transformRequest('/a.ts'))!.code
    await expect(code()).rejects.toThrow('a.html')
    const { isRead, release } = spyOnReads(normalizePath(root)).hold('a.html')
    write({ 'a.html': 'first' })
    server.watcher.emit('add', normalizePath(join(root, 'a.html')))
    await isRead
    expect(await code()).toContain('"first"')
    write({ 'a.html': 'last' })
    release()
    await vi.waitFor(async () => expect(await code()).toContain('"last"'), 10_000)
  })

  // Another plugin may write the file for each report of it.
  it('is not reported when it had the last text already when it was read', async () => {
    const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'many-file-changes-')))
    cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const file = normalizePath(join(root, 'a.ts'))
    writeFileSync(file, 'text')
    const changes = new FileChanges(
      () => new Set(),
      async () => {},
    )
    const server = { watcher: new EventEmitter() } as unknown as ViteDevServer
    const reported = vi.fn()
    server.watcher.on('change', reported)
    spyOnReads(normalizePath(root))
    useFakeTimers()

    const added = changes.add(file, true, server)
    const date = new Date(2020, 0, 1)
    utimesSync(file, date, date)
    const { isRewritten, setTold } = await added
    expect(isRewritten).toBe(true)
    setTold()
    await vi.advanceTimersByTimeAsync(60)
    // It is compared once it is read again.
    const { results } = vi.mocked(fsp.readFile).mock
    expect(results.length).toBeGreaterThan(1)
    await Promise.allSettled(results.map(({ value }) => value))
    await new Promise((resolve) => setImmediate(resolve))
    expect(reported).not.toHaveBeenCalled()
  })

  // Another plugin may also write another text for each report, which would never end.
  it('is reported later each time if every report leads to another change', async () => {
    const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'many-file-changes-')))
    cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const file = normalizePath(join(root, 'a.ts'))
    const changes = new FileChanges(
      () => new Set(),
      async () => {},
    )
    const server = { watcher: new EventEmitter() } as unknown as ViteDevServer
    const reports: number[] = []
    const change = async () => {
      const { setTold } = await changes.add(file, true, server)
      setTold()
      // The watcher does not report this.
      if (reports.length < 6) writeFileSync(file, `text-${reports.length}`)
    }
    server.watcher.on('change', () => {
      reports.push(performance.now())
      void change()
    })
    writeFileSync(file, 'text')
    await change()
    // The last one as well.
    await vi.waitFor(() => expect(reports).toHaveLength(6), 30_000)
    expect(reports[5]! - reports[4]!).toBeGreaterThan(400)
  })
})
