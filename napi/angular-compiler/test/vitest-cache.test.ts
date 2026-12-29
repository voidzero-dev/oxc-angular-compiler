/**
 * The `fsModuleCache` of Vitest, which keeps transformed modules between runs, by the text of each
 * file: a file that is compiled from others must not come from it.
 */
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'

import { normalizePath } from 'vite'
import { expect, it, onTestFinished, vi } from 'vitest'
import { startVitest, type TestUserConfig, type Vitest } from 'vitest/node'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

vi.setConfig({ testTimeout: 60_000 })

/** The versions that the plugin reads instead of the real ones, by the names of the packages. */
const versions = vi.hoisted((): Record<string, string> => ({}))
vi.mock(import('../vite-plugin/utils/package-json.js'), async (importOriginal) => {
  const original = await importOriginal()
  return {
    ...original,
    readPackageJson(file) {
      const json = original.readPackageJson(file)
      const version = versions[json?.name as string]
      return version === undefined ? json : { ...json, version }
    },
  }
})

const FILES = {
  'package.json': '{ "type": "module" }',
  'tsconfig.json':
    '{ "compilerOptions": { "useDefineForClassFields": false, "paths": { "plain": ["./plain.ts"] } } }',
  'a.html': 'html-1',
  'a.scss': "@use './part'; a { left: part.$left; top: 1px }",
  '_part.scss': '$left: 1px;',
  'title.ts': "export const TITLE = 'title-1'",
  'a.ts': `
    import { Component } from '@angular/core'
    import { TITLE } from './title'
    @Component({ selector: 'app-a', templateUrl: './a.html', styleUrl: './a.scss', host: { title: TITLE } })
    export class A {}
  `,
  'level.ts': 'export const enum Level { First = 1 }',
  'store.ts': `
    import { signal } from '@angular/core'
    import { Level } from './level'
    export const level = signal(Level.First)
  `,
  'plain.ts': 'export class Plain { field?: number }\nexport const load = async () => 1',
  'other.ts': 'export class Plain {}\nexport const load = 2',
  'app.check.ts': `
    import { A } from './a'
    import { Plain, load } from 'plain'
    import { level } from './store'
    it('tells', ({ task }) => {
      const { template, styles, hostAttrs } = A.ɵcmp
      task.meta.text = [
        template, styles, hostAttrs, 'level-' + level(), 'field' in new Plain(), 'load: ' + load,
      ].join('\\n')
    })
  `,
}
/** What `app.check.ts` tells of `FILES`, without `plain.ts`. */
const FIRST = ['html-1', 'left: 1px', 'top: 1px', 'title-1', 'level-1']
const EDITS = {
  'a.html': 'html-2',
  'a.scss': "@use './part'; a { left: part.$left; top: 2px }",
  '_part.scss': '$left: 2px;',
  'title.ts': "export const TITLE = 'title-2'",
  'level.ts': 'export const enum Level { First = 2 }',
}
const SECOND = ['html-2', 'left: 2px', 'top: 2px', 'title-2', 'level-2']

function write(root: string, files: Record<string, string>): void {
  for (const [file, text] of Object.entries(files)) writeFileSync(join(root, file), text)
}

function project(): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-vitest-cache-')))
  onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  write(root, FILES)
  mkdirSync(join(root, 'node_modules/@angular'), { recursive: true })
  const { resolve } = createRequire(import.meta.url)
  for (const name of ['core', 'compiler']) {
    const from = dirname(resolve(`@angular/${name}/package.json`))
    symlinkSync(from, join(root, 'node_modules/@angular', name), 'junction')
  }
  return root
}

/** Starts Vitest in `root`. `compiled` has the files that it did not take from the cache. */
async function start(
  root: string,
  options: PluginOptions,
  watch = false,
  test: TestUserConfig = {},
) {
  const compiled: string[] = []
  const vitest = await startVitest(
    'test',
    [],
    {
      root,
      config: false,
      include: ['*.check.ts'],
      globals: true,
      watch,
      reporters: [],
      fsModuleCache: true,
      fsModuleCachePath: join(root, 'cache'),
      ...test,
    },
    {
      resolve: { tsconfigPaths: true },
      server: { watch: null },
      plugins: [
        { name: 'compiled', transform: (_, id) => void compiled.push(basename(id)) },
        angular({ workspaceRoot: root, ...options }),
      ],
    },
  )
  const text = () => {
    const [file] = vitest.state.getFiles()
    const errors = [file, ...file!.tasks].flatMap((task) => task!.result?.errors ?? [])
    expect(errors.map(({ message }) => message)).toEqual([])
    return (file!.tasks[0]!.meta as { text?: string }).text ?? ''
  }
  return { vitest, compiled, text }
}

async function run(
  root: string,
  options: PluginOptions = { zoneless: true },
  test: TestUserConfig = {},
) {
  const { vitest, compiled, text } = await start(root, options, false, test)
  await vitest.close()
  return { compiled: compiled.sort(), text: text() }
}

/** Writes `files` and tells the watcher of Vitest. */
function edit({ vite }: Vitest, root: string, files: Record<string, string>): void {
  write(root, files)
  for (const file of Object.keys(files)) {
    vite.watcher.emit('change', normalizePath(join(root, file)))
  }
}

const expectAll = (text: string, parts: string[]) => {
  for (const part of parts) expect(text).toContain(part)
}

it.each([
  ['compiled ahead of time', { zoneless: true }],
  ['compiled in the browser', { zoneless: true, jit: true }],
])('finds changes of what a component is compiled from, %s', async (_, options) => {
  const root = project()
  expectAll((await run(root, options)).text, FIRST)
  write(root, EDITS)
  expectAll((await run(root, options)).text, SECOND)
})

it.each([
  ['ahead of time', { zoneless: true }],
  ['in the browser', { zoneless: true, jit: true }],
])('finds them in watch mode, compiled %s', async (_, options) => {
  const root = project()
  const { vitest, text } = await start(root, options, true)
  try {
    expectAll(text(), FIRST)
    edit(vitest, root, EDITS)
    await vi.waitFor(() => expectAll(text(), SECOND), 20_000)
  } finally {
    await vitest.close()
  }
})

it('takes other files from the cache, until what they are compiled with changes', async () => {
  const root = project()
  const all = ['a.ts', 'app.check.ts', 'plain.ts', 'store.ts']
  const first = await run(root)
  expect(first.compiled).toEqual(expect.arrayContaining(all))
  expectAll(first.text, ['false', 'load: async'])

  const second = await run(root)
  expect(second.compiled).toEqual(['a.ts', 'store.ts'])
  expect(second.text).toBe(first.text)

  // An option of the plugin.
  const withOption = await run(root, { zoneless: true, preserveWhitespaces: true })
  expect(withOption.compiled).toEqual(expect.arrayContaining(all))
  const withZone = await run(root, { zoneless: false })
  expect(withZone.compiled).toEqual(expect.arrayContaining(all))
  expect(withZone.text).not.toContain('load: async')

  // Whether zone.js is installed.
  expectAll((await run(root, {})).text, ['load: async'])
  mkdirSync(join(root, 'node_modules/zone.js'))
  write(root, { 'node_modules/zone.js/package.json': '{ "name": "zone.js" }' })
  expect((await run(root, {})).text).not.toContain('load: async')

  // Another version of the plugin or of Angular.
  onTestFinished(() => {
    for (const name of Object.keys(versions)) delete versions[name]
  })
  for (const name of ['@oxc-angular/vite', '@angular/core']) {
    versions[name] = '22.99.0'
    expect((await run(root)).compiled).toEqual(expect.arrayContaining(all))
    expect((await run(root)).compiled).toEqual(['a.ts', 'store.ts'])
  }

  // The tsconfig, also one that it extends.
  const tsconfig = readFileSync(join(root, 'tsconfig.json'), 'utf-8')
  write(root, { 'tsconfig.json': '{ "extends": "./base.json" }', 'base.json': tsconfig })
  expectAll((await run(root)).text, ['false', 'load: async'])
  write(root, { 'base.json': tsconfig.replace('false', 'true') })
  expectAll((await run(root)).text, ['true', 'load: async'])
  write(root, { 'base.json': tsconfig.replace('plain.ts', 'other.ts') })
  expectAll((await run(root)).text, ['false', 'load: 2'])
})

it('takes no `platformBrowser()` from the cache for a library that is now partial', async () => {
  const root = project()
  mkdirSync(join(root, 'node_modules/@angular/platform-browser'))
  write(root, {
    'node_modules/@angular/platform-browser/package.json':
      '{ "type": "module", "main": "index.js" }',
    'node_modules/@angular/platform-browser/index.js':
      "export const platformBrowser = () => 'browser'",
    'platform.ts': `
      const platformBrowserDynamic = () => 'dynamic'
      export const platform = platformBrowserDynamic()
    `,
    'app.check.ts': `
      import { platform } from './platform'
      it('tells', ({ task }) => void (task.meta.text = platform))
    `,
  })
  const exclude = ['lib']
  const optimizer = { deps: { optimizer: { ssr: { enabled: true, exclude } } } }
  expect((await run(root)).text).toBe('browser')
  expect((await run(root, { zoneless: true, linkerExclude: exclude })).text).toBe('dynamic')
  expect((await run(root, undefined, optimizer)).text).toBe('dynamic')
  expect((await run(root)).text).toBe('browser')
})

it('keeps a file with the tsconfig that it was compiled with in watch mode', async () => {
  const root = project()
  const tsconfig = FILES['tsconfig.json']
  const { vitest, text } = await start(root, { zoneless: true }, true)
  try {
    expectAll(text(), ['false'])
    edit(vitest, root, { 'tsconfig.json': tsconfig.replace('false', 'true') })
    edit(vitest, root, { 'plain.ts': `${FILES['plain.ts']}\n// edited` })
    await vi.waitFor(() => expectAll(text(), ['true']), 20_000)
  } finally {
    await vitest.close()
  }
  write(root, { 'tsconfig.json': tsconfig })
  expectAll((await run(root)).text, ['false'])
})
