/**
 * The dev server restarts when an option that the output depends on changes in
 * the app's tsconfig, a config it extends or one it references. Vite's resolver
 * keeps the `paths` that it has read, so compiling again would not be enough.
 */
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { watch } from 'rolldown'
import {
  build,
  createLogger,
  createServer,
  type HotPayload,
  type InlineConfig,
  normalizePath,
  type Rolldown,
} from 'vite'
import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'

// The builds and servers of one test can take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

type Json = Record<string, unknown>

const OPTIONS = { target: 'ES2022', module: 'preserve', experimentalDecorators: true }
const paths = (dir: string) => ({ paths: { '@c/*': [`./${dir}/*`] } })

const APP = {
  'app/src/app.ts': `import { Component } from '@angular/core'
import { TEXT } from '@c/text'
@Component({ selector: 'app-root', template: \`compiled \${TEXT}\` })
export class App { text = TEXT }`,
  'app/one/text.ts': `export const TEXT = 'ONE'`,
  'app/two/text.ts': `export const TEXT = 'TWO'`,
}

/** Writes `APP` and `files`, JSON as its value, into a new directory. */
function createProject(files: Record<string, string | Json>) {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-tsconfig-')))
  onTestFinished(() => rmSync(dir, { recursive: true, force: true, maxRetries: 5 }))
  const write = (file: string, content: string | Json) => {
    mkdirSync(dirname(join(dir, file)), { recursive: true })
    writeFileSync(
      join(dir, file),
      typeof content === 'string' ? content : JSON.stringify(content, null, 2),
    )
  }
  for (const [file, content] of Object.entries({ ...APP, ...files })) write(file, content)
  return { dir, write }
}

/** Starts a dev server for `app` in a new directory with `files`, JSON as its value. */
async function start(
  files: Record<string, string | Json>,
  options: PluginOptions | ((dir: string) => PluginOptions) = {},
  config: InlineConfig = {},
) {
  const { dir, write } = createProject(files)

  const messages: string[] = []
  const customLogger = createLogger('silent')
  customLogger.info = customLogger.warn = (message) => void messages.push(message)
  const root = join(dir, 'app')
  const sent: string[] = []
  const server = await createServer({
    configFile: false,
    root,
    customLogger,
    resolve: { tsconfigPaths: true },
    optimizeDeps: { noDiscovery: true, include: [] },
    ...config,
    plugins: [
      config.plugins,
      {
        name: 'external-packages',
        enforce: 'pre',
        resolveId: (id) => (id.startsWith('@angular/') ? { id, external: true } : null),
      },
      {
        // Before the plugin, so it sees what the plugin lets through.
        name: 'page',
        configureServer({ environments: { client } }) {
          const send = client.hot.send.bind(client.hot) as (payload: HotPayload) => void
          client.hot.send = (payload: HotPayload | string) => {
            if (typeof payload === 'string') return
            sent.push(payload.type)
            send(payload)
          }
        },
      },
      angular({
        workspaceRoot: root,
        zoneless: true,
        ...(typeof options === 'function' ? options(dir) : options),
      }),
    ],
    server: { middlewareMode: true, ws: false, watch: null, ...config.server },
  })
  onTestFinished(() => server.close())
  return {
    dir,
    server,
    messages,
    write,
    /** Reports the files like the watcher, and says how often the server restarts for that. */
    async change(files: Record<string, string | Json>, event: 'change' | 'add' = 'change') {
      // A restart gives the server new methods.
      const restart = vi.spyOn(server, 'restart').mockClear()
      sent.length = 0
      for (const [file, content] of Object.entries(files)) write(file, content)
      const { watcher } = server
      for (const file of Object.keys(files)) watcher.emit(event, normalizePath(join(dir, file)))
      await Promise.all(restart.mock.results.map((result) => result.value))
      return restart.mock.calls.length
    },
    /** What the page was told since the last change. */
    sent,
    /** The constant in the template and the module that the class imports it from. */
    async app() {
      const code = (await server.transformRequest('/src/app.ts'))!.code
      return [/compiled (\w+)/.exec(code)?.[1], /"\/(\w+)\/text\.ts"/.exec(code)?.[1]]
    },
  }
}

// Where the `paths` can be, for the app in the directory `dir`.
interface Case {
  file: string
  files: (dir: string) => Record<string, Json>
  tsconfig?: string
}

const cases: Record<string, Case> = {
  'the tsconfig.json of the root': {
    file: 'app/tsconfig.json',
    files: (dir) => ({ 'app/tsconfig.json': { compilerOptions: { ...OPTIONS, ...paths(dir) } } }),
  },
  'a base outside of the root': {
    file: 'tsconfig.base.json',
    files: (dir) => ({
      'tsconfig.base.json': { compilerOptions: paths(`app/${dir}`) },
      'app/tsconfig.json': { extends: '../tsconfig.base', compilerOptions: OPTIONS },
    }),
  },
  'the base of a referenced config': {
    file: 'app/config/base.json',
    files: (dir) => ({
      'app/config/base.json': { compilerOptions: { ...OPTIONS, ...paths(`../${dir}`) } },
      'app/tsconfig.app.json': { extends: ['./config/base.json'], include: ['src'] },
      'app/tsconfig.json': { files: [], references: [{ path: './tsconfig.app.json' }] },
    }),
  },
  'the `tsconfig` option': {
    file: 'app/tsconfig.app.json',
    files: (dir) => ({
      'app/tsconfig.json': { compilerOptions: OPTIONS },
      'app/tsconfig.app.json': { extends: './tsconfig.json', compilerOptions: paths(dir) },
    }),
    tsconfig: 'app/tsconfig.app.json',
  },
}

/** The same with a name in another case than on the disk, for those that ignore case. */
const casesInAnotherCase: Record<string, Case> = {
  'a base in the root': {
    file: 'app/tsconfig.base.json',
    files: (dir) => ({
      'app/tsconfig.base.json': { compilerOptions: paths(dir) },
      'app/tsconfig.json': { extends: './tsconfig.Base.json', compilerOptions: OPTIONS },
    }),
  },
  'a base outside of the root': {
    file: 'tsconfig.base.json',
    files: (dir) => ({
      'tsconfig.base.json': { compilerOptions: paths(`app/${dir}`) },
      'app/tsconfig.json': { extends: '../tsconfig.Base.json', compilerOptions: OPTIONS },
    }),
  },
  'a referenced config': {
    file: 'app/tsconfig.app.json',
    files: (dir) => ({
      'app/tsconfig.app.json': {
        compilerOptions: { ...OPTIONS, ...paths(dir) },
        include: ['src'],
      },
      'app/tsconfig.json': { files: [], references: [{ path: './tsconfig.App.json' }] },
    }),
  },
  'the `tsconfig` option': {
    file: 'app/tsconfig.app.json',
    files: (dir) => ({
      'app/tsconfig.app.json': { compilerOptions: { ...OPTIONS, ...paths(dir) } },
    }),
    tsconfig: 'app/tsconfig.App.json',
  },
}
const ignoresCase = existsSync(swapCase(tmpdir()))

describe('a changed tsconfig in the dev server', () => {
  it.each(Object.entries(cases))(
    'restarts for `paths` in %s',
    async (_, { file, files, tsconfig }) => {
      const app = await start(files('one'), (dir) => ({
        ...(tsconfig && { tsconfig: join(dir, tsconfig) }),
      }))
      expect(await app.app()).toEqual(['ONE', 'one'])
      expect(await app.change({ [file]: files('two')[file] })).toBe(1)
      expect(await app.app()).toEqual(['TWO', 'two'])
      // Vite reloads the page for a tsconfig.json, which the restart does too.
      expect(app.sent).not.toContain('full-reload')
      // The new server watches as well.
      expect(await app.change({ [file]: files('one')[file] })).toBe(1)
      expect(await app.app()).toEqual(['ONE', 'one'])
    },
  )

  // With the names that the watcher tells of.
  it.runIf(ignoresCase).each(Object.entries(casesInAnotherCase))(
    'restarts for `paths` in %s that is named in another case',
    async (_, { file, files, tsconfig }) => {
      const app = await start(
        files('one'),
        (dir) => ({ ...(tsconfig && { tsconfig: join(dir, tsconfig) }) }),
        { server: { watch: {} } },
      )
      expect(await app.app()).toEqual(['ONE', 'one'])
      for (const dir of ['two', 'one']) {
        await vi.waitFor(
          async () => {
            // Again and again, as a watcher can begin late.
            app.write(file, files(dir)[file]!)
            await sleep(500)
            expect(await app.app()).toEqual([dir.toUpperCase(), dir])
          },
          { timeout: 20_000, interval: 100 },
        )
      }
    },
  )

  it('restarts once for several files, and only for options that matter', async () => {
    const app = await start({
      'tsconfig.base.json': { compilerOptions: { ...OPTIONS, ...paths('app/one') } },
      'app/tsconfig.json': { extends: '../tsconfig.base.json', include: ['src'] },
    })
    const base = { compilerOptions: { ...paths('app/one'), ...OPTIONS } }

    // Layout, comments and options that nothing reads.
    expect(
      await app.change({ 'tsconfig.base.json': `// a comment\n${JSON.stringify(base)}` }),
    ).toBe(0)
    expect(
      await app.change({
        'tsconfig.base.json': {
          compilerOptions: { ...base.compilerOptions, noUnusedLocals: true },
        },
      }),
    ).toBe(0)
    // Vite reloads the page for any change of this one.
    expect(await app.change({ 'app/tsconfig.json': { extends: '../tsconfig.base.json' } })).toBe(0)
    expect(app.sent).toContain('full-reload')
    // A file that is being written.
    expect(await app.change({ 'tsconfig.base.json': '{ "compilerOptions": {' })).toBe(0)
    expect(await app.change({ 'tsconfig.base.json': base })).toBe(0)
    expect(await app.change({ 'app/package.json': {} })).toBe(0)

    expect(
      await app.change({
        'tsconfig.base.json': { compilerOptions: { ...OPTIONS, ...paths('app/two') } },
        'app/tsconfig.json': {
          extends: '../tsconfig.base.json',
          angularCompilerOptions: { forbidOrphanComponents: true },
        },
      }),
    ).toBe(1)
    expect(await app.app()).toEqual(['TWO', 'two'])
    const code = async () => (await app.server.transformRequest('/src/app.ts'))!.code
    expect(await code()).toContain('forbidOrphanRendering')
    expect(await app.change({ 'app/tsconfig.json': { extends: '../tsconfig.base.json' } })).toBe(1)
    expect(await code()).not.toContain('forbidOrphanRendering')
  })

  it('restarts for the options that only the compiler reads', async () => {
    const config = (options: Json) => ({
      'app/tsconfig.json': {
        compilerOptions: { module: 'esnext', experimentalDecorators: true, ...options },
      },
    })
    const app = await start(
      {
        ...config({}),
        'app/src/app.ts': `import { Component } from '@angular/core'
@Component({ selector: 'app-root', template: '' })
export class App { text = 'ONE' }`,
        'app/src/own.ts': `import { Component } from '@angular/core'
const own = (type: unknown): any => type
@own @Component({ selector: 'app-own', template: '' })
export class Own {}`,
      },
      { jit: true },
    )
    const code = async (file: string) =>
      (await app.server.transformRequest(`/src/${file}.ts`))!.code
    expect(await code('app')).toContain('var __decorate')
    expect(await app.change(config({ importHelpers: true }))).toBe(1)
    expect(await code('app').catch(String)).toMatch(/tslib/)
    // The default of `target` depends on it.
    expect(await app.change(config({ module: 'nodenext' }))).toBe(1)
    expect(await code('app')).toContain('var __decorate')
    // Decorators of JavaScript.
    expect(await code('own')).not.toContain('__esDecorate')
    expect(await app.change(config({ experimentalDecorators: false }))).toBe(1)
    expect(await code('own')).toContain('__esDecorate')
  })

  it('follows a new `extends`, and a tsconfig.json that was not there', async () => {
    const app = await start({})
    const own = { extends: './new.json', compilerOptions: OPTIONS }
    app.write('app/new.json', { compilerOptions: paths('one') })
    expect(await app.change({ 'app/tsconfig.json': own }, 'add')).toBe(1)
    expect(await app.app()).toEqual(['ONE', 'one'])
    expect(await app.change({ 'app/new.json': { compilerOptions: paths('two') } })).toBe(1)
    expect(await app.app()).toEqual(['TWO', 'two'])
  })

  it('reloads the page when the restart fails', async () => {
    let fails = false
    const app = await start(
      { 'app/tsconfig.json': { compilerOptions: { ...OPTIONS, ...paths('one') } } },
      {},
      {
        plugins: [
          {
            name: 'fails',
            config() {
              if (fails) throw new Error('cannot start')
            },
          },
        ],
      },
    )
    fails = true
    const changed = { compilerOptions: { ...OPTIONS, ...paths('two') } }
    expect(await app.change({ 'app/tsconfig.json': changed })).toBe(1)
    await vi.waitFor(() => expect(app.sent).toContain('full-reload'))
  })

  it('does not restart the server of Vitest', async () => {
    const app = await start(
      { 'app/tsconfig.json': { compilerOptions: { ...OPTIONS, ...paths('one') } } },
      {},
      { plugins: [{ name: 'vitest' }] },
    )
    const changed = { compilerOptions: { ...OPTIONS, ...paths('two') } }
    expect(await app.change({ 'app/tsconfig.json': changed })).toBe(0)
  })
})

/** The app, with a template that `preserveWhitespaces` matters for. */
const whitespaceApp = {
  'app/src/app.ts': APP['app/src/app.ts'].replace('}` })', '}<br />  <br />` })'),
}

/** Waits for a build of `whitespaceApp` with or without its whitespace. */
function expectWhitespace(root: string, preserved: boolean): Promise<void> {
  return vi.waitFor(
    () => {
      const code = readFileSync(join(root, 'dist/app.js'), 'utf-8')
      expect(code).toContain('compiled ONE')
      expect(/text\(\d+, "  "\)/.test(code)).toBe(preserved)
    },
    { timeout: 20_000, interval: 50 },
  )
}

/** Waits for a build with this constant, in the template and in the import. */
function expectBuild(root: string, text: string): Promise<void> {
  return vi.waitFor(
    () => {
      const code = readFileSync(join(root, 'dist/app.js'), 'utf-8')
      const texts = [/compiled (\w+)/.exec(code)?.[1], /text = ['"](\w+)/i.exec(code)?.[1]]
      expect(texts).toEqual([text, text])
    },
    { timeout: 20_000, interval: 50 },
  )
}

describe('a changed tsconfig in `vite build --watch`', () => {
  /** Starts a watched build of the app in a new directory. */
  async function watchApp(files: Record<string, string | Json>, tsconfig?: string) {
    const { dir, write } = createProject(files)
    const root = join(dir, 'app')
    const messages: string[] = []
    const customLogger = createLogger('silent')
    customLogger.warn = (message) => void messages.push(message)
    const watcher = (await build({
      configFile: false,
      root,
      logLevel: 'silent',
      customLogger,
      resolve: { tsconfigPaths: true },
      plugins: [
        angular({
          workspaceRoot: root,
          zoneless: true,
          ...(tsconfig && { tsconfig: join(dir, tsconfig) }),
        }),
      ],
      build: {
        watch: {},
        minify: false,
        lib: { entry: 'src/app.ts', formats: ['es'], fileName: () => 'app.js' },
        rolldownOptions: { external: [/^@angular\//] },
      },
    })) as Rolldown.RolldownWatcher
    onTestFinished(() => watcher.close())
    return { root, write, messages, watcher, builds: (text: string) => expectBuild(root, text) }
  }

  async function expectBuilds(_: string, { file, files, tsconfig }: Case) {
    const app = await watchApp(files('one'), tsconfig)
    await app.builds('ONE')
    app.write(file, files('two')[file]!)
    await app.builds('TWO')
    app.write(file, files('one')[file]!)
    await app.builds('ONE')
  }
  it.each(Object.entries(cases))('builds with the new `paths` of %s', expectBuilds)
  it.runIf(ignoresCase).each(Object.entries(casesInAnotherCase))(
    'builds with the new `paths` of %s that is named in another case',
    expectBuilds,
  )

  it('builds with the new `angularCompilerOptions`', async () => {
    const config = { compilerOptions: { ...OPTIONS, ...paths('one') } }
    const app = await watchApp({ 'app/tsconfig.json': config, ...whitespaceApp })
    await expectWhitespace(app.root, false)
    app.write('app/tsconfig.json', {
      ...config,
      angularCompilerOptions: { preserveWhitespaces: true },
    })
    await expectWhitespace(app.root, true)
    app.write('app/tsconfig.json', config)
    await expectWhitespace(app.root, false)
    expect(app.messages).toEqual([])
  })

  it('warns about options that it cannot use', async () => {
    const config = { compilerOptions: { ...OPTIONS, ...paths('one') } }
    const app = await watchApp({ 'app/tsconfig.json': config })
    await app.builds('ONE')
    expect(app.messages).toEqual([])
    app.write('app/tsconfig.json', {
      compilerOptions: { ...config.compilerOptions, verbatimModuleSyntax: true },
    })
    await vi.waitFor(
      () =>
        expect(app.messages.join('\n')).toContain('changed an option of the TypeScript transform'),
      { timeout: 20_000, interval: 50 },
    )
  })

  // On Windows, the main thread can hang for ever when a watched directory changes while
  // Rolldown's watcher stops: https://github.com/notify-rs/notify/issues/1051
  it('does not remove its own watched file when the watcher closes', async () => {
    const { dir: temp } = createProject({})
    for (const name of ['TMPDIR', 'TEMP', 'TMP']) vi.stubEnv(name, temp)
    onTestFinished(() => void vi.unstubAllEnvs())
    const config = { compilerOptions: { ...OPTIONS, ...paths('one') } }
    const app = await watchApp({ 'app/tsconfig.json': config })
    await app.builds('ONE')
    const stamps = () =>
      readdirSync(temp, { encoding: 'utf-8', recursive: true }).filter((file) =>
        file.endsWith('client.stamp'),
      )
    const watched = stamps()
    expect(watched).toHaveLength(1)
    await app.watcher.close()
    expect(stamps()).toEqual(watched)
  })
})

// Rolldown watches the tsconfig itself, but not the ones that it extends. tsdown does as Rolldown.
describe('a changed tsconfig in the watch mode of Rolldown', () => {
  function watchApp(files: Record<string, string | Json>, tsconfig?: string) {
    const { dir, write } = createProject(files)
    const cwd = join(dir, 'app')
    const watcher = watch({
      cwd,
      input: 'src/app.ts',
      external: [/^@angular\//, 'tslib'],
      plugins: angular({ zoneless: true, ...(tsconfig && { tsconfig: join(dir, tsconfig) }) }),
      output: { file: join(cwd, 'dist/app.js') },
    })
    onTestFinished(() => watcher.close())
    return { cwd, write }
  }

  async function expectBuilds(_: string, { file, files, tsconfig }: Case) {
    const { cwd, write } = watchApp(files('one'), tsconfig)
    await expectBuild(cwd, 'ONE')
    write(file, files('two')[file]!)
    await expectBuild(cwd, 'TWO')
    write(file, files('one')[file]!)
    await expectBuild(cwd, 'ONE')
  }
  it.each(Object.entries(cases))('builds with the new `paths` of %s', expectBuilds)
  it.runIf(ignoresCase).each(Object.entries(casesInAnotherCase))(
    'builds with the new `paths` of %s that is named in another case',
    expectBuilds,
  )

  it('builds with the new `angularCompilerOptions` of a base', async () => {
    const { cwd, write } = watchApp({
      'app/base.json': {},
      'app/tsconfig.json': {
        extends: './base.json',
        compilerOptions: { ...OPTIONS, ...paths('one') },
      },
      ...whitespaceApp,
    })
    await expectWhitespace(cwd, false)
    write('app/base.json', { angularCompilerOptions: { preserveWhitespaces: true } })
    await expectWhitespace(cwd, true)
    write('app/base.json', {})
    await expectWhitespace(cwd, false)
  })
})
