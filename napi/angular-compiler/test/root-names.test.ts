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
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { build, createServer, type HotPayload, type InlineConfig, type Rolldown } from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular } from '../vite-plugin/index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'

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

describe('a file that an alias and a relative import lead to', () => {
  const files = {
    'tsconfig.json': JSON.stringify({ compilerOptions: { paths: { '@lib/*': ['./lib/*'] } } }),
    'main.ts': `import { Store as byAlias } from '@lib/store';
import { Store } from './lib/store';
export const isSame = byAlias === Store;
`,
    'lib/store.ts': 'export class Store {}',
  }

  /** The modules of it in dev and in a build. */
  async function modulesOf(config: InlineConfig, tsconfig: string) {
    const common: InlineConfig = {
      configFile: false,
      logLevel: 'silent',
      resolve: { tsconfigPaths: true },
      ...config,
    }
    const isStore = (id: string) => id.endsWith('store.ts')
    const server = await createServer({
      ...common,
      plugins: [angular({ tsconfig })],
      optimizeDeps: { noDiscovery: true },
      server: { middlewareMode: true, ws: false, watch: null },
    })
    cleanups.push(() => server.close())
    const { isSame } = await server.ssrLoadModule('/main.ts')
    const { output } = (await build({
      ...common,
      plugins: [angular({ tsconfig })],
      build: { write: false, ssr: 'main.ts' },
    })) as Rolldown.RolldownOutput
    return {
      isSame,
      inDev: [...server.environments.ssr.moduleGraph.idToModuleMap.keys()].filter(isStore),
      inBuild: Object.keys(output[0].modules).filter(isStore),
    }
  }
  const one = { isSame: true, inDev: [expect.any(String)], inBuild: [expect.any(String)] }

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
      expect(await modulesOf({ root: rootOf?.(root) }, './tsconfig.json')).toEqual(one)
    })

    it.runIf(isPath)('is one module with an absolute path of the tsconfig', async () => {
      const root = project(files)
      expect(await modulesOf({ root }, join(write(root), 'tsconfig.json'))).toEqual(one)
    })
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
      'imports: [ChildModule, LibModule], template: `<app-child />${WORD}${LIB_WORD}`',
      `import { ChildModule } from './child.module';
import { WORD } from './word';
import { ChildModule as LibModule } from '../lib/child.module';
import { WORD as LIB_WORD } from '../lib/word';`,
    ),
    'app/child.module.ts': childModule,
    'app/child.ts': child('old'),
    'app/word.ts': word('old'),
    'lib/child.module.ts': childModule,
    'lib/child.ts': child('old'),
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
})
