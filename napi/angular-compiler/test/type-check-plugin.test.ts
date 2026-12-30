/** The option `typeCheck`: what a build, a build that watches and the dev server do with errors. */
import type { ChildProcess } from 'node:child_process'
import { existsSync, linkSync, readFileSync, rmSync, symlinkSync } from 'node:fs'
import { createServer as createHttpServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { join, normalize, relative } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

import { rolldown, watch, type OutputOptions } from 'rolldown'
import {
  build,
  createBuilder,
  createLogger,
  createServer,
  type InlineConfig,
  type Plugin,
  type Rolldown,
  type ViteDevServer,
} from 'vite'
import { beforeAll, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'
import { isFileSystemCaseSensitive, swapCase } from '../vite-plugin/utils/case-sensitive.js'
import type { TypeCheckProcess } from '../vite-plugin/utils/type-check-process.js'
import { createProject as createFiles, type TypeCheckProject } from './type-check-project.js'

// The builds and servers of one test can take seconds on a busy machine.
const TIMEOUT = 60_000
// For what a test waits for, so that it tells what did not come.
const WAIT = TIMEOUT / 2
vi.setConfig({ testTimeout: TIMEOUT })

const FAKE = new URL('./fixtures/type-check-plugin-worker.mjs', import.meta.url)

const checkers = vi.hoisted(() => ({
  isLoaded: false,
  /** All that a test started, and their processes. */
  started: [] as TypeCheckProcess[],
  processes: [] as ChildProcess[],
  /** The script that they run instead of that of the package. */
  script: undefined as URL | undefined,
}))

vi.mock('../vite-plugin/utils/type-check-process.js', async (importOriginal) => {
  const original =
    await importOriginal<typeof import('../vite-plugin/utils/type-check-process.js')>()
  checkers.isLoaded = true
  return {
    ...original,
    TypeCheckProcess: class extends original.TypeCheckProcess {
      constructor(...[options, output]: ConstructorParameters<typeof original.TypeCheckProcess>) {
        super(options, output, checkers.script)
        checkers.started.push(this)
      }
    },
  }
})

vi.mock('../vite-plugin/utils/case-sensitive.js', async (importOriginal) => {
  const original = await importOriginal<typeof import('../vite-plugin/utils/case-sensitive.js')>()
  return { ...original, isFileSystemCaseSensitive: vi.fn(original.isFileSystemCaseSensitive) }
})

vi.mock('node:child_process', async (importOriginal) => {
  const original = await importOriginal<typeof import('node:child_process')>()
  return {
    ...original,
    fork: (...args: Parameters<typeof original.fork>) => {
      const child = original.fork(...args)
      checkers.processes.push(child)
      return child
    },
  }
})

// As on a machine with four cores.
vi.mock('node:os', async (importOriginal) => ({
  ...(await importOriginal<typeof import('node:os')>()),
  availableParallelism: () => 4,
}))

beforeEach(() => {
  checkers.started.length = 0
  checkers.processes.length = 0
  checkers.script = undefined
})

/** The processes that have not ended. */
const processes = () =>
  checkers.processes.filter(({ exitCode, signalCode }) => exitCode === null && signalCode === null)

/** Waits until there are so many processes. */
const hasProcesses = (count: number) =>
  vi.waitFor(() => expect(processes().length).toBe(count), WAIT)

function createProject(files?: Record<string, string>): TypeCheckProject {
  const project = createFiles(files)
  // Before its directory is removed, which fails if something is written there then.
  onTestFinished(() => hasProcesses(0), TIMEOUT)
  return project
}

/** What is said of the errors of a project. */
const summary = ({ tsconfig }: TypeCheckProject, counts: string) =>
  `Type checking ${relative(process.cwd(), tsconfig)}: ${counts}.`

/** A project that the fake type checker checks. */
interface FakeProject extends TypeCheckProject {
  /** Says how checks end from now on, see the script. */
  setResult: (result: object) => void
  /** What each check was told. */
  checks: () => {
    options?: object
    changes: { changed?: string[]; isIncomplete?: boolean }[]
  }[]
}

const ERROR = { errorCount: 1, text: 'src/app.ts:1:1 - error TS1: Wrong' }

function createFakeProject(result: object = {}): FakeProject {
  checkers.script = FAKE
  const project = createProject()
  const setResult = (result: object) => project.write('check.json', JSON.stringify(result))
  setResult(result)
  return {
    ...project,
    setResult,
    checks: () => {
      if (!existsSync(project.path('checks.txt'))) return []
      const lines = readFileSync(project.path('checks.txt'), 'utf8').trim().split('\n')
      return lines.map((line) => JSON.parse(line))
    },
  }
}

/** A logger that keeps what is about types. */
function createLog() {
  const log: string[] = []
  const logger = createLogger('silent')
  for (const type of ['info', 'warn', 'error'] as const) {
    logger[type] = (message) => {
      if (message.includes('Type checking') || message.includes('type checker')) {
        log.push(`${type}: ${message}`)
      }
    }
  }
  return { log, logger }
}

const external = [/^@angular\//]

function plugins({ tsconfig, root }: TypeCheckProject, options: PluginOptions = {}) {
  return angular({ typeCheck: true, tsconfig, workspaceRoot: root, zoneless: true, ...options })
}

function buildConfig(project: TypeCheckProject, options?: PluginOptions) {
  const { log, logger } = createLog()
  return {
    log,
    config: {
      root: project.root,
      configFile: false,
      logLevel: 'silent',
      customLogger: logger,
      plugins: [plugins(project, options)],
      build: { minify: false, rolldownOptions: { input: project.path('src/app.ts'), external } },
    } satisfies InlineConfig,
  }
}

/** A project whose `environment.ts` can be replaced with an `environment.prod.ts`. */
function createProjectWithEnvironment() {
  const project = createProject({
    'src/environment.ts': "export const environment = { user: 'Ada' }",
  })
  project.edit('src/app.ts', 'import', "import { environment } from './environment'\nimport")
  project.edit('src/app.ts', "signal('Ada')", 'signal(environment.user)')
  const fileReplacements = [{ replace: 'src/environment.ts', with: 'src/environment.prod.ts' }]
  return { project, fileReplacements }
}

const hooksOf = (options: PluginOptions) =>
  angular(options).find(({ name }) => name === '@oxc-angular/vite-type-check')

describe('without a check', () => {
  // The first test of this file.
  it('is not there if the option is off', async () => {
    const project = createProject()
    project.edit('src/app.html', 'user()', 'count')
    const { config } = buildConfig(project, { typeCheck: undefined })
    expect(hooksOf({})).toBeUndefined()
    await build(config)
    expect(checkers.isLoaded).toBe(false)
  })

  it('does not check in Vitest and `vite preview`', () => {
    const apply = hooksOf({ typeCheck: true })!.apply as Extract<Plugin['apply'], Function>
    const env = { command: 'serve', mode: 'test' } as const
    expect(apply({ plugins: [] }, env)).toBe(true)
    expect(apply({ plugins: [[{ name: 'vitest' }]] }, env)).toBe(false)
    expect(apply({ plugins: [] }, { ...env, isPreview: true })).toBe(false)
  })
})

describe('build', () => {
  // Of builds that import it first at the same time, some would get the original.
  beforeAll(() => import('../vite-plugin/utils/type-check-process.js'))

  it('fails for an error in a template and writes nothing', async () => {
    const project = createProject({ 'dist/old.txt': '' })
    project.edit('src/app.html', 'user()', 'count')
    const { config, log } = buildConfig(project)
    await expect(build(config)).rejects.toThrow(
      `${summary(project, '1 error')}\n\nsrc/app.html:2:12 - error TS2322: `,
    )
    expect(existsSync(project.path('dist/old.txt'))).toBe(true)

    project.edit('src/app.html', 'count', 'user()')
    log.length = 0
    await build(config)
    expect(existsSync(project.path('dist/old.txt'))).toBe(false)
    expect(log).toEqual([])
    expect(checkers.started).toHaveLength(2)
    await hasProcesses(0)
  })

  it('checks the files that replace others', async () => {
    const { project, fileReplacements } = createProjectWithEnvironment()
    project.write('src/environment.prod.ts', 'export const environment = { user: undefined }')
    await build(buildConfig(project).config)
    await expect(build(buildConfig(project, { fileReplacements }).config)).rejects.toThrow(
      /1 error\.\n\nsrc\/app\.html:2:12 - error TS2322: Type 'undefined' is not assignable to type 'string'/,
    )
  })

  // The browser compiles the templates then, and `ngc` does not check them either.
  it('checks the templates as `templateTransform` returns them', async () => {
    const project = createProject()
    project.edit('src/app.html', 'user()', 'NAME')
    const templateTransform = vi.fn((text: string, _file: string) => text.replace('NAME', 'user()'))
    const { config, log } = buildConfig(project, { templateTransform })
    await build(config)
    expect(log).toEqual([])
    // As for the output.
    const files = templateTransform.mock.calls.map(([, file]) => file)
    expect(files).toEqual([1, 2].map(() => normalize(project.path('src/app.html'))))

    project.edit('src/app.html', 'NAME', 'NAME + nobody')
    await expect(build(config)).rejects.toThrow('src/app.html:2:28 - error TS2339: ')
  })

  it('checks for each `templateTransform`', async () => {
    const project = createProject()
    const builds = ['user()', 'nobody'].map((name) => {
      const templateTransform = (text: string) => text.replace('user()', name)
      return build(buildConfig(project, { templateTransform }).config)
    })
    await expect(builds[1]).rejects.toThrow('src/app.html:2:19 - error TS2339: ')
    await builds[0]
    expect(checkers.started).toHaveLength(2)
  })

  it('checks only the code with `jit`', async () => {
    const project = createProject()
    project.edit('src/app.html', 'user()', 'nobody')
    const run = () => build(buildConfig(project, { jit: true }).config)
    await run()
    project.edit('src/app.ts', 'count = 1', "count: number = '1'")
    await expect(run()).rejects.toThrow(/1 error\.\n\nsrc\/app\.ts:11:12 - error TS2322: /)
  })

  /** `config` for a client and a server. */
  const withServer = (project: TypeCheckProject, config: InlineConfig, isParallel: boolean) =>
    ({
      ...config,
      builder: isParallel
        ? {
            buildApp: async (builder) => {
              await Promise.all(Object.values(builder.environments).map((it) => builder.build(it)))
            },
          }
        : {},
      environments: {
        client: { build: { outDir: 'dist/client' } },
        ssr: { build: { outDir: 'dist/server' } },
      },
    }) satisfies InlineConfig

  it.each([false, true])('checks once for all environments (parallel: %s)', async (isParallel) => {
    const warning = 'src/app.ts:1:1 - warning NG1: Strange'
    const project = createFakeProject({ warningCount: 1, text: warning })
    const { config, log } = buildConfig(project)
    const builder = await createBuilder(withServer(project, config, isParallel))
    await builder.buildApp()
    expect(existsSync(project.path('dist/server'))).toBe(true)
    expect(log).toEqual([expect.stringContaining(`${summary(project, '1 warning')}\n\n${warning}`)])
    expect(project.checks()).toHaveLength(1)
  })

  // Vite loads the config file again for each environment, so each has another function.
  it('checks once for all environments with `templateTransform`', async () => {
    const project = createProject({ 'vite.config.mjs': 'export default () => loadConfig()' })
    vi.stubGlobal('loadConfig', () => {
      const { config } = buildConfig(project, { templateTransform: (text) => text })
      return withServer(project, { ...config, configFile: undefined }, false)
    })
    onTestFinished(() => void vi.unstubAllGlobals())
    const builder = await createBuilder({ configFile: project.path('vite.config.mjs') })
    await builder.buildApp()
    expect(existsSync(project.path('dist/server'))).toBe(true)
    expect(checkers.started).toHaveLength(1)
  })

  // Who waits for all of them at once, as tsdown does for its formats, shows one of the errors.
  it('has the errors in each build that fails', async () => {
    const project = createFakeProject(ERROR)
    const { config } = buildConfig(project)
    let results: PromiseSettledResult<unknown>[] = []
    let checks = 0
    const builder = await createBuilder({
      ...withServer(project, config, true),
      builder: {
        buildApp: async (builder) => {
          const builds = Object.values(builder.environments).map((it) => builder.build(it))
          results = await Promise.allSettled(builds)
          // Vite builds all of them again if none could be built.
          checks = project.checks().length
        },
      },
    })
    await expect(builder.buildApp()).rejects.toThrow(ERROR.text)
    const failed = {
      status: 'rejected',
      reason: expect.objectContaining({ message: expect.stringContaining(ERROR.text) }),
    }
    expect(results).toEqual([failed, failed])
    expect(checks).toBe(1)
  })

  it('checks again if a builder builds again', async () => {
    const project = createFakeProject(ERROR)
    const { config } = buildConfig(project)
    const builder = await createBuilder({
      ...withServer(project, config, false),
      builder: {
        buildApp: async (builder) => {
          for (const it of Object.values(builder.environments)) await builder.build(it)
        },
      },
    })
    await expect(builder.buildApp()).rejects.toThrow(ERROR.text)
    project.setResult({})
    // Its first build, as the one of the client has failed.
    await builder.build(builder.environments['ssr']!)
    expect(project.checks()).toHaveLength(2)
    await builder.buildApp()
    project.setResult(ERROR)
    await expect(builder.buildApp()).rejects.toThrow(ERROR.text)
    project.setResult({})
    await builder.buildApp()
    expect(project.checks()).toHaveLength(5)
  })

  it('checks again for another environment after a build that failed', async () => {
    const project = createFakeProject()
    const { config } = buildConfig(project)
    let isWrong = true
    const failing: Plugin = {
      name: 'failing',
      buildStart: {
        order: 'post',
        sequential: true,
        async handler() {
          if (!isWrong) return
          // When the check is done.
          await vi.waitFor(() => expect(project.checks()).toHaveLength(1), WAIT)
          await hasProcesses(0)
          throw new Error('Not now')
        },
      },
    }
    const builder = await createBuilder({
      ...withServer(project, config, false),
      plugins: [config.plugins, failing],
    })
    await expect(builder.buildApp()).rejects.toThrow('Not now')
    isWrong = false
    await builder.build(builder.environments['ssr']!)
    expect(project.checks()).toHaveLength(2)
  })

  // The files can be right by then, and the check of that build still runs with the wrong ones.
  it.each(['transform', 'buildEnd'])(
    'checks again after a build that failed in `%s`',
    async (hook) => {
      const project = createFakeProject({ wait: true })
      const { config } = buildConfig(project)
      const failing: Plugin = {
        name: 'failing',
        [hook]() {
          throw new Error('Not now')
        },
      }
      const failed = build({ ...config, plugins: [failing, config.plugins] })
      await expect(failed).rejects.toThrow('Not now')
      const built = build(buildConfig(project).config)
      // Another check, and nobody needs the first one any more.
      const areRunning = () => checkers.started.map(({ pid }) => pid !== undefined)
      await vi.waitFor(() => expect(areRunning()).toEqual([false, true]), WAIT)
      project.setResult({})
      await built
    },
  )

  it('does not start the checks of builds that have failed', async () => {
    const others = [createFakeProject({ wait: true }), createFakeProject({ wait: true })]
    const builds = others.map((project) => build(buildConfig(project).config))
    // No other check can run now.
    await vi.waitFor(() => {
      for (const project of others) expect(project.checks()).toHaveLength(1)
    }, WAIT)
    const project = createFakeProject()
    const failing: Plugin = {
      name: 'failing',
      transform() {
        throw new Error('Not now')
      },
    }
    for (let i = 0; i < 3; i++) {
      const { config } = buildConfig(project)
      const failed = build({ ...config, plugins: [failing, config.plugins] })
      await expect(failed).rejects.toThrow('Not now')
    }
    const built = build(buildConfig(project).config)
    for (const project of others) project.setResult({})
    await Promise.all([...builds, built])
    await hasProcesses(0)
    expect(project.checks()).toHaveLength(1)
  })

  it('goes on with the check of a build that failed if another build needs it', async () => {
    const project = createFakeProject({ wait: true })
    /** Starts a build, and returns when it has a check. */
    const start = async (transform?: () => Promise<undefined>) => {
      const onStart = vi.fn()
      const own: Plugin = {
        name: 'own',
        buildStart: { order: 'post', sequential: true, handler: () => void onStart() },
        transform,
      }
      const { config } = buildConfig(project)
      const built = build({ ...config, plugins: [config.plugins, own] })
      built.catch(() => {})
      await vi.waitFor(() => expect(onStart).toHaveBeenCalled(), WAIT)
      return { built }
    }
    let fail: (error: Error) => void
    const failure = new Promise<undefined>((_, reject) => (fail = reject))
    failure.catch(() => {})
    const failing = await start(() => failure)
    const other = await start()
    fail!(new Error('Not now'))
    await expect(failing.built).rejects.toThrow('Not now')

    const next = await start()
    await hasProcesses(2)
    process.kill(processes()[0]!.pid!, 'SIGKILL')
    await expect(other.built).rejects.toThrow('The type checker ')
    // This one has the check of the last build, though another one has ended since.
    const last = await start()
    project.setResult({})
    await Promise.all([next.built, last.built])
    expect(checkers.started).toHaveLength(2)
  })

  it('checks once for all formats of a library', async () => {
    const project = createFakeProject()
    const { config } = buildConfig(project)
    const lib = { entry: project.path('src/app.ts'), formats: ['es', 'cjs'], fileName: 'lib' }
    await build({
      ...config,
      build: { ...config.build, rolldownOptions: { external }, lib: lib as never },
    })
    expect(project.checks()).toHaveLength(1)
  })

  it('checks once for each build of Rolldown', async () => {
    const project = createFakeProject()
    const options = {
      input: project.path('src/app.ts'),
      cwd: project.root,
      external,
      plugins: plugins(project, { tsconfig: undefined, workspaceRoot: undefined }),
    }
    const run = async () => {
      const bundle = await rolldown(options)
      try {
        await bundle.write({ dir: project.path('dist/es') })
        await bundle.write({ dir: project.path('dist/cjs'), format: 'cjs' })
      } finally {
        await bundle.close()
      }
    }
    await run()
    expect(project.checks()).toHaveLength(1)
    project.setResult(ERROR)
    await expect(run()).rejects.toThrow(ERROR.text)
    expect(project.checks()).toHaveLength(2)
  })

  // As tsdown does for its formats.
  it('checks once for builds of Rolldown at the same time', async () => {
    const project = createFakeProject({ wait: true })
    let started = 0
    const counter: Plugin = {
      name: 'counter',
      buildStart: {
        order: 'post',
        sequential: true,
        handler() {
          started++
        },
      },
    }
    const run = async (format: 'es' | 'cjs') => {
      const own = [plugins(project), counter]
      const input = project.path('src/app.ts')
      const bundle = await rolldown({ input, cwd: project.root, external, plugins: own })
      await bundle.write({ dir: project.path(`dist/${format}`), format })
      await bundle.close()
    }
    const builds = [run('es'), run('cjs')]
    await vi.waitFor(() => expect(started).toBe(2), WAIT)
    project.setResult({})
    await Promise.all(builds)
    expect(project.checks()).toHaveLength(1)
  })

  it('does not check for a worker', async () => {
    const project = createFakeProject()
    project.write('src/some.worker.ts', 'postMessage(1)')
    project.write('src/main.ts', "new Worker(new URL('./some.worker.ts', import.meta.url))")
    const { config } = buildConfig(project)
    // With another tsconfig, or the build of the worker could have the check of the app.
    const worker = plugins(project, { tsconfig: project.path('tsconfig.worker.json') })
    project.write('tsconfig.worker.json', '{}')
    await build({
      ...config,
      worker: { format: 'es', plugins: () => [worker] },
      build: { ...config.build, rolldownOptions: { input: project.path('src/main.ts') } },
    })
    expect(project.checks()).toHaveLength(1)
  })

  it('checks after plugins have generated sources', async () => {
    const project = createProject()
    project.edit('src/app.ts', 'count = 1', 'count = VALUE')
    project.edit('src/app.ts', 'import', "import { VALUE } from './generated'\nimport")
    const { config } = buildConfig(project)
    const generator: Plugin = {
      name: 'generator',
      async buildStart() {
        // A check that has started already misses the file.
        await vi.dynamicImportSettled()
        await Promise.all(checkers.started.map((checker) => checker.check()))
        project.write('src/generated.ts', 'export const VALUE = 1')
      },
    }
    await build({ ...config, plugins: [config.plugins, generator] })
    expect(checkers.started).toHaveLength(1)
  })

  it('fails with a compile error at once', async () => {
    const project = createFakeProject({ wait: true })
    project.write('src/app.html', '</h1>')
    const { config } = buildConfig(project)
    await expect(build(config)).rejects.toThrow(/NG5002(?![^]*Type checking)/)
    // For the process, which would wait on.
    project.setResult({})
    await hasProcesses(0)
  })

  it('fails if the type checker crashes', async () => {
    const { config } = buildConfig(createFakeProject({ crash: true }))
    await expect(build(config)).rejects.toThrow(
      /The type checker crashed \(exit code 134\)\.\nthread panicked at the disco/,
    )
  })

  it('checks a library with the tsconfig that `ng generate library` writes', async () => {
    const project = createProject()
    const options = '"declaration": true, "declarationMap": true, "inlineSources": true,'
    project.edit('tsconfig.json', '"target"', `${options} "target"`)
    const { config } = buildConfig(project, { compilationMode: 'partial' })
    await build(config)
    project.edit('src/app.html', 'user()', 'missing')
    await expect(build(config)).rejects.toThrow(/Type checking .*: 1 error[^]*TS2339/)
  })

  describe('with a tsconfig that only has references', () => {
    const app = '{ "path": "./tsconfig.app.json" }'
    const messageOf = async (files: Record<string, string>) => {
      const project = createProject({
        'tsconfig.app.json': '{ "extends": "./tsconfig.json" }',
        ...files,
      })
      project.edit('src/app.html', 'user()', 'missing')
      const { config } = buildConfig(project, { tsconfig: project.path('tsconfig.root.json') })
      return build(config).then(
        () => '',
        (error: Error) => error.message,
      )
    }

    it.each([
      [
        'of `ng new`',
        `{ "files": [], "references": [${app}, { "path": "./tsconfig.spec.json" }] }`,
      ],
      [
        'of Nx',
        `{ "extends": "./tsconfig.json", "files": [], "include": [], "references": [${app}] }`,
      ],
    ])('checks the app of the one %s', async (_, root) => {
      const message = await messageOf({ 'tsconfig.root.json': root })
      expect(message).toMatch(/Type checking .*tsconfig\.app\.json: 1 error[^]*TS2339/)
    })

    it.each([
      [
        'has none for an app',
        '{ "files": [], "references": [{ "path": "./tsconfig.spec.json" }] }',
      ],
      ['has a missing one', '{ "files": [], "references": [{ "path": "./a/tsconfig.app.json" }] }'],
      [
        'has two apps',
        `{ "files": [], "references": [${app}, { "path": "./b/tsconfig.app.json" }] }`,
      ],
    ])('fails if it %s', async (_, root) => {
      const message = await messageOf({ 'tsconfig.root.json': root, 'b/tsconfig.app.json': '{}' })
      expect(message).toContain('tsconfig.root.json has no files. Set the `tsconfig`')
    })

    it('checks its own files if it includes some', async () => {
      const base = '{ "extends": "./tsconfig.json", "include": ["src"] }'
      const root = `{ "extends": "./tsconfig.base.json", "files": [], "references": [${app}] }`
      const message = await messageOf({ 'tsconfig.root.json': root, 'tsconfig.base.json': base })
      expect(message).toMatch(/Type checking .*tsconfig\.root\.json: 1 error[^]*TS2339/)
    })
  })

  it('fails if there is no tsconfig', async () => {
    const project = createProject()
    project.remove('tsconfig.json')
    const { config } = buildConfig(project, { tsconfig: undefined })
    await expect(build(config)).rejects.toThrow(
      'tsconfig.json does not exist. Set the `tsconfig` option to ',
    )
  })

  it('checks only some of many projects at the same time', async () => {
    const projects = Array.from({ length: 5 }, () => createFakeProject({ wait: true }))
    const builds = projects.map((project) => build(buildConfig(project).config))
    const checked = () => projects.filter((project) => project.checks().length > 0)
    const isDone = new Set<TypeCheckProject>()
    let most = 0
    while (isDone.size < projects.length) {
      const next = await vi.waitFor(() => {
        most = Math.max(most, checkers.started.filter(({ pid }) => pid !== undefined).length)
        const next = checked().find((project) => !isDone.has(project))
        expect(next).toBeDefined()
        return next!
      }, WAIT)
      isDone.add(next)
      next.setResult({})
    }
    await Promise.all(builds)
    expect(most).toBeLessThanOrEqual(2)
    await hasProcesses(0)
  })
})

describe('build that watches', () => {
  /**
   * For a test of the first round. On macOS, a watcher can tell of what was written just before it
   * began, and another round follows.
   */
  const FIRST_ROUND = { exclude: [/./] }

  /** Closes the watcher after the test, and tells how its rounds end. */
  function follow(watcher: Rolldown.RolldownWatcher, project?: TypeCheckProject) {
    onTestFinished(() => watcher.close())
    let last: string | undefined
    watcher.on('event', (event) => {
      if (event.code === 'ERROR') last = event.error.message
      if (event.code === 'BUNDLE_END') last = 'no error'
    })
    /**
     * Waits for something. On macOS, a watcher misses an edit from when it starts to watch other
     * files, so `edited` is written again then.
     */
    const until = async (check: () => void, edited?: string) => {
      const again = setInterval(() => {
        if (edited) project!.write(edited, readFileSync(project!.path(edited), 'utf8'))
      }, WAIT / 6)
      try {
        await vi.waitFor(check, WAIT)
      } finally {
        clearInterval(again)
      }
    }
    return {
      until,
      /** Waits until the last round has ended without an error, or with this one. */
      ends: (error = 'no error', edited?: string) =>
        until(() => expect(last).toContain(error), edited),
    }
  }

  it('fails a round with an error, also of a file that only has types', async () => {
    // The root of Vite is `src`.
    const project = createProject({ 'types/name.ts': 'export type Name = string' })
    project.edit('src/app.ts', 'import', "import type { Name } from '../types/name'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    const { config, log } = buildConfig(project)
    const watcher = (await build({
      ...config,
      root: project.path('src'),
      build: { ...config.build, outDir: '../dist', emptyOutDir: true, watch: {} },
    })) as Rolldown.RolldownWatcher
    const { ends } = follow(watcher, project)
    await ends()
    expect(log).toEqual([])

    project.write('types/name.ts', 'export type Name = number')
    await ends('src/app.ts:11:32 - error TS2345: ', 'types/name.ts')
    project.write('dist/last.txt', '')
    project.edit('src/app.html', 'user()', 'nobody')
    project.write('types/name.ts', 'export type Name = string')
    await ends('src/app.html:2:19 - error TS2339: ', 'types/name.ts')
    expect(existsSync(project.path('dist/last.txt'))).toBe(true)
    project.edit('src/app.html', 'nobody', 'user()')
    await ends('no error', 'src/app.html')
    expect(existsSync(project.path('dist/last.txt'))).toBe(false)

    expect(checkers.started).toHaveLength(1)
    expect(processes()).toHaveLength(1)
    await watcher.close()
    await hasProcesses(0)
  })

  // As in a directory that a container shares with its host.
  it('notices a file that only has types where the system tells of no change', async () => {
    const project = createProject({ 'src/name.ts': 'export type Name = string' })
    project.edit('src/app.ts', 'import', "import type { Name } from './name'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    const { config } = buildConfig(project)
    // Vite reads this one, and its types have only that of Rolldown, which it ignores.
    const watch: object = { chokidar: { usePolling: true } }
    const watcher = await build({ ...config, build: { ...config.build, watch } })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher)
    await ends()
    // The system tells of a change in the directory where it is made.
    project.write('node_modules/host/index.ts', '')
    linkSync(project.path('src/name.ts'), project.path('node_modules/host/name.ts'))
    project.write('node_modules/host/name.ts', 'export type Name = number')
    await ends('error TS2345: ')
    project.write('node_modules/host/name.ts', 'export type Name = string')
    await ends()
  })

  it('notices a file that only has types if the build only watches some files', async () => {
    const project = createProject({ 'src/name.ts': 'export type Name = string' })
    project.edit('src/app.ts', 'import', "import type { Name } from './name'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    const { config } = buildConfig(project)
    const watch = { include: /[\\/]src[\\/]/ }
    const watcher = await build({ ...config, build: { ...config.build, watch } })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    await ends()
    project.write('src/name.ts', 'export type Name = number')
    await ends('error TS2345: ', 'src/name.ts')
    project.write('src/name.ts', 'export type Name = string')
    await ends('no error', 'src/name.ts')
  })

  /** Starts a build of a project that uses a type of the library `lib/dist`. */
  async function watchWithLibrary(tsconfig: string) {
    const project = createProject({
      'src/tsconfig.json': '{ "extends": "../tsconfig.json", "include": ["."] }',
    })
    const build_ = (type: string) => {
      project.write('lib/dist/name.d.ts', `export type Name = ${type}`)
      project.write('lib/dist/index.d.ts', "export * from './name'")
    }
    build_('string')
    project.edit('src/app.ts', 'import', "import type { Name } from '../lib/dist'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    const { config } = buildConfig(project, { tsconfig: project.path(tsconfig) })
    const watcher = await build({ ...config, build: { ...config.build, watch: {} } })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    await ends()
    return { project, ends, build: build_ }
  }

  // Files outside of the directory of the tsconfig are followed in another way.
  it.each(['tsconfig.json', 'src/tsconfig.json'])(
    'notices a library that is deleted and built again: %s',
    async (tsconfig) => {
      const { project, ends, build } = await watchWithLibrary(tsconfig)
      const remove = () => rmSync(project.path('lib/dist'), { recursive: true, maxRetries: 5 })
      for (let i = 0; i < 2; i++) {
        remove()
        await ends("error TS2307: Cannot find module '../lib/dist'", 'src/app.ts')
        build('number')
        await ends('error TS2345: ')
        build('string')
        await ends('no error', 'lib/dist/name.d.ts')
      }
      remove()
      build('number')
      await ends('error TS2345: ', 'lib/dist/name.d.ts')
      build('string')
      await ends('no error', 'lib/dist/name.d.ts')
    },
  )

  it('notices a file that only the tsconfig names', async () => {
    const project = createProject()
    const { config } = buildConfig(project)
    const watcher = await build({ ...config, build: { ...config.build, watch: {} } })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    await ends()
    project.write('src/new/a.ts', 'export const a: string = 1')
    await ends('src/new/a.ts:1:14 - error TS2322: ')
    project.remove('src/new/a.ts')
    await ends()
  })

  it('has no round for the types that a plugin writes in each round', async () => {
    const project = createFakeProject({ files: ['src/app.ts', 'src/types.d.ts'] })
    let rounds = 0
    const generator: Plugin = {
      name: 'generator',
      buildStart: () => project.write('src/types.d.ts', `export type Round = ${++rounds}`),
    }
    const { config } = buildConfig(project)
    const watcher = await build({
      ...config,
      plugins: [generator, config.plugins],
      build: { ...config.build, watch: {} },
    })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    await ends()
    let edits = 0
    const edit = () => {
      project.write('src/app.html', `<h1>${++edits}</h1>`)
      expect(rounds).toBeGreaterThan(1)
    }
    // Again and again, as a watcher can begin late.
    await vi.waitFor(edit, { timeout: WAIT, interval: 1000 })
    await isTold(project, 'src/types.d.ts')
    // One can be for what was written before the watcher began.
    expect(rounds).toBeLessThanOrEqual(edits + 2)

    // But it has one if the types make a difference.
    project.setResult({ ...ERROR, files: ['src/app.ts', 'src/types.d.ts'] })
    project.write('src/types.d.ts', '')
    await ends(ERROR.text)
    expect(rounds).toBeLessThanOrEqual(edits + 4)
  })

  // As one that empties its directory first.
  it.each(['watchChange', 'buildStart', 'writeBundle'] as const)(
    'waits for the types that a plugin deletes and writes again in `%s`',
    async (hook) => {
      const project = createProject({ 'src/types/name.ts': 'export type Name = string' })
      project.edit('src/app.ts', 'import', "import type { Name } from './types/name'\nimport")
      project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
      let countChecks = () => 0
      /** How often it was checked without the types. */
      const checks: number[] = []
      const generator: Plugin = {
        name: 'generator',
        async [hook]() {
          const before = countChecks()
          rmSync(project.path('src/types'), { recursive: true, maxRetries: 5 })
          // More than it takes to notice that.
          await sleep(500)
          project.write('src/types/name.ts', 'export type Name = string')
          checks.push(countChecks() - before)
        },
      }
      const { config } = buildConfig(project)
      const watcher = (await build({
        ...config,
        plugins: [generator, config.plugins],
        build: { ...config.build, watch: {} },
      })) as Rolldown.RolldownWatcher
      const errors: string[] = []
      watcher.on('event', (event) => {
        if (event.code === 'ERROR') errors.push(event.error.message)
      })
      const { ends, until } = follow(watcher, project)
      await ends()
      const check = vi.spyOn(checkers.started[0]!, 'check')
      countChecks = () => check.mock.calls.length
      const first = checks.length
      project.edit('src/app.html', 'Hello', 'Hi')
      await until(() => expect(checks.length).toBeGreaterThan(first), 'src/app.html')
      project.edit('src/app.html', 'user()', 'nobody')
      await ends('src/app.html:2:19 - error TS2339: ', 'src/app.html')
      expect(errors.filter((message) => !message.includes('error TS2339: '))).toEqual([])
      expect(checks).toEqual(checks.map(() => 0))
    },
  )

  it('has few rounds for the types of a program that no plugin waits for', async () => {
    const project = createProject({ 'src/types/name.ts': 'export type Name = string' })
    project.edit('src/app.ts', 'import', "import type { Name } from './types/name'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    let rounds = 0
    const generator: Plugin = {
      name: 'generator',
      buildStart() {
        rounds++
      },
      closeBundle() {
        rmSync(project.path('src/types'), { recursive: true, force: true, maxRetries: 5 })
        setTimeout(() => project.write('src/types/name.ts', 'export type Name = string'), 300)
      },
    }
    const { config } = buildConfig(project)
    const watcher = await build({
      ...config,
      plugins: [generator, config.plugins],
      build: { ...config.build, watch: {} },
    })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    let last = -1
    const isQuiet = () => {
      const before = last
      last = rounds
      expect(rounds).toBe(before)
    }
    await vi.waitFor(isQuiet, { timeout: WAIT, interval: 2500 })
    // Without waits, these are more than three in a second, until one is late by chance.
    expect(rounds).toBeLessThan(15)
    await ends()
  })

  // Rolldown tells both of each change, and starts a round of those that have the file.
  it('goes on after a round that only one of the builds of Rolldown has', async () => {
    const project = createProject({
      'src/a.ts': "import type { Name } from './name'\nconst a: Name = 'Ada'\nconsole.log(a)",
      'src/b.ts': "console.log('b')",
      'src/name.ts': 'export type Name = string',
    })
    let errors = 0
    const rounds = { a: 0, b: 0 }
    const watcher = watch(
      (['a', 'b'] as const).map((name) => ({
        input: project.path(`src/${name}.ts`),
        cwd: project.root,
        external,
        onLog() {
          errors++
        },
        plugins: [
          {
            name: 'count',
            buildStart() {
              rounds[name]++
            },
          },
          plugins(project),
        ],
        output: { dir: `dist/${name}` },
      })),
    )
    const { until } = follow(watcher, project)
    await until(() => expect(rounds.b).toBe(1))
    await until(() => expect(rounds.b).toBeGreaterThan(1), 'src/b.ts')
    expect(errors).toBe(0)
    project.write('src/name.ts', 'export type Name = number')
    await until(() => expect(errors).toBeGreaterThan(1), 'src/name.ts')
  })

  it('checks a template that is edited as `templateTransform` returns it', async () => {
    const project = createProject()
    const templateTransform = (text: string) => text.replace('NAME', 'user()')
    const { config } = buildConfig(project, { templateTransform })
    const watcher = await build({ ...config, build: { ...config.build, watch: {} } })
    const { ends } = follow(watcher as Rolldown.RolldownWatcher, project)
    await ends()
    project.edit('src/app.html', 'user()', 'NAME + nobody')
    await ends('src/app.html:2:28 - error TS2339: ', 'src/app.html')
    project.edit('src/app.html', 'NAME + nobody', 'NAME')
    await ends('no error', 'src/app.html')
  })

  it('fails a round with a compile error, whatever the check says', async () => {
    const project = createFakeProject({ crash: true })
    project.write('src/app.html', '</h1>')
    const { config } = buildConfig(project)
    const watcher = await build({ ...config, build: { ...config.build, watch: FIRST_ROUND } })
    await follow(watcher as Rolldown.RolldownWatcher).ends('NG5002')
    // Vitest fails if nobody has waited for the crash.
    await vi.waitFor(() => expect(project.checks()).toHaveLength(1), WAIT)
    await hasProcesses(0)
  })

  /** Watches with a client and a server, whose first rounds end like this. */
  async function watchTwice(
    project: TypeCheckProject,
    watch: { exclude?: RegExp[] },
    end = summary(project, '1 error'),
    [client, server] = ['src/app.ts', 'src/app.ts'],
  ) {
    const { config, log } = buildConfig(project)
    const watchers: Rolldown.RolldownWatcher[] = []
    const buildOf = (file: string, outDir: string) => ({
      build: { outDir, rolldownOptions: { input: project.path(file) } },
    })
    const builder = await createBuilder({
      ...config,
      builder: {},
      build: { ...config.build, watch },
      environments: {
        client: buildOf(client!, 'dist/client'),
        ssr: buildOf(server!, 'dist/server'),
      },
    })
    for (const environment of Object.values(builder.environments)) {
      watchers.push((await builder.build(environment)) as Rolldown.RolldownWatcher)
    }
    const all = watchers.map((watcher) => follow(watcher, project))
    await Promise.all(all.map(({ ends }) => ends(end)))
    return { log, watchers, all }
  }

  it('checks once for all environments in a round', async () => {
    const project = createFakeProject(ERROR)
    const { log } = await watchTwice(project, FIRST_ROUND)
    // On macOS, another one can follow for what was written before the watcher began.
    expect(project.checks().filter(({ changes }) => changes.length === 0)).toHaveLength(1)
    expect(log.filter((message) => message.includes(ERROR.text))).toHaveLength(1)
    expect(log.filter((message) => message.includes('See the other build.'))).toHaveLength(1)
  })

  it('has a round for each environment, also if only one has the file with the error', async () => {
    const project = createProject({
      'src/shared.ts': "export const name = 'Ada'\nexport const greet = (name: string) => name",
      'src/client.ts': "import { name } from './shared'\nimport './app'\nconsole.log(name)",
      'src/server.ts':
        "import { greet } from './shared'\nimport './app'\nconsole.log(greet('Ada'))",
    })
    const { all } = await watchTwice(project, {}, 'no error', ['src/client.ts', 'src/server.ts'])
    const end = (error?: string, edited?: string) =>
      Promise.all(all.map(({ ends }) => ends(error, edited)))
    project.edit('src/shared.ts', '(name: string)', '(name: string, count: number)')
    await end(summary(project, '1 error'), 'src/shared.ts')
    project.edit('src/server.ts', "greet('Ada')", "greet('Ada', 1)")
    await end('no error', 'src/server.ts')
  })

  it('goes on if the build of another environment ends', async () => {
    const project = createFakeProject(ERROR)
    const { watchers, all } = await watchTwice(project, {})
    await watchers[0]!.close()
    project.setResult({})
    project.edit('src/app.html', 'Hello', 'Hi')
    await all[1]!.ends('no error', 'src/app.html')
    expect(checkers.started).toHaveLength(1)
    await watchers[1]!.close()
    await hasProcesses(0)
  })

  it('checks if it watches again', async () => {
    const project = createFakeProject()
    const { config } = buildConfig(project)
    const options = { ...config, builder: {}, build: { ...config.build, watch: {} } }
    const builder = await createBuilder(options)
    const other = await createBuilder({ ...options, plugins: [plugins(project)] })
    for (const it of [builder, builder, other]) {
      const watcher = (await it.build(it.environments.client!)) as Rolldown.RolldownWatcher
      await follow(watcher).ends()
      await watcher.close()
      await hasProcesses(0)
    }
    expect(checkers.started).toHaveLength(3)
  })

  /** Waits until the checker was told that `file` changed. Returns all that it was told of. */
  const isTold = (project: FakeProject, file: string) =>
    vi.waitFor(() => {
      const changes = project.checks().flatMap(({ changes }) => changes)
      const files = changes.flatMap(({ changed = [] }) => changed)
      const names = files.map((path) => relative(project.root, path).replaceAll('\\', '/'))
      expect(names).toContain(file)
      return names
    }, WAIT)

  // The sources can be in the output directory too.
  it.each([
    ['Vite', { outDir: 'dist' }, 'dist'],
    ['Vite', { outDir: 'other' }, 'dist'],
    ['Vite', { outDir: '.', emptyOutDir: false }, '.'],
    ['Vite', { outDir: 'src', emptyOutDir: false }, 'src'],
    ['Rolldown', { dir: 'dist' }, 'dist'],
    ['Rolldown', { file: 'dist/app.js' }, 'dist'],
    ['Rolldown', { file: 'app.js' }, '.'],
  ])('follows the sources, not the output of %s: %o', async (bundler, output, directory) => {
    const project = createFakeProject()
    const { config } = buildConfig(project)
    const watcher =
      bundler === 'Vite'
        ? await build({
            ...config,
            build: { ...config.build, ...output, watch: {} },
            // Another build of the app can write there at the same time.
            environments: { ssr: { build: { outDir: 'dist' } } },
          })
        : watch({
            input: config.build.rolldownOptions.input,
            cwd: project.root,
            external,
            plugins: config.plugins,
            output: output as OutputOptions,
          })
    await follow(watcher as Rolldown.RolldownWatcher).ends()
    const written = ['app.d.ts', 'app.js'].map((file) => join(directory, file))
    for (const file of written) project.write(file, '')
    project.write('src/types.ts', '')
    const files = await isTold(project, 'src/types.ts')
    expect(files.filter((file) => written.includes(normalize(file)))).toEqual([])
  })

  // tsdown empties its output before each build.
  it.each([
    [ERROR.text, ERROR],
    ['The type checker crashed', { crash: true }],
  ])('writes the output outside of Vite: %s', async (message, result) => {
    const project = createFakeProject(result)
    const warnings: string[] = []
    const watcher = watch({
      input: project.path('src/app.ts'),
      cwd: project.root,
      external,
      onLog: (level, { message }) => void warnings.push(`${level}: ${message}`),
      plugins: plugins(project),
      output: { dir: 'dist' },
      watch: FIRST_ROUND,
    })
    await follow(watcher).ends()
    expect(existsSync(project.path('dist/app.js'))).toBe(true)
    expect(warnings).toEqual([expect.stringMatching(/^warn: /)])
    expect(warnings[0]).toContain(message)
  })
})

describe('dev server', () => {
  /** Starts a server for `project`. Changes of files are only what `change` says. */
  async function start(
    project: TypeCheckProject,
    options: PluginOptions = {},
    config: InlineConfig = {},
  ) {
    const http = createHttpServer()
    onTestFinished(() => void http.close())
    await new Promise<void>((resolve) => http.listen(0, '127.0.0.1', resolve))
    const { log, logger } = createLog()
    const server = await createServer({
      root: project.root,
      configFile: false,
      customLogger: logger,
      optimizeDeps: { noDiscovery: true },
      plugins: [plugins(project, options)],
      ...config,
      server: {
        middlewareMode: true,
        ws: { server: http },
        preTransformRequests: false,
        watch: { ignored: ['**'] },
        ...config.server,
      },
    })
    onTestFinished(() => server.close())
    server.ws.on('test:ping', (_, client) => client.send('test:pong'))
    const { port } = http.address() as AddressInfo
    return {
      server,
      log,
      /** What Vite does first for an event of its watcher. */
      change: (file: string, event: 'create' | 'update' | 'delete' = 'update') =>
        server.environments.client.pluginContainer.watchChange(project.path(file), { event }),
      open: () => openPage(server, port),
    }
  }

  /** The connection of a page. */
  async function openPage({ config }: ViteDevServer, port: number) {
    const url = `ws://127.0.0.1:${port}/?token=${config.webSocketToken}`
    const socket = new WebSocket(url, 'vite-hmr')
    onTestFinished(() => socket.close())
    const received: unknown[] = []
    const pongs: (() => void)[] = []
    socket.addEventListener('message', ({ data }) => {
      const { event, data: error } = JSON.parse(String(data))
      if (event === 'angular:type-errors') received.push(error)
      if (event === 'test:pong') pongs.shift()!()
    })
    await new Promise((resolve, reject) => {
      socket.addEventListener('open', resolve)
      socket.addEventListener('error', reject)
    })
    const send = (event: string) => socket.send(JSON.stringify({ type: 'custom', event }))
    send('angular:type-errors')
    return {
      received,
      /** Waits until this is the last that the page was told. */
      shows: (error: unknown) =>
        vi.waitFor(() => {
          expect(received).not.toEqual([])
          expect(received.at(-1)).toEqual(error)
        }, WAIT),
      /** Whether the server knows what to show, and not that another check follows. */
      async isAnswered() {
        const { length } = received
        send('angular:type-errors')
        await new Promise<void>((resolve) => {
          pongs.push(resolve)
          send('test:ping')
        })
        return received.length > length
      },
    }
  }

  const logs = (log: string[], expected: unknown[]) =>
    vi.waitFor(() => expect(log).toEqual(expected), WAIT)

  it('tells the errors in the terminal and to the page, and when there are none', async () => {
    const project = createProject()
    const { server, log, open } = await start(project)
    const page = await open()
    await page.shows(null)
    expect(log).toEqual([])

    const edit = (file: string, from: string, to: string) => {
      project.edit(file, from, to)
      server.watcher.emit('change', project.path(file))
    }
    edit('src/app.html', 'user()', 'count')
    const text = expect.stringMatching(
      /^error: \[@oxc-angular\/vite\] .*: 1 error\.\n\nsrc\/app\.html:2:12 - error TS2322: /,
    )
    await logs(log, [text])
    const file = project.path('src/app.html')
    await page.shows({
      plugin: '@oxc-angular/vite',
      message: expect.stringMatching(/^TS2322: /),
      loc: { file: normalize(file), line: 2, column: 12 },
      frame: expect.stringMatching(/2 {2}\| {2}<app-user \[name\]="count" \/>\r?\n {3}\| {13}\^/),
      stack: '',
    })
    // One that comes later.
    await (await open()).shows(page.received.at(-1))

    edit('src/app.html', 'Hello', '{{ nobody }}')
    await vi.waitFor(() => expect(log.at(-1)).toContain(summary(project, '2 errors')), WAIT)
    const others = `1 other error:\n${normalize(file)}:2:12\n    TS2322: `
    await page.shows(expect.objectContaining({ stack: expect.stringContaining(others) }))

    log.length = 0
    edit('src/app.html', '{{ nobody }}', 'Hello')
    edit('src/app.html', 'count', 'user()')
    await logs(log, [`info: [@oxc-angular/vite] ${summary(project, 'no errors')}`])
    await page.shows(null)
    expect(checkers.started).toHaveLength(1)
  })

  it('checks the templates as `templateTransform` returns them', async () => {
    const project = createProject()
    project.edit('src/app.html', 'user()', 'NAME')
    const templateTransform = (text: string) => `<!-- new -->\n${text.replace('NAME', 'user()')}`
    const { log, open, change } = await start(project, { templateTransform })
    const page = await open()
    await page.shows(null)
    expect(log).toEqual([])
    project.edit('src/app.html', 'NAME', 'NAME + nobody')
    await change('src/app.html')
    // The place is that in the text that is checked.
    await page.shows(
      expect.objectContaining({
        loc: { file: normalize(project.path('src/app.html')), line: 3, column: 28 },
        frame: expect.stringContaining('user() + nobody'),
      }),
    )
    // Also if it returns what is in the file.
    project.write('src/app.html', '<app-user [name]="user()" />')
    await change('src/app.html')
    await page.shows(null)
  })

  /** What the page is told if this is why there was no check. */
  const failed = (message: string) => ({
    plugin: '@oxc-angular/vite',
    message: expect.stringContaining(message),
    stack: '',
  })

  it('does not wait for the check', async () => {
    const project = createFakeProject({ wait: true })
    const { server, log, open } = await start(project)
    const { code } = (await server.transformRequest('/src/app.ts'))!
    expect(code).toContain('ɵɵdefineComponent')
    await vi.waitFor(() => expect(project.checks()).toHaveLength(1), WAIT)
    // A page that asks now is told when the check is done.
    const page = await open()
    project.setResult(ERROR)
    await logs(log, [`error: [@oxc-angular/vite] ${summary(project, '1 error')}\n\n${ERROR.text}`])
    await vi.waitFor(() => expect(page.received).toHaveLength(1), WAIT)
  })

  it('checks once for many edits, and tells only the last result', async () => {
    const project = createFakeProject()
    const { log, open, change } = await start(project)
    const page = await open()
    await page.shows(null)

    project.setResult({ wait: true })
    for (let i = 0; i < 20; i++) await change('src/app.ts')
    await vi.waitFor(() => expect(project.checks()).toHaveLength(2), WAIT)
    // During that check, which then runs again.
    await change('src/app.ts')
    const update = vi.spyOn(checkers.started[0]!, 'update')
    await vi.waitFor(() => expect(update).toHaveBeenCalled(), WAIT)
    project.setResult({ ...ERROR, warningCount: 2 })
    await logs(log, [expect.stringContaining('1 error and 2 warnings.')])
    expect(project.checks()).toHaveLength(3)
  })

  it('checks while files go on changing', async () => {
    const project = createFakeProject()
    const { change, open } = await start(project)
    await (await open()).shows(null)
    const again = setInterval(() => void change('src/app.ts'), 20)
    onTestFinished(() => clearInterval(again))
    await vi.waitFor(() => expect(project.checks().length).toBeGreaterThan(1), WAIT)
  })

  it('checks again only for files that the result depends on', async () => {
    const result = { ...ERROR, files: ['src/app.ts', 'src/app.tpl'] }
    const project = createFakeProject(result)
    const { log, open, change } = await start(project)
    const page = await open()
    await logs(log, [expect.anything()])
    const isChecked = async (...args: Parameters<typeof change>) => {
      project.setResult({ wait: true })
      await change(...args)
      const isChecked = !(await page.isAnswered())
      project.setResult(result)
      await vi.waitFor(async () => expect(await page.isAnswered()).toBe(true), WAIT)
      return isChecked
    }
    expect(await isChecked('server.log')).toBe(false)
    expect(await isChecked('server.log', 'create')).toBe(false)
    expect(await isChecked('server.log', 'delete')).toBe(false)
    expect(await isChecked('data.json')).toBe(false)
    expect(await isChecked('src/other.ts')).toBe(false)
    expect(await isChecked('src/app.tpl')).toBe(true)
    // It is told of the others, too.
    const changed = ['server.log', 'data.json', 'src/other.ts', 'src/app.tpl'].map(project.path)
    expect(project.checks().at(-1)!.changes).toEqual([{ changed, isIncomplete: true }])
    expect(await isChecked('src/app.tpl', 'delete')).toBe(true)
    // Each edit prints the errors again, as Vite may have cleared the terminal.
    expect(log).toHaveLength(3)
    for (const file of ['new.ts', 'new.html', 'new.scss', 'new.pcss', 'new.styl', 'new.json']) {
      expect(await isChecked(file, 'create')).toBe(true)
      expect(await isChecked(file, 'delete')).toBe(true)
    }
    // But a tool that writes many files does not.
    expect(log).toHaveLength(3)
  })

  // The file was not known when it was edited, and the check may have read it before.
  it('checks again for an edit of a file that is new in the result', async () => {
    const project = createFakeProject()
    const { log, change, open } = await start(project)
    await (await open()).shows(null)
    project.setResult({ wait: true })
    await change('src/app.ts')
    await vi.waitFor(() => expect(project.checks()).toHaveLength(2), WAIT)
    await change('src/other.ts')
    project.setResult({ ...ERROR, files: ['src/app.ts', 'src/other.ts'] })
    await logs(log, [expect.stringContaining(ERROR.text)])
    expect(project.checks()).toHaveLength(3)
  })

  it('knows a file by the path of a link', async () => {
    const project = createFakeProject()
    const link = `${project.root}/link`
    symlinkSync(join(project.root, 'src'), link, 'junction')
    project.setResult({ files: ['link/app.ts'] })
    const { log, change, open } = await start(project)
    await (await open()).shows(null)
    project.setResult(ERROR)
    await change('src/app.ts')
    await logs(log, [expect.stringContaining(ERROR.text)])
  })

  it('watches the files outside of the root', async () => {
    // The first check could end before the watcher is spied on.
    const project = createFakeProject({ wait: true })
    const { server, log, change, open } = await start(project, {}, { root: project.path('src') })
    const add = vi.spyOn(server.watcher, 'add')
    project.setResult({ files: ['src/app.ts', 'lib/a.ts', 'lib/b.ts'] })
    const page = await open()
    await page.shows(null)
    const files = ['lib/a.ts', 'lib/b.ts'].map(project.path)
    // In one call: each of them can take long.
    expect(add.mock.calls).toEqual([[files]])
    await change('src/app.ts')
    await vi.waitFor(() => expect(project.checks()).toHaveLength(2), WAIT)
    expect(project.checks()[1]!.changes).toMatchObject([{ isIncomplete: false }])
    // Not all that changes there is noticed, such as a new file.
    await change('lib/a.ts')
    await vi.waitFor(() => expect(project.checks()).toHaveLength(3), WAIT)
    expect(project.checks()[2]!.changes).toMatchObject([{ isIncomplete: true }])
    expect(log).toEqual([])
  })

  it('checks again for a file outside of the root that was missing in the last check', async () => {
    const files = ['src/app.ts', 'lib/a.ts']
    const project = createFakeProject({ files })
    const { log, change, open } = await start(project, {}, { root: project.path('src') })
    await (await open()).shows(null)
    project.setResult({ ...ERROR, files: ['src/app.ts'] })
    await change('src/app.ts')
    await logs(log, [expect.stringContaining(ERROR.text)])
    // For the watcher this can be an edit, if the file was not there for a moment only.
    project.setResult({ files })
    await change('lib/a.ts')
    await logs(log, [expect.anything(), expect.stringContaining('no errors')])
  })

  /** Starts a server for `src`. The function has the files that its watcher is told of. */
  async function startWatching(project: TypeCheckProject, useFsEvents: boolean) {
    const isCaseSensitive = vi.mocked(isFileSystemCaseSensitive).mockReturnValue(false)
    onTestFinished(() => void isCaseSensitive.mockReset())
    const add = vi.fn()
    const spy = {
      name: 'watcher',
      configureServer({ watcher }: ViteDevServer) {
        watcher.options = { ...watcher.options, useFsEvents }
        vi.spyOn(watcher, 'add').mockImplementation((files) => (add(files), watcher))
      },
    }
    const { change, open } = await start(
      project,
      {},
      { root: project.path('src'), plugins: [plugins(project), spy] },
    )
    await (await open()).shows(null)
    const files = () => add.mock.calls.flat(2).map((file: string) => file.replaceAll('\\', '/'))
    return { change, files }
  }

  it('has macOS watch a file outside of the root by its name on the disk', async () => {
    const inCode = ['lib/Text.ts', 'lib/Page.html', 'lib/New.html']
    const project = createFakeProject({ files: ['src/app.ts', ...inCode] })
    project.write('lib/text.ts', '')
    project.write('lib/page.html', '')
    const { change, files } = await startWatching(project, true)
    const onDisk = ['lib/text.ts', 'lib/page.html', 'lib/New.html']
    expect(files()).toEqual(onDisk.map(project.path))
    // The watcher forgets a file that is deleted, and is told of it again.
    project.write('lib/new.html', '')
    await change('lib/New.html', 'delete')
    await vi.waitFor(() => expect(files().slice(3)).toEqual([project.path('lib/new.html')]), WAIT)
  })

  // Vite has a script by the name in the code, and would reload the page for the other one.
  it('has other systems watch a file outside of the root by its name in the code', async () => {
    const project = createFakeProject({ files: ['src/app.ts', 'lib/Text.ts'] })
    project.write('lib/text.ts', '')
    const { files } = await startWatching(project, false)
    expect(files()).toEqual([project.path('lib/Text.ts')])
  })

  // The checker tells of the name in the code, and the watcher of macOS of the one on the disk.
  it.runIf(existsSync(swapCase(tmpdir()))).each([
    ['lib/Page.html', 'lib/page.html'],
    ['lib/Text.ts', 'lib/text.ts'],
  ])(
    'watches a file outside of the root that the code names in another case: %s',
    async (inCode, onDisk) => {
      const project = createFakeProject({ files: ['src/app.ts', inCode] })
      project.write(onDisk, '')
      const config = { root: project.path('src'), server: { watch: {} } }
      const { open } = await start(project, {}, config)
      await (await open()).shows(null)
      for (const count of [2, 3]) {
        // Again and again, as a watcher can begin late.
        const edit = () => {
          project.write(onDisk, `${count}`)
          expect(project.checks().length).toBeGreaterThanOrEqual(count)
        }
        await vi.waitFor(edit, { timeout: WAIT, interval: 500 })
      }
    },
  )

  // A watcher follows a file there, and not whatever is at its path.
  describe.runIf(process.platform === 'linux')('on Linux', () => {
    /** A server for `src` that watches files, and a type of another directory that `src` uses. */
    async function startWithType(watch: NonNullable<InlineConfig['server']>['watch'] = {}) {
      const type = (name: string) => `export type Name = ${name}`
      const project = createProject({ 'lib/name.ts': type('string'), 'lib/other.ts': 'export {}' })
      project.edit('src/app.ts', 'import', "import '../lib/other'\nimport")
      project.edit('src/app.ts', 'import', "import type { Name } from '../lib/name'\nimport")
      project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
      const config = { root: project.path('src'), server: { watch } }
      const { server, log, change, open } = await start(project, {}, config)
      await (await open()).shows(null)
      const { watcher } = server
      await vi.waitFor(() => {
        expect(watcher.getWatched()[project.path('lib')]).toEqual(['name.ts', 'other.ts'])
      }, WAIT)
      return {
        project,
        watcher,
        change,
        write: (name: string) => project.write('lib/name.ts', type(name)),
        says: (text: string) => vi.waitFor(() => expect(log.at(-1)).toContain(text), WAIT),
      }
    }

    // As `git checkout` does it. The new file mostly has the inode number of the old one.
    it('notices a file that is deleted and written again at once', async () => {
      const { project, write, says } = await startWithType()
      for (let i = 0; i < 3; i++) {
        project.remove('lib/name.ts')
        write('number')
        await says('error TS2345: ')
        project.remove('lib/name.ts')
        write('string')
        await says('no errors')
      }
    })

    it.each([
      ['edited', 'no errors'],
      ['deleted', "error TS2307: Cannot find module '../lib/name'"],
    ])('notices a file that is %s before it is watched again', async (event, text) => {
      const { project, watcher, change, write, says } = await startWithType()
      const unwatch = vi.spyOn(watcher, 'unwatch')
      const add = watcher.add.bind(watcher)
      let isSlow = true
      vi.spyOn(watcher, 'add').mockImplementation((files) => (isSlow ? watcher : add(files)))
      write('number')
      await Promise.all([change('lib/name.ts'), change('lib/other.ts')])
      await says('error TS2345: ')
      // In one call: each of them can take long.
      expect(unwatch.mock.calls[0]).toEqual([['lib/name.ts', 'lib/other.ts'].map(project.path)])
      if (event === 'edited') write('string')
      else project.remove('lib/name.ts')
      isSlow = false
      await says(text)
      write('number')
      await says('error TS2345: ')
    })

    it('notices a file that is deleted again while the watcher adds it', async () => {
      const { project, watcher, write, says } = await startWithType()
      project.remove('lib/name.ts')
      await says("error TS2307: Cannot find module '../lib/name'")
      const add = watcher.add.bind(watcher)
      vi.spyOn(watcher, 'add')
        .mockImplementationOnce((files) => {
          project.remove('lib/name.ts')
          return add(files)
        })
        // Without the file it calls this for the directory, but finds only one such file in each.
        .mockImplementationOnce(() => {
          write('string')
          return watcher
        })
      write('string')
      await says('no errors')
      write('number')
      await says('error TS2345: ')
    })

    it('does not watch a file again if the watcher only looks at it', async () => {
      const { watcher, change, write, says } = await startWithType({ usePolling: true })
      const unwatch = vi.spyOn(watcher, 'unwatch')
      write('number')
      await change('lib/name.ts')
      await says('error TS2345: ')
      expect(unwatch).not.toHaveBeenCalled()
    })
  })

  // As with `rm -rf dist && tsc`: the watcher does not see the file again.
  it('notices a library that is deleted and built again', async () => {
    const project = createProject()
    const build = (type: string) =>
      project.write('lib/dist/index.d.ts', `export declare const user: ${type}`)
    build('string')
    project.edit('src/app.ts', 'import', "import { user } from '../lib/dist'\nimport")
    project.edit('src/app.ts', "signal('Ada')", 'signal(user)')
    const { server, log, change, open } = await start(project, {}, { root: project.path('src') })
    const add = vi.spyOn(server.watcher, 'add')
    const page = await open()
    await page.shows(null)
    const file = 'lib/dist/index.d.ts'
    expect(add.mock.calls).toEqual([[[project.tsconfig, project.path(file)]]])

    rmSync(project.path('lib/dist'), { recursive: true, maxRetries: 10, retryDelay: 100 })
    await change(file, 'delete')
    await logs(log, [expect.stringContaining("error TS2307: Cannot find module '../lib/dist'")])
    // For one that is not there it would go on to look, which costs much for a whole library.
    expect(add.mock.calls).toHaveLength(1)
    add.mockClear()
    const unwatch = vi.spyOn(server.watcher, 'unwatch')
    build('string')
    await logs(log, [expect.anything(), expect.stringContaining('no errors')])
    // The watcher can still have the file that was there before.
    expect(unwatch.mock.calls).toEqual([[[project.path(file)]]])
    expect(add.mock.calls).toEqual([[[project.path(file)]]])

    build('number')
    await change(file)
    await logs(log, [
      expect.anything(),
      expect.anything(),
      expect.stringContaining('src/app.html:2:12 - error TS2322: '),
    ])
  })

  // `skipLibCheck` hides that the declarations of a library lack one, whose types are `any` then.
  it('notices a library that only another library uses', async () => {
    const project = createProject({
      'ui/index.d.ts': "export type { Name } from '../core/dist'",
      'core/dist/index.d.ts': "export type { Name } from './name'",
      'core/dist/name.d.ts': 'export type Name = string',
    })
    project.edit('src/app.ts', 'import', "import type { Name } from '../ui'\nimport")
    project.edit('src/app.ts', "signal('Ada')", "signal<Name>('Ada')")
    const { log, change, open } = await start(project, {}, { root: project.path('src') })
    const page = await open()
    await page.shows(null)
    const isChecked = async () => {
      const { length } = page.received
      await vi.waitFor(() => expect(page.received.length).toBeGreaterThan(length), WAIT)
    }

    rmSync(project.path('core/dist'), { recursive: true, maxRetries: 10, retryDelay: 100 })
    await change('core/dist/index.d.ts', 'delete')
    await change('core/dist/name.d.ts', 'delete')
    await isChecked()
    // One after the other, with a check in between.
    project.write('core/dist/index.d.ts', "export type { Name } from './name'")
    await isChecked()
    expect(log).toEqual([])
    project.write('core/dist/name.d.ts', 'export type Name = number')
    await logs(log, [expect.stringContaining('error TS2345: ')])
  })

  it('checks again for a file that replaces another one', async () => {
    const { project, fileReplacements } = createProjectWithEnvironment()
    const { log, change } = await start(project, { fileReplacements })
    const has = (text: string) => vi.waitFor(() => expect(log.at(-1)).toContain(text), WAIT)
    await has("error TS2307: Cannot find module './environment'")
    project.write('src/environment.prod.ts', "export const environment = { user: 'Bob' }")
    await change('src/environment.prod.ts', 'create')
    await has('no errors')
    project.edit('src/environment.prod.ts', "'Bob'", 'undefined')
    await change('src/environment.prod.ts')
    await has('src/app.html:2:12 - error TS2322: ')
  })

  it('shows that the type checker crashed', async () => {
    const project = createFakeProject()
    const { log, change, open } = await start(project)
    const page = await open()
    await page.shows(null)
    project.setResult({ crash: true })
    const crash = 'The type checker crashed (exit code 134).\nthread panicked at the disco'
    await change('src/app.ts')
    await logs(log, [`error: [@oxc-angular/vite] ${crash}`])
    await page.shows(failed(crash))
    // Again, and the message only once. Any source can be the reason.
    await change('src/other.ts')
    await vi.waitFor(() => expect(project.checks().length).toBeGreaterThan(3), WAIT)
    project.setResult({})
    await change('src/other.ts')
    await page.shows(null)
    project.setResult({ crash: true })
    await change('src/app.ts')
    await page.shows(failed(crash))
    expect(log.slice(1)).toEqual([
      `info: [@oxc-angular/vite] ${summary(project, 'no errors')}`,
      log[0],
    ])
  })

  it('says once that the tsconfig has no files', async () => {
    const project = createFakeProject({ files: ['tsconfig.json'] })
    const { log, change, open } = await start(project)
    const page = await open()
    const message = 'tsconfig.json has no files. Set the `tsconfig` option to '
    await page.shows(failed(message))
    await change('tsconfig.json')
    await vi.waitFor(() => expect(page.received.length).toBeGreaterThan(1), WAIT)
    await page.shows(failed(message))
    expect(log).toEqual([expect.stringContaining(message)])
  })

  it('lists some of many errors', async () => {
    const place = (file: string, line: number) => ({ file: project.path(file), line, column: 1 })
    const error = { category: 'error', code: 'TS1', relatedInformation: [] }
    const project = createFakeProject()
    // A template that is neither a literal nor a file has no place of its own.
    const first = {
      ...error,
      message: 'Wrong\nbecause of this',
      location: place('src/app.ts (App template)', 1),
      relatedInformation: [{ message: 'Here', location: place('src/app.ts', 8) }],
    }
    const others = Array.from({ length: 12 }, (_, i) => ({
      ...error,
      message: `Wrong ${i}\nbecause of this`,
      location: place('src/app.html', i + 1),
    }))
    // Vite has no links for a network share with the separator of Windows.
    const share = '//localhost/share/app.html'
    others[1]!.location.file = share
    const warning = { ...error, category: 'warning', message: 'Strange' }
    project.setResult({ ...ERROR, diagnostics: [warning, first, ...others] })
    const page = await (await start(project)).open()
    const list = others.slice(0, 10).map(({ message, location: { file, line } }) => {
      const link = file === share ? file : normalize(file)
      return [`${link}:${line}:1`, `    TS1: ${message.split('\n')[0]}`].join('\n')
    })
    await page.shows({
      plugin: '@oxc-angular/vite',
      message: 'TS1: Wrong\nbecause of this',
      loc: { file: normalize(project.path('src/app.ts')), line: 8, column: 1 },
      frame: expect.stringMatching(/^8 {2}\| {2}@Component/m),
      stack: ['12 other errors:', ...list, 'and 2 more, see the terminal'].join('\n'),
    })
  })

  // The first check may be done before the next one would be, and has the change.
  describe('while a page loads', () => {
    const checked = (project: TypeCheckProject) =>
      vi.waitFor(() => expect(project.checks()).toHaveLength(1), { timeout: 5000 })

    /** A server that has a request, which `answer` ends. */
    async function load(project: TypeCheckProject) {
      const answers: (() => void)[] = []
      const slow: Plugin = {
        name: 'slow',
        configureServer: ({ middlewares }) =>
          void middlewares.use('/slow', (_, response) => {
            answers.push(() => response.end())
          }),
      }
      const { server, change } = await start(project, {}, { plugins: [plugins(project), slow] })
      const http = createHttpServer(server.middlewares)
      onTestFinished(() => void http.close())
      await new Promise<void>((resolve) => http.listen(0, '127.0.0.1', resolve))
      const { port } = http.address() as AddressInfo
      const request = async () => {
        const count = answers.length
        const response = fetch(`http://127.0.0.1:${port}/slow`)
        await vi.waitFor(() => expect(answers.length).toBeGreaterThan(count), WAIT)
        return response
      }
      return { change, request, answer: () => answers.shift()!() }
    }

    it('starts the first check only after it', async () => {
      const project = createFakeProject()
      const { request, answer } = await load(project)
      const first = request()
      await sleep(1500)
      expect(project.checks()).toHaveLength(0)
      // One request leads to the next.
      answer()
      await (await first).text()
      const second = request()
      await sleep(600)
      expect(project.checks()).toHaveLength(0)
      answer()
      await second
      await checked(project)
    })

    it('starts the first check for an edit', async () => {
      const project = createFakeProject()
      const { change, request, answer } = await load(project)
      const response = request()
      await sleep(1500)
      expect(project.checks()).toHaveLength(0)
      await change('src/app.ts')
      await checked(project)
      answer()
      await response
    })
  })

  it('tells the first result also after an edit at the start', async () => {
    const project = createFakeProject(ERROR)
    let server: ViteDevServer
    const editor: Plugin = {
      name: 'editor',
      configureServer: (started) => void (server = started),
      buildStart: {
        order: 'post',
        sequential: true,
        handler() {
          const { pluginContainer } = server.environments.client
          void pluginContainer.watchChange(project.path('src/app.ts'), { event: 'update' })
        },
      },
    }
    const { log } = await start(project, {}, { plugins: [plugins(project), editor] })
    await logs(log, [expect.stringContaining(ERROR.text)])
  })

  it('has nothing to say once it is closed', async () => {
    const project = createFakeProject({ wait: true })
    const { server, log } = await start(project)
    await vi.waitFor(() => expect(project.checks()).toHaveLength(1), WAIT)
    await server.close()
    // Before the first check.
    const closer: Plugin = {
      name: 'closer',
      configureServer: (server) => void (closer.api = server),
      buildStart: { order: 'post', sequential: true, handler: () => void closer.api.close() },
    }
    const last = await start(project, {}, { plugins: [plugins(project), closer] })
    await hasProcesses(0)
    expect([...log, ...last.log]).toEqual([])
  })

  it('has one process, also after a restart, and none after the end', async () => {
    const project = createFakeProject(ERROR)
    const { server, log, change } = await start(project)
    await logs(log, [expect.anything()])
    process.kill(processes()[0]!.pid!, 'SIGKILL')
    await hasProcesses(0)
    await change('src/app.ts')
    await logs(log, [expect.anything(), expect.anything()])
    expect(checkers.started).toHaveLength(1)
    expect(processes()).toHaveLength(1)

    await server.restart()
    await vi.waitFor(() => expect(log).toHaveLength(3), WAIT)
    expect(checkers.started).toHaveLength(2)
    await hasProcesses(1)
    await server.close()
    await hasProcesses(0)
  })

  it('has the overlay in the page if there is one', async () => {
    const project = createFakeProject()
    const { server } = await start(project, {}, { base: '/base/' })
    const html = await server.transformIndexHtml('/', '<head></head>')
    expect(html).toContain('<script type="module" src="/base/@ng/type-errors"></script>')
    const { code } = (await server.transformRequest('/@ng/type-errors'))!
    expect(code).toContain('import.meta.hot = ')
    // The URL that Vite has for it in the page, or this would be another one.
    expect(html).toContain('src="/base/@vite/client"')
    expect(code).toMatch(/import \{ ErrorOverlay \} from ["']\/base\/@vite\/client["']/)
  })

  it.each([{ hmr: false }, { ws: false }, { hmr: { overlay: false } }] as const)(
    'has no overlay with %o',
    async (config) => {
      const project = createFakeProject(ERROR)
      const { server, log } = await start(project, {}, { server: config })
      expect(await server.transformIndexHtml('/', '<head></head>')).not.toContain('type-errors')
      await logs(log, [expect.stringContaining(ERROR.text)])
    },
  )
})
