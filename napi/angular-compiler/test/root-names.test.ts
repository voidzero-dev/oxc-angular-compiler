/**
 * Vite's root and the working directory do not have to be spelled like their real path: on Windows
 * and macOS, `cd myapp` also leads to `MyApp`, and any directory can be a link.
 */
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { build, createServer, type InlineConfig, type Rolldown } from 'vite'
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
