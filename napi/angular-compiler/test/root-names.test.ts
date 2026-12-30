/**
 * Vite's root and the working directory do not have to be spelled like their real path: on Windows
 * and macOS, `cd myapp` also leads to `MyApp`, and any directory can be a link.
 */
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import {
  build,
  createServer,
  normalizePath,
  resolveConfig,
  type HmrContext,
  type HotPayload,
  type InlineConfig,
  type Rolldown,
} from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'
import { RootNames } from '../vite-plugin/utils/root-names.js'

vi.setConfig({ testTimeout: 60_000 })

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

/** Writes `files` to a new directory, and returns its real path. */
function project(files: Record<string, string>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'root-names-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return root
}

const UPDATE = 'angular:component-update'

const tempDir = realpathSync.native(tmpdir())
const ignoresCase = existsSync(swapCase(tempDir))

/** The modules of `store.ts` in dev and in a build, and whether `main.ts` has one class of them. */
async function modulesOf(config: InlineConfig, options: PluginOptions) {
  const common: InlineConfig = {
    configFile: false,
    logLevel: 'silent',
    resolve: { tsconfigPaths: true },
    ...config,
  }
  const isStore = (id: string) => id.endsWith('store.ts')
  const server = await createServer({
    ...common,
    plugins: [angular(options)],
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, ws: false, watch: null },
  })
  cleanups.push(() => server.close())
  const { isSame } = await server.ssrLoadModule('/main.ts')
  const { output } = (await build({
    ...common,
    plugins: [angular(options)],
    build: { write: false, ssr: 'main.ts' },
  })) as Rolldown.RolldownOutput
  return {
    isSame,
    inDev: [...server.environments.ssr.moduleGraph.idToModuleMap.keys()].filter(isStore),
    inBuild: Object.keys(output[0].modules).filter(isStore),
  }
}
const one = { isSame: true, inDev: [expect.any(String)], inBuild: [expect.any(String)] }

describe('a file that an alias and a relative import lead to', () => {
  const files = {
    'tsconfig.json': JSON.stringify({ compilerOptions: { paths: { '@lib/*': ['./lib/*'] } } }),
    'main.ts': `import { Store as byAlias } from '@lib/store';
import { Store } from './lib/store';
export const isSame = byAlias === Store;
`,
    'lib/store.ts': 'export class Store {}',
  }

  function changeDirectory(path: string): void {
    const cwd = process.cwd()
    process.chdir(path)
    cleanups.push(() => process.chdir(cwd))
  }

  describe.each([
    ['as on the disk', (path: string) => path, true],
    ['in another case', swapCase, ignoresCase],
  ])('with a path that is written %s', (_, write, isPath) => {
    it.runIf(isPath).each([
      ['the working directory', undefined],
      ['the real path', (root: string) => root],
    ])('is one module if the root is %s', async (_, rootOf) => {
      const root = project(files)
      changeDirectory(write(root))
      const options = { tsconfig: './tsconfig.json' }
      expect(await modulesOf({ root: rootOf?.(root) }, options)).toEqual(one)
    })

    it.runIf(isPath)('is one module with an absolute path of the tsconfig', async () => {
      const root = project(files)
      const options = { tsconfig: join(write(root), 'tsconfig.json') }
      expect(await modulesOf({ root }, options)).toEqual(one)
    })
  })
})

describe('a file that a replacement and another file import', () => {
  const files = {
    'main.ts': `import { Store } from './lib/store';
import { Store as inReplacement } from './env';
export const isSame = inReplacement === Store;
`,
    'env.ts': 'export const Store = undefined;',
    'env.prod.ts': "export { Store } from './lib/store';",
    'lib/store.ts': 'export class Store {}',
  }
  const same = (path: string) => path

  describe.each([{ preserveSymlinks: false }, { preserveSymlinks: true }])('with %j', (resolve) => {
    describe.each([
      ['with the names on the disk', same, same, true],
      ['with the root in another case', swapCase, same, ignoresCase],
      ['with the `workspaceRoot` in another case', same, swapCase, ignoresCase],
      ['with both in another case', swapCase, swapCase, ignoresCase],
    ])('%s', (_, rootOf, workspaceRootOf, isPath) => {
      it.runIf(isPath)('is one module', async () => {
        const path = project(files)
        const options = {
          workspaceRoot: workspaceRootOf(path),
          fileReplacements: [{ replace: 'env.ts', with: 'env.prod.ts' }],
        }
        expect(await modulesOf({ root: rootOf(path), resolve }, options)).toEqual(one)
      })
    })
  })

  // The link leads to the real path, in whatever case the root is typed.
  describe.each([
    ['with the names on the disk', same, true],
    ['with the root in another case', swapCase, ignoresCase],
  ])('in a linked package, %s', (_, rootOf, isPath) => {
    it.runIf(isPath)('is one module', async () => {
      const path = project({
        'app/main.ts': files['main.ts'].replace('./lib/', '@org/lib/'),
        'app/env.ts': files['env.ts'],
        'lib/package.json': '{ "name": "@org/lib", "type": "module" }',
        'lib/env.prod.ts': "export { Store } from './store';",
        'lib/store.ts': files['lib/store.ts'],
      })
      mkdirSync(join(path, 'app/node_modules/@org'), { recursive: true })
      symlinkSync(join(path, 'lib'), join(path, 'app/node_modules/@org/lib'), 'junction')
      const root = rootOf(join(path, 'app'))
      const options = {
        workspaceRoot: root,
        fileReplacements: [{ replace: 'env.ts', with: '../lib/env.prod.ts' }],
      }
      expect(await modulesOf({ root }, options)).toEqual(one)
    })
  })
})

describe('the tsconfig that Vite gets', () => {
  /** That for the option `tsconfig`, if there is a tsconfig in `App` and in none of the links to it. */
  async function setUp() {
    const path = project({ 'App/tsconfig.json': '{}' })
    const link = (name: string) => {
      symlinkSync(join(path, 'App'), join(path, name), 'junction')
      return normalizePath(join(path, name))
    }
    const tsconfigOf = async (root: string, tsconfig: string, config: InlineConfig = {}) => {
      const plugins = [angular({ tsconfig })]
      const inline = { root, configFile: false as const, plugins, ...config }
      return (await resolveConfig(inline, 'serve')).tsconfig
    }
    return { real: normalizePath(join(path, 'App')), link, tsconfigOf }
  }

  // The link gives the directory two names, as each one has on a disk that ignores the case.
  it.skipIf(ignoresCase)('has the name of the root if they differ by case only', async () => {
    const { real, link, tsconfigOf } = await setUp()
    const other = link('app')
    expect(await tsconfigOf(real, `${other}/tsconfig.json`)).toBe(`${real}/tsconfig.json`)
    const resolve = { preserveSymlinks: true }
    expect(await tsconfigOf(other, `${real}/tsconfig.json`, { resolve })).toBe(
      `${other}/tsconfig.json`,
    )
    const cwd = vi.spyOn(process, 'cwd').mockReturnValue(other)
    cleanups.push(() => cwd.mockRestore())
    expect(await tsconfigOf(real, './tsconfig.json')).toBe(`${real}/tsconfig.json`)
  })

  it('keeps its name behind a link, and if there is none', async () => {
    const { real, link, tsconfigOf } = await setUp()
    const other = link('link')
    for (const tsconfig of [`${other}/tsconfig.json`, `${real}/none.json`]) {
      expect(await tsconfigOf(real, tsconfig)).toBe(tsconfig)
    }
    const resolve = { preserveSymlinks: true }
    const tsconfig = `${real}/tsconfig.json`
    expect(await tsconfigOf(other, tsconfig, { resolve })).toBe(tsconfig)
  })
})

describe('RootNames', () => {
  /** With `root` for the directory `real`, where only the names that differ have another real path. */
  const namesOf = (root: string, real: string) => {
    const depth = (path: string) => path.split('/').filter(Boolean).length
    const parts = real.split('/')
    const first = real.startsWith('/') ? 1 : 0
    return RootNames.of(root, (path) => parts.slice(0, depth(path) + first).join('/') || '/')
  }

  it('are none if the root is a real path', () => {
    expect(namesOf('/home/App', '/home/App')).toBeUndefined()
    expect(namesOf('/', '/')).toBeUndefined()
    expect(namesOf('C:/', 'C:')).toBeUndefined()
  })

  it('are those of all files below a directory that is in another case', () => {
    const names = namesOf('c:/Work/mono/apps/app', 'C:/Work/Mono/apps/App')!
    for (const [real, name] of [
      ['C:/Work/Mono/apps/App/a.ts', 'c:/Work/mono/apps/app/a.ts'],
      ['C:/Work/Mono/apps/App2/a.ts', 'c:/Work/mono/apps/App2/a.ts'],
      ['C:/Work/Mono/libs/b.ts', 'c:/Work/mono/libs/b.ts'],
      ['C:/Other/c.ts', 'c:/Other/c.ts'],
    ]) {
      expect(names.byRoot(real)).toBe(name)
      expect(names.byRoot(name)).toBe(name)
    }
    expect(names.byRoot('D:/d.ts')).toBe('D:/d.ts')
  })

  it('are those of the files behind a link', () => {
    const names = namesOf('/home/link/apps/app', '/home/Mono/apps/app')!
    expect(names.byRoot('/home/Mono/apps/app/a.ts')).toBe('/home/link/apps/app/a.ts')
    expect(names.byRoot('/home/Mono/libs/b.ts')).toBe('/home/link/libs/b.ts')
    expect(names.byRoot('/home/other/c.ts')).toBe('/home/other/c.ts')
    // The directory with the link is in another case.
    const other = namesOf('/home/mono/link', '/home/Mono/app')!
    expect(other.byRoot('/home/Mono/app/a.ts')).toBe('/home/mono/link/a.ts')
    expect(other.byRoot('/home/Mono/libs/b.ts')).toBe('/home/mono/libs/b.ts')
  })

  it('lead to each other', () => {
    const names = namesOf('c:/work/app', 'C:/Work/App')!
    for (const [name, real] of [
      ['c:/work/app/a.ts', 'C:/Work/App/a.ts'],
      ['c:/work/lib/b.ts', 'C:/Work/lib/b.ts'],
    ]) {
      expect(names.other(name)).toBe(real)
      expect(names.other(real)).toBe(name)
    }
    expect(names.other('D:/d.ts')).toBeUndefined()
  })

  it('are not those of the files next to a link with the name of its target', () => {
    const names = RootNames.of('/a/app', (path) => path.replace('/a/app', '/b/app'))!
    expect(names.byRoot('/b/app/a.ts')).toBe('/a/app/a.ts')
    expect(names.byRoot('/b/c.ts')).toBe('/b/c.ts')
  })
})

describe('an edit', () => {
  const component = (selector: string, metadata: string, imports = '') =>
    `import { Component } from '@angular/core';
${imports}
@Component({ selector: '${selector}', ${metadata} })
export class A {}
`
  const child = (text: string) => component('app-child', `standalone: false, template: '${text}'`)
  const childModule = `import { NgModule } from '@angular/core';
import { A as Child } from './child';
@NgModule({ declarations: [Child], exports: [Child] })
export class ChildModule {}
`
  const word = (text: string) => `export const WORD = '${text}';`
  // The root is `app`, `lib` is next to it.
  const files = {
    'app/a.ts': component(
      'app-a',
      'imports: [ChildModule, LibModule, Page], template: `<app-child />${WORD}${LIB_WORD}`',
      `import { ChildModule } from './child.module';
import { WORD } from './word';
import { ChildModule as LibModule } from '../lib/child.module';
import { A as Page } from '../lib/page';
import { WORD as LIB_WORD } from '../lib/word';`,
    ),
    'app/child.module.ts': childModule,
    'app/child.ts': child('old'),
    'app/word.ts': word('old'),
    'lib/child.module.ts': childModule,
    'lib/child.ts': child('old'),
    'lib/page.html': 'old',
    'lib/page.ts': component('app-page', "templateUrl: './page.html'"),
    'lib/word.ts': word('old'),
  }

  /** Starts a dev server that watches `path`, a project of `files`. */
  async function start(path: string, root: string, config: InlineConfig = {}) {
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
        // The other watchers can tell of one edit twice, and that of macOS begins late.
        watch: { usePolling: true, interval: 20 },
      },
      plugins: [
        {
          // Nothing to resolve packages from in the temp directory.
          name: 'external-packages',
          resolveId: (source) =>
            source === '@angular/core' ? { id: source, external: true } : null,
        },
        config.plugins,
        angular({ zoneless: true, emitClassMetadata: false }),
      ],
    })
    cleanups.push(() => server.close())
    const { client } = server.environments
    const sent = vi.spyOn(client.hot, 'send')
    const messages = () =>
      sent.mock.calls.map(([message]) => {
        const payload = message as unknown as HotPayload
        return 'event' in payload ? payload.event : payload.type
      })
    /** What a page loads, from `/a.ts` on. */
    const load = async () => {
      const code = new Map<string, string>()
      const add = async (url: string) => {
        if (code.has(url)) return
        code.set(url, '')
        const result = await client.transformRequest(url)
        code.set(url, result!.code)
        for (const [, next] of result!.code.matchAll(/from "(\/(?!@id\/)[^"]+)"/g)) await add(next)
      }
      await add('/a.ts')
      return [...code.values()].join('\n')
    }
    await load()
    return {
      server,
      load,
      /** Writes `file`, and returns what the page is told. */
      edit: async (file: string, content: string): Promise<string[]> => {
        const names = Object.keys(files).map((name) => basename(name))
        await vi.waitFor(() => {
          const watched = Object.values(server.watcher.getWatched()).flat()
          expect(watched).toEqual(expect.arrayContaining(names))
        }, 20_000)
        // It adds a file by a second name, if at all, only after that.
        await sleep(200)
        sent.mockClear()
        // At once, or the watcher could see an empty file before.
        writeFileSync(join(path, 'new'), content)
        renameSync(join(path, 'new'), join(path, file))
        await vi.waitFor(() => expect(messages()).not.toEqual([]), 20_000)
        await sleep(300)
        return messages()
      },
    }
  }

  async function expectOneMessage({ load, edit }: Awaited<ReturnType<typeof start>>) {
    for (const directory of ['app', 'lib']) {
      // The component that uses this one only knows it by its NgModule.
      const edited = `${directory}-child`
      expect(await edit(`${directory}/child.ts`, child(edited))).toEqual([UPDATE])
      expect(await load()).toContain(edited)
      // The value is in the template of a component, and its import is not in the output.
      const text = `${directory}-word`
      expect(await edit(`${directory}/word.ts`, word(text))).toEqual(['full-reload'])
      expect(await load()).toContain(text)
    }
    expect((await edit('lib/page.html', 'lib-page')).filter((type) => type === UPDATE)).toEqual([
      UPDATE,
    ])
    expect(await load()).toContain('lib-page')
  }

  // Vite 8.0 and 8.1, and later versions with `preserveSymlinks`, take the root as it is written.
  describe.each([{ preserveSymlinks: false }, { preserveSymlinks: true }])('with %j', (resolve) => {
    it('is told to the page once', async () => {
      const path = project(files)
      await expectOneMessage(await start(path, join(path, 'app'), { resolve }))
    })

    it.runIf(ignoresCase)('is told to the page once if the root is in another case', async () => {
      const path = project(files)
      await expectOneMessage(await start(path, swapCase(join(path, 'app')), { resolve }))
    })
  })

  // As a linked package next to the root, which is `@lib` here.
  const paths = { '@lib/*': ['../lib/*'] }
  const filesWithAlias = {
    ...files,
    'app/a.ts': files['app/a.ts'].replaceAll('../lib/', '@lib/'),
    'app/tsconfig.json': JSON.stringify({ compilerOptions: { paths } }),
  }

  it.runIf(ignoresCase)(
    'is told to the page once if the root is in another case, and an alias is not',
    async () => {
      const path = project(filesWithAlias)
      const resolve = { preserveSymlinks: true, alias: { '@lib': join(path, 'lib') } }
      await expectOneMessage(await start(path, swapCase(join(path, 'app')), { resolve }))
    },
  )

  describe('with a root behind a link', () => {
    /** A link to `path`, in another directory. */
    function linkTo(path: string): string {
      const link = join(project({}), 'link')
      symlinkSync(path, link, 'junction')
      return link
    }

    it('is told to the page once if Vite names the modules by it', async () => {
      const path = project(files)
      const resolve = { preserveSymlinks: true }
      await expectOneMessage(await start(path, join(linkTo(path), 'app'), { resolve }))
    })

    it('is told to the page once if an alias leads to the real path', async () => {
      const path = project(filesWithAlias)
      const resolve = { preserveSymlinks: true, tsconfigPaths: true }
      await expectOneMessage(await start(path, join(linkTo(path), 'app'), { resolve }))
    })

    // As Vite 8.0 and 8.1 have it, whose watcher tells of an edit by both names.
    describe('if Vite names the modules by their real path', () => {
      const startIn = (path: string) => {
        const root = join(linkTo(path), 'app')
        const configResolved = (config: object) =>
          void Object.assign(config, { root: normalizePath(root) })
        return start(path, root, { plugins: [{ name: 'linked-root', configResolved }] })
      }

      it('is told to the page once', async () => {
        await expectOneMessage(await startIn(project(files)))
      })

      // A change of branch can edit thousands.
      it('has the watcher list its files once for all edits that come together', async () => {
        const { server } = await startIn(project(files))
        const { handleHotUpdate } = server.config.plugins.find(
          ({ name }) => name === '@oxc-angular/vite',
        ) as { handleHotUpdate: (context: Partial<HmrContext>) => Promise<unknown> }
        const getWatched = vi.spyOn(server.watcher, 'getWatched')
        // Not with events of the watcher: Vite has work to do for each one before it calls the hook,
        // so two of them can also be apart.
        const updates = ['app', 'lib'].map((directory) => {
          const file = normalizePath(join(server.config.root, '..', directory, 'child.ts'))
          return handleHotUpdate({ file, modules: [], server })
        })
        // Nothing to update, as the file is watched by its other name.
        expect(await Promise.all(updates)).toEqual([[], []])
        expect(getWatched).toHaveBeenCalledTimes(1)
      })

      // It only watches a file by that name once it has loaded the module.
      it('is told to the page if that has not loaded the module', async () => {
        const lazy = `export const load = () => [import('./word'), import('../lib/word')];`
        const { edit, load } = await startIn(
          project({ ...files, 'app/a.ts': `${files['app/a.ts']}${lazy}` }),
        )
        for (const file of ['app/word.ts', 'lib/word.ts']) {
          expect(await edit(file, word(`new-${file}`))).toEqual(['full-reload'])
          expect(await load()).toContain(`new-${file}`)
        }
      })
    })
  })
})
