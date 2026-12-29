/**
 * The names of files on a disk that ignores case. That of Linux does not: there, the plugin is told
 * that it does, and links stand in for the names that such a disk would find.
 */
import { EventEmitter } from 'node:events'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

import {
  build,
  createServer,
  type HotPayload,
  type InlineConfig,
  normalizePath,
  type Plugin,
  type Rolldown,
} from 'vite'
import { beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'
import { FileNames } from '../vite-plugin/utils/file-names.js'

vi.setConfig({ testTimeout: 60_000 })

const links = vi.hoisted(() => new Set<string>())

vi.mock('node:fs', async (importOriginal) => {
  const original = await importOriginal<typeof import('node:fs')>()
  const readdirSync = (directory: string) =>
    original.readdirSync(directory).filter((name) => !links.has(join(directory, name)))
  return { ...original, readdirSync: vi.fn(readdirSync) }
})

vi.mock('../vite-plugin/utils/case-sensitive.js', async (importOriginal) => {
  const original = await importOriginal<typeof import('../vite-plugin/utils/case-sensitive.js')>()
  const pathKey = (path: string) => original.foldCase(path.replaceAll('\\', '/'))
  return { ...original, isFileSystemCaseSensitive: () => false, pathKey }
})

beforeEach(() => void vi.mocked(readdirSync).mockClear())

const isCaseIgnored = existsSync(swapCase(tmpdir()))

/** Writes `files` into a new directory. The function has the path of a file there. */
function createFiles(files: Record<string, string>) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'file-names-')))
  onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), text)
  }
  return (file = '') => join(root, file)
}

/** Lets `name` lead to `file`, as on a disk that ignores case. */
function standIn(name: string, file: string) {
  if (existsSync(name)) return
  symlinkSync(file, name)
  links.add(name)
}

describe('FileNames', () => {
  const ignoresCase = () => new FileNames(() => true)

  it('has the name on the disk for a watcher', () => {
    const path = createFiles({ 'src/views/app.html': '', 'src/_vars.scss': '', 'Lib/B.css': '' })
    const names = ignoresCase()
    for (const [name, onDisk] of [
      ['src/views/App.html', 'src/views/app.html'],
      ['src/Views/app.html', 'src/views/app.html'],
      ['SRC/_Vars.scss', 'src/_vars.scss'],
      ['lib/b.css', 'Lib/B.css'],
      ['src/views/app.html', 'src/views/app.html'],
      // Nothing to correct.
      ['src/Missing.html', 'src/Missing.html'],
      ['src/New/a.html', 'src/New/a.html'],
      ['Src/New/a.html', 'src/New/a.html'],
    ]) {
      expect(names.add(path(name))).toBe(path(onDisk))
    }
  })

  it('takes the two forms of an accent for one on macOS only', () => {
    const path = createFiles({ 'src/cafe\u0301.html': '' })
    const inCode = path('src/caf\u00e9.html')
    const { platform } = process
    onTestFinished(() => void Object.defineProperty(process, 'platform', { value: platform }))
    Object.defineProperty(process, 'platform', { value: 'darwin' })
    expect(ignoresCase().add(inCode)).toBe(path('src/cafe\u0301.html'))
    // Windows has both files, as Linux does.
    Object.defineProperty(process, 'platform', { value: 'win32' })
    expect(ignoresCase().add(inCode)).toBe(inCode)
  })

  it('has it for a script, too, without telling of its other names', () => {
    const path = createFiles({ 'src/app.ts': '' })
    const names = ignoresCase()
    expect(names.onDisk(path('src/App.ts'))).toBe(path('src/app.ts'))
    expect(names.add(path('src/App.ts'))).toBe(path('src/App.ts'))
    expect(names.ofScript(path('src/App.ts'))).toBe(path('src/App.ts'))
    expect(names.othersOf(path('src/app.ts'))).toEqual([])
  })

  it('reads a directory once until files are created or deleted', () => {
    const path = createFiles({ 'src/a.html': '', 'src/b.html': '' })
    const names = ignoresCase()
    expect(names.add(path('src/A.html'))).toBe(path('src/a.html'))
    const { length } = vi.mocked(readdirSync).mock.calls
    expect(names.add(path('src/B.html'))).toBe(path('src/b.html'))
    expect(names.add(path('src/New.html'))).toBe(path('src/New.html'))
    expect(readdirSync).toHaveBeenCalledTimes(length)
    expect(new Set(vi.mocked(readdirSync).mock.calls.flat()).size).toBe(length)

    writeFileSync(path('src/new.html'), '')
    names.forgetDirectories()
    expect(names.add(path('src/New.html'))).toBe(path('src/new.html'))
  })

  // As if TypeScript is on another disk than the project.
  it.skipIf(isCaseIgnored)('keeps two files that a disk tells apart', () => {
    const path = createFiles({ 'Src/a.html': '', 'src/a.html': '', 'src/A.html': '' })
    const names = ignoresCase()
    for (const file of ['Src/a.html', 'src/a.html', 'src/A.html']) {
      expect(names.add(path(file))).toBe(path(file))
    }
  })

  it('does nothing on a disk that does not ignore case', () => {
    const path = createFiles({ 'src/app.html': '' })
    const isIgnored = vi.fn(() => false)
    const names = new FileNames(isIgnored)
    expect(isIgnored).not.toHaveBeenCalled()
    const watcher = new EventEmitter()
    names.follow(watcher, path())
    expect(watcher.eventNames()).toEqual([])
    for (const name of ['src/App.html', 'src/app.html']) {
      expect(names.add(path(name))).toBe(path(name))
      expect(names.onDisk(path(name))).toBe(path(name))
      expect(names.othersOf(path(name))).toEqual([])
    }
    expect(isIgnored).toHaveBeenCalledTimes(1)
    expect(readdirSync).not.toHaveBeenCalled()
  })

  it('keeps the name of a link', () => {
    const path = createFiles({ 'shared/real.txt': '', 'src/a.txt': '' })
    // Windows lets only some users make a link to a file.
    symlinkSync(path('shared'), path('src/linked'), 'junction')
    expect(ignoresCase().add(path('src/Linked/Real.txt'))).toBe(path('src/linked/real.txt'))
  })

  it("has the root's name as the watcher has it", () => {
    const path = createFiles({ 'work/app/views/a.html': '', 'work/lib/b.html': '' })
    standIn(path('Work'), path('work'))
    standIn(path('work/App'), path('work/app'))
    const root = path('Work/App')
    const inRoot = [path('Work/App/Views/a.html'), path('work/app/Views/a.html')]
    const inWork = [path('Work/Lib/b.html'), path('work/Lib/b.html')]

    const names = ignoresCase()
    names.follow(new EventEmitter(), root)
    for (const file of inRoot) expect(names.add(file)).toBe(path('Work/App/views/a.html'))
    // Vite gives it a file next to the root by the name of the root, or by that of a linked package.
    expect(inWork.map((file) => names.add(file))).toEqual([
      path('Work/lib/b.html'),
      path('work/lib/b.html'),
    ])
    // That of macOS only tells of names on the disk.
    names.follow(Object.assign(new EventEmitter(), { options: { useFsEvents: true } }), root)
    for (const file of inRoot) expect(names.add(file)).toBe(path('work/app/views/a.html'))
    for (const file of inWork) expect(names.add(file)).toBe(path('work/lib/b.html'))
  })

  it('has a watcher tell of a file by all of its names in the code', () => {
    const path = createFiles({ 'app.html': '', 'other.html': '', 'main.ts': '' })
    const names = ignoresCase()
    const watcher = new EventEmitter()
    const told: string[] = []
    for (const event of ['change', 'add', 'unlink']) {
      watcher.on(event, (file: string) => told.push(`${event} ${normalizePath(file)}`))
    }
    names.follow(watcher, path())
    // Vitest without projects has the same one again.
    names.follow(watcher, path())
    for (const name of ['App.html', 'APP.html', 'other.html', 'Main.ts']) names.add(path(name))

    const events = (event: string, ...files: string[]) =>
      files.map((file) => `${event} ${normalizePath(path(file))}`)
    for (const event of ['change', 'add', 'unlink']) {
      told.length = 0
      watcher.emit(event, path('app.html'))
      expect(told).toEqual(events(event, 'app.html', 'App.html', 'APP.html'))
    }
    told.length = 0
    // Vite has two modules for a script that is imported by two names.
    for (const file of ['other.html', 'main.ts']) watcher.emit('change', path(file))
    // As Windows tells of a name that was added, too.
    watcher.emit('change', path('App.html'))
    expect(told).toEqual([
      ...events('change', 'other.html', 'main.ts'),
      ...events('change', 'App.html', 'APP.html'),
    ])
  })
})

// In Vitest, the plugin of each project follows the one watcher. If they answered each other, there
// would be 669,025 events here.
it('has a watcher tell of each name once, however many follow it', () => {
  const path = createFiles({ 'app.html': '' })
  const watcher = new EventEmitter()
  const told: string[] = []
  watcher.on('change', (file: string) => told.push(normalizePath(file)))
  for (let i = 0; i < 8; i++) {
    const names = new FileNames(() => true)
    names.follow(watcher, path())
    for (const name of ['app.html', i < 4 ? 'App.html' : 'APP.html']) names.add(path(name))
  }
  watcher.emit('change', path('app.html'))
  const all = ['app.html', 'App.html', 'APP.html'].map((name) => normalizePath(path(name)))
  expect(told).toEqual(all)
  expect(watcher.listenerCount('change')).toBe(2)
})

const component = (name: string, metadata: string) => `import { Component } from '@angular/core'
@Component({ selector: 'app-${name}', ${metadata} })
export class A {}
console.log(A)
`

const UPDATE = 'angular:component-update'

/** A project whose files are named in another case in the code. */
function createProject() {
  const path = createFiles(APP.files)
  for (const [name, file] of Object.entries(APP.names)) standIn(path(name), path(file))
  return path
}

const APP = {
  files: {
    'tsconfig.json': '{ "extends": "./tsconfig.Base.json" }',
    'tsconfig.base.json': '{}',
    'template.ts': component('template', "templateUrl: './App.html'"),
    'other.ts': component('other', "templateUrl: './app.html'"),
    'late.ts': component('late', "templateUrl: './Late.html'"),
    'alone.ts': component('alone', "templateUrl: './Alone.html'"),
    'style.ts': component('style', "template: '', styleUrl: './App.scss'"),
    'partial.ts': component('partial', "template: '', styleUrl: './use.scss'"),
    'app.html': 'text-1',
    'alone.html': 'text-1',
    'app.scss': '.a { left: 1px }',
    'use.scss': "@use './Partial';",
    '_partial.scss': '.a { left: 1px }',
  },
  names: {
    'App.html': 'app.html',
    'Alone.html': 'alone.html',
    'App.scss': 'app.scss',
    '_Partial.scss': '_partial.scss',
    'tsconfig.Base.json': 'tsconfig.base.json',
  },
}

const config = (root: string, plugins: Plugin[]): InlineConfig => ({
  root,
  configFile: false,
  logLevel: 'silent',
  // The links are no links on the disk that they stand for.
  resolve: { preserveSymlinks: true },
  plugins: [
    {
      name: 'external-packages',
      enforce: 'pre',
      resolveId: (id) => (/^(@angular\/|tslib$)/.test(id) ? { id, external: true } : null),
    },
    ...plugins,
  ],
})

describe('the dev server', () => {
  /** Starts a server for `root`, by default the project. The events of its watcher come from the tests. */
  async function start(
    options: PluginOptions = {},
    path = createProject(),
    root = path(),
    isMacOS = false,
  ) {
    const plugins = angular({ workspaceRoot: root, zoneless: true, ...options })
    const system: Plugin = {
      name: 'system',
      configureServer({ watcher }) {
        if (isMacOS) watcher.options = { ...watcher.options, useFsEvents: true }
      },
    }
    const server = await createServer({
      ...config(root, [system, ...plugins]),
      optimizeDeps: { noDiscovery: true },
      server: {
        middlewareMode: true,
        ws: false,
        preTransformRequests: false,
        watch: { ignored: ['**'] },
      },
    })
    onTestFinished(() => server.close())
    const { client } = server.environments
    const send = vi.spyOn(client.hot, 'send')
    const load = async (url: string) => (await client.transformRequest(url))!.code
    return {
      server,
      path,
      edit: (file: string, text: string) => {
        send.mockClear()
        writeFileSync(path(file), text)
        server.watcher.emit('change', path(file))
      },
      /** What the page was told: which components to update, or to load again. */
      told: () =>
        send.mock.calls.flatMap(([message]) => {
          const payload = message as unknown as HotPayload
          if (payload.type === 'full-reload') return payload.type
          const isUpdate = payload.type === 'custom' && payload.event === UPDATE
          return isUpdate ? decodeURIComponent(payload.data.id) : []
        }),
      load,
      /** The module of the template or style that the component at `url` imports in JIT mode. */
      loadResource: async (url: string) => {
        const [, id] = /from "([^"]*(?:&raw|angular:jit)[^"]*)"/.exec(await load(url))!
        // As Vite's middleware does.
        return load(id!.replace('/@id/__x00__', '\0').replace('?import&', '?'))
      },
    }
  }

  it('updates the components of a file, whatever they call it', async () => {
    const { edit, load, told } = await start()
    const urls = ['/template.ts', '/other.ts', '/alone.ts', '/style.ts', '/partial.ts']
    for (const url of urls) expect(await load(url)).toMatch(/text-1|left: 1px/)
    for (const [file, text, expected, ids] of [
      ['app.html', 'text-2', 'text-2', ['other.ts@A', 'template.ts@A']],
      ['alone.html', 'text-3', 'text-3', ['alone.ts@A']],
      ['app.scss', '.a { left: 2px }', 'left: 2px', ['style.ts@A']],
      ['_partial.scss', '.a { left: 3px }', 'left: 3px', ['partial.ts@A']],
      ['app.html', 'text-4', 'text-4', ['other.ts@A', 'template.ts@A']],
    ] as const) {
      edit(file, text)
      await vi.waitFor(() => expect(told().sort()).toEqual(ids), 10_000)
      for (const id of ids) expect(await load(`/${id.replace('@A', '')}`)).toContain(expected)
    }
  })

  it('updates the components of a file if the root is in another case, too', async () => {
    const path = createProject()
    const root = join(dirname(path()), swapCase(basename(path())))
    standIn(root, path())
    onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const { edit, load, told } = await start({}, path, root)
    for (const [file, text, ids] of [
      ['app.html', 'text-2', ['other.ts@A', 'template.ts@A']],
      ['app.scss', '.a { left: 2px }', ['style.ts@A']],
    ] as const) {
      for (const id of ids) await load(`/${id.replace('@A', '')}`)
      // The event has the name on the disk, as for a file next to the root.
      edit(file, text)
      await vi.waitFor(() => expect(told().sort()).toEqual(ids), 10_000)
    }
  })

  // On macOS, the watcher tells of the old name as if the file was edited.
  it('watches a file by its new name if only the case of that changed', async () => {
    const { edit, server, load, path, told } = await start()
    const watched = vi.spyOn(server.watcher, 'add')
    expect(await load('/style.ts')).toContain('left: 1px')
    expect(watched).toHaveBeenCalledWith(path('app.scss'))
    if (links.delete(path('App.scss'))) rmSync(path('App.scss'))
    renameSync(path('app.scss'), path('App.scss'))
    standIn(path('app.scss'), path('App.scss'))
    edit('app.scss', '.a { left: 2px }')
    await vi.waitFor(() => expect(told()).toEqual(['style.ts@A']), 10_000)
    watched.mockClear()
    await load('/style.ts')
    expect(watched).toHaveBeenCalledWith(path('App.scss'))
  })

  // The watcher of macOS tells of no other name, not even of that of the root.
  it('follows a script by its name on the disk on macOS', async () => {
    const path = createProject()
    const root = join(dirname(path()), swapCase(basename(path())))
    standIn(root, path())
    onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
    const imports = "import { WORD } from './word'\n"
    writeFileSync(path('word.ts'), "export const WORD = 'text-1'")
    writeFileSync(path('constant.ts'), imports + component('constant', 'template: `${WORD}`'))
    const { load, server } = await start({ emitClassMetadata: false }, path, root, true)
    const added = vi.spyOn(server.watcher, 'add')
    expect(await load('/constant.ts')).toContain('text-1')
    const files = added.mock.calls.flat(2).map((file) => normalizePath(String(file)))
    expect(files).toContain(normalizePath(path('word.ts')))
  })

  it('starts again for a tsconfig', async () => {
    const { server, path } = await start()
    const restart = vi.spyOn(server, 'restart').mockResolvedValue()
    writeFileSync(path('tsconfig.base.json'), '{ "compilerOptions": { "target": "ES2020" } }')
    server.watcher.emit('change', path('tsconfig.base.json'))
    expect(restart).toHaveBeenCalledTimes(1)
  })

  it('watches a tsconfig outside of the root by its name on the disk', async () => {
    const outside = createFiles({ 'tsconfig.base.json': '{}' })
    standIn(outside('tsconfig.Base.json'), outside('tsconfig.base.json'))
    const { server } = await start({ tsconfig: outside('tsconfig.Base.json') })
    const add = vi.spyOn(server.watcher, 'add')
    // It looks which files to watch from now on.
    server.watcher.emit('change', outside('tsconfig.base.json'))
    expect(add.mock.calls).toEqual([[outside('tsconfig.base.json')]])
  })

  it('loads the page again in JIT mode', async () => {
    const { edit, loadResource, told } = await start({ jit: true })
    for (const [url, file, text, expected] of [
      ['/template.ts', 'app.html', 'text-2', 'text-2'],
      ['/style.ts', 'app.scss', '.a { left: 2px }', 'left: 2px'],
      ['/partial.ts', '_partial.scss', '.a { left: 3px }', 'left: 3px'],
    ] as const) {
      expect(await loadResource(url)).toMatch(/text-1|left: 1px/)
      edit(file, text)
      await vi.waitFor(() => expect(told()).toContain('full-reload'), 10_000)
      expect(await loadResource(url)).toContain(expected)
    }
  })

  // The server of a project in Vitest does not watch. The one of Vitest itself does.
  it('hears from the watcher of Vitest', async () => {
    const { server, load, path } = await start()
    const plugin = server.config.plugins.find(({ name }) => name === '@oxc-angular/vite')!
    const watcher = Object.assign(new EventEmitter(), { add: vi.fn() })
    const told: string[] = []
    watcher.on('change', (file) => told.push(file))
    const vitest = { vite: { watcher, config: { root: path() } } }
    await (plugin as any).configureVitest({ vitest })
    expect(await load('/template.ts')).toContain('text-1')
    expect(watcher.add).toHaveBeenCalledWith(path('app.html'))
    watcher.emit('change', path('app.html'))
    // Vitest runs the tests of a module with this name.
    expect(told.map((file) => normalizePath(file))).toContain(normalizePath(path('App.html')))

    await expect(load('/late.ts')).rejects.toThrow('Late.html')
    writeFileSync(path('late.html'), 'text-1')
    standIn(path('Late.html'), path('late.html'))
    watcher.emit('add', path('late.html'))
    expect(await load('/late.ts')).toContain('text-1')
    expect(watcher.add).toHaveBeenLastCalledWith(path('late.html'))
  })
})

describe('a build', () => {
  /** Builds the project once. Returns what the plugin has Rolldown watch. */
  async function watchedFiles(
    path: (file?: string) => string,
    options: PluginOptions,
    isWatched: boolean,
    names = ['template', 'style', 'partial'],
  ) {
    const files: string[] = []
    const plugins = angular({ workspaceRoot: path(), zoneless: true, ...options })
    for (const plugin of plugins) {
      const spyOn = (handler: Function) =>
        function (this: Rolldown.PluginContext, ...args: unknown[]) {
          const addWatchFile = this.addWatchFile.bind(this)
          this.addWatchFile = (file) => {
            files.push(normalizePath(file))
            addWatchFile(file)
          }
          return handler.apply(this, args)
        }
      if (typeof plugin.buildStart === 'function') plugin.buildStart = spyOn(plugin.buildStart)
      const hooks = [plugin.load, plugin.transform] as { handler: Function }[]
      for (const hook of hooks) if (hook?.handler) hook.handler = spyOn(hook.handler)
    }
    const input = names.map((name) => path(`${name}.ts`))
    const result = await build({
      ...config(path(), plugins),
      build: { write: false, watch: isWatched ? {} : null, rolldownOptions: { input } },
    })
    if (isWatched) {
      const watcher = result as Rolldown.RolldownWatcher
      onTestFinished(() => watcher.close())
      await new Promise<void>((resolve) => {
        watcher.on('event', ({ code }) => {
          if (code === 'END') resolve()
        })
      })
    }
    return files
  }

  it.each([
    ['AOT', {}],
    ['JIT', { jit: true }],
    // That is for the names in the output.
    ['with `caseSensitiveFileNames`', { caseSensitiveFileNames: true }],
  ])('has Rolldown watch the names on the disk: %s', async (_, options) => {
    const path = createProject()
    const files = await watchedFiles(path, options, true)
    expect(files).toEqual(
      expect.arrayContaining(
        ['app.html', 'app.scss', '_partial.scss', 'tsconfig.base.json'].map((file) =>
          normalizePath(path(file)),
        ),
      ),
    )
  })

  it.each([
    ['AOT', false],
    ['JIT', true],
  ])('has Rolldown watch the names on the disk after an error: %s', async (_, jit) => {
    const path = createProject()
    writeFileSync(path('app.scss'), '.a { left: $none }')
    expect(await watchedFiles(path, { jit }, true, ['style'])).toContain(
      normalizePath(path('app.scss')),
    )
    // It tells of a new file in a directory.
    mkdirSync(path('views'))
    standIn(path('Views'), path('views'))
    writeFileSync(path('late.ts'), component('late', "templateUrl: './Views/late.html'"))
    expect(await watchedFiles(path, { jit }, true, ['late'])).toContain(
      normalizePath(path('views')),
    )
  })

  it('does not look for names if nothing watches', async () => {
    const path = createProject()
    await watchedFiles(path, {}, false)
    expect(readdirSync).not.toHaveBeenCalledWith(expect.stringContaining(normalizePath(path())))
  })
})
