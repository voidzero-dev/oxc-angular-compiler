/** `oxc-ngc` against `ngc` of the installed `@angular/compiler-cli`. */
import { spawn, type SpawnOptions } from 'node:child_process'
import {
  accessSync,
  chmodSync,
  constants,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  unlinkSync,
  watch,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, relative } from 'node:path'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { parseNgcArguments } from '../vite-plugin/type-check/arguments.js'
import { idOf } from '../vite-plugin/type-check/file-system.js'
import type { Watch } from '../vite-plugin/type-check/shared-stream.js'
import { watchFiles } from '../vite-plugin/type-check/watch-files.js'
import { SharedStream } from './shared-stream.js'
import { createProject, type TypeCheckProject } from './type-check-project.js'

/** What `idOf` says of a directory instead of its own id. */
const otherIds = new Map<string, string>()
vi.mock(import('../vite-plugin/type-check/file-system.js'), async (importOriginal) => {
  const original = await importOriginal()
  const idOf: typeof original.idOf = (stats) => {
    const id = original.idOf(stats)
    return otherIds.get(id) ?? id
  }
  return { ...original, idOf }
})

// `ngc` takes a few seconds on a busy machine, and so does the removal of thousands of directories.
vi.setConfig({ testTimeout: 60_000, hookTimeout: 60_000 })

const packageDirectory = join(import.meta.dirname, '..')
const OXC_NGC = join(packageDirectory, 'vite-plugin/type-check/ngc.ts')
const RUN_NGC = join(import.meta.dirname, 'fixtures/run-ngc.mjs')
const NO_WATCHERS = pathToFileURL(join(import.meta.dirname, 'fixtures/no-watchers.mjs')).href
const NGC_FILE = join(packageDirectory, 'node_modules/@angular/compiler-cli/bundles/src/bin/ngc.js')
const NGC = pathToFileURL(NGC_FILE).href

interface Output {
  code: number | null
  stdout: string
  stderr: string
}

function start(
  args: string[],
  { command = process.execPath, ...options }: SpawnOptions & { command?: string } = {},
) {
  // In a debug build, mimalloc prints a warning if it gets no aligned memory, as on macOS sometimes.
  const env = { ...(options.env ?? process.env), MIMALLOC_SHOW_ERRORS: '0' }
  const child = spawn(command, args, { stdio: 'pipe', ...options, env })
  const output: Output = { code: null, stdout: '', stderr: '' }
  child.stdout!.setEncoding('utf8').on('data', (text: string) => (output.stdout += text))
  child.stderr!.setEncoding('utf8').on('data', (text: string) => (output.stderr += text))
  const ended = new Promise<Output>((resolve, reject) => {
    child.on('error', reject)
    child.on('close', (code) => resolve({ ...output, code }))
  })
  return { child, output, ended }
}

function isReadable(path: string): boolean {
  try {
    accessSync(path, constants.R_OK)
    return true
  } catch {
    return false
  }
}

/** An empty directory, by the path without links. */
function createTemporaryDirectory(): string {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), 'type-check-cli-')))
  onTestFinished(() => rmSync(directory, { recursive: true, force: true, maxRetries: 5 }))
  return directory
}

/** The variables that say where `tmpdir()` is. */
const temporaryIn = (directory: string) => ({ TMPDIR: directory, TEMP: directory, TMP: directory })

const run = (script: string, args: string[], options: SpawnOptions = {}) =>
  start([script, ...args], options).ended

/** Runs `oxc-ngc --watch`, and reads what it prints. */
function startWatching({ root }: TypeCheckProject, nodeArgs: string[] = []) {
  const { child, output } = start([...nodeArgs, OXC_NGC, '--watch', '-p', root])
  onTestFinished(() => void child.kill())
  /** The messages that are printed next, up to where the check is done, without colors. */
  const next = async (end = 'Watching for file changes.') => {
    const isDone = () => expect(output.stderr).toMatch(new RegExp(`${end}\\r?\\n\\n`))
    await vi.waitFor(isDone, { timeout: 20_000, interval: 20 })
    const text = stripVTControlCharacters(output.stderr)
    output.stderr = ''
    return text.split(/\r?\n/).filter((line) => /TS\d+: /.test(line))
  }
  return { output, next }
}

describe('oxc-ngc', () => {
  // `ngc` checks 13 projects one after the other.
  it('prints what ngc prints', { timeout: 180_000 }, async () => {
    const files = { 'src/a.ts': "import { App } from './app'\nexport const app: App = 1\n" }
    const template = { 'src/app.html': '<app-user [name]="count" />\n' }
    const reference = '{ "path": "./tsconfig.app.json" }'
    const cases: Record<string, { files?: Record<string, string>; args?: string[] }> = {
      // The first one, as TypeScript keeps the directory that it starts in.
      'a tsconfig that is not JSON': { files: { 'tsconfig.json': '{ "files": []' } },
      'no errors': {},
      'an error in a template': { files: template },
      'an error of TypeScript': { files },
      'errors of both': { files: { ...files, ...template } },
      'the path of a tsconfig': { files, args: ['--project', './tsconfig.json'] },
      'no colors': { files, args: ['--pretty', 'false'] },
      'a directory without a tsconfig': { args: ['-p', 'src'] },
      'no tsconfig': { args: ['-p', 'tsconfig.app.json'] },
      'an unknown option': { args: ['--stricttt'] },
      'an option that wins': {
        files: { 'src/a.ts': 'export let a: string = null\n' },
        args: ['--strictNullChecks', 'false'],
      },
      'no files': { files: { 'tsconfig.json': '{ "files": [] }' } },
      'a solution': {
        files: { 'tsconfig.json': `{ "files": [], "references": [${reference}] }` },
      },
    }
    const runs = Object.values(cases).map(({ files, args = [] }) => ({
      cwd: createProject(files).root,
      args: [...args, '--noEmit'],
    }))
    const ngc = run(RUN_NGC, [NGC, JSON.stringify(runs)])
    const ours: Output[] = []
    for (const { cwd, args } of runs) ours.push(await run(OXC_NGC, args, { cwd }))
    const { stdout, stderr } = await ngc
    expect(stderr).toBe('')
    const theirs = JSON.parse(stdout) as Output[]

    const byName = (outputs: Output[]) =>
      Object.fromEntries(
        Object.keys(cases).map((name, index) => {
          const { stderr, ...rest } = outputs[index]
          // Without where in `ngc` an error was thrown. Node writes paths as Windows does.
          const text = stderr.replace(/\n    at .*/g, '').replaceAll('\\', '/')
          return [name, { ...rest, stderr: text }]
        }),
      )
    expect(byName(ours)).toEqual(byName(theirs))
    const codes = theirs.map(({ code }) => code)
    expect(codes).toEqual([1, 0, 1, 1, 1, 1, 1, 1, 2, 1, 0, 1, 0])
  })

  it('has its own help and version', async () => {
    const help = await run(OXC_NGC, ['--help'])
    expect(help).toMatchObject({ code: 0, stderr: '' })
    expect(help.stdout).toContain('--project <path>')
    const { version } = JSON.parse(readFileSync(join(packageDirectory, 'package.json'), 'utf8'))
    expect(await run(OXC_NGC, ['--version'])).toEqual({
      code: 0,
      stderr: '',
      stdout: `${version}\n`,
    })
    const invalid = await run(OXC_NGC, ['--missingTranslation', 'foo'])
    expect(invalid).toMatchObject({ code: 1, stdout: '' })
    expect(invalid.stderr).toContain('Argument: missingTranslation, Given: "foo"')
  })

  it('never writes files', async () => {
    const project = createProject()
    const args = ['--noEmit', 'false', '--outDir', 'dist', '--declaration']
    expect(await run(OXC_NGC, args, { cwd: project.root })).toEqual({
      code: 0,
      stdout: '',
      stderr: '',
    })
    expect(existsSync(project.path('dist'))).toBe(false)
    expect(existsSync(project.path('src/app.js'))).toBe(false)
  })

  it('reports what it may not read', async ({ skip }) => {
    const project = createProject({ 'src/b.ts': '', 'src/new/c.ts': '' })
    /** Runs without the right to read a file or directory. */
    const without = async (name: string) => {
      const path = project.path(name)
      const { mode } = statSync(path)
      chmodSync(path, 0)
      try {
        // On Windows there is no such mode, and an administrator may read everything.
        if (isReadable(path)) skip()
        const { code, stderr } = await run(OXC_NGC, ['-p', project.root])
        return { code, text: stripVTControlCharacters(stderr).replaceAll(project.root, '') }
      } finally {
        chmodSync(path, mode)
      }
    }
    const missing = (name: string) => `error TS6053: File '/src/${name}' not found.
  The file is in the program because:
    Root file specified for compilation
`
    expect(await without('src/b.ts')).toEqual({
      code: 1,
      text: `${missing('b.ngtypecheck.ts')}${missing('b.ts')}\n`,
    })
    expect(await without('src/new')).toEqual({
      code: 2,
      text: "error TS500: Error: EACCES: permission denied, scandir '/src/new'\n\n",
    })
    const file = '/tsconfig.json'
    const reason = `EACCES: permission denied, open '${file}'`
    expect(await without('tsconfig.json')).toEqual({
      code: 1,
      text: `error TS5012: Cannot read file '${file}': ${reason}.\n\n`,
    })
  })

  // The type checker ends the process if it does not get the memory that it reserves.
  it.runIf(process.platform === 'linux')('fails if it cannot have enough memory', async () => {
    const limited = (option: string, size: number) => {
      const script = `ulimit ${option} ${size} && exec "$0" "$@"`
      const { root } = createProject()
      const args = ['-c', script, process.execPath, OXC_NGC, '-p', root]
      return start(args, { command: 'sh' }).ended
    }
    for (const [option, size, what] of [
      ['-v', 20_000_000, 'address space'],
      ['-d', 1_000_000, 'data'],
    ] as const) {
      const { code, stdout, stderr } = await limited(option, size)
      expect(stripVTControlCharacters(stderr)).toMatch(
        new RegExp(
          `error TS500: Error: the type check needs [\\d.]+ GiB of ${what},.*ulimit ${option}`,
        ),
      )
      expect({ code, stdout }).toEqual({ code: 2, stdout: '' })
    }
  })

  it('watches the directory of the tsconfig', async () => {
    const project = createProject()
    const { output, next } = startWatching(project)
    const changed = 'message TS100: File change detected. Starting incremental compilation.'
    const complete = 'message TS100: Compilation complete. Watching for file changes.'
    const failed = 'message TS100: Compilation failed. Watching for file changes.'
    expect(await next()).toEqual([complete])

    project.edit('src/app.html', 'user()', 'count')
    const error = "error TS2322: Type 'number' is not assignable to type 'string'."
    expect(await next()).toEqual([changed, `src/app.html:2:12 - ${error}`, failed])

    // A file in a new directory.
    project.edit('src/app.html', 'count', 'user()')
    project.write('src/new/a.ts', 'export const a: string = 1\n')
    expect(await next()).toEqual([changed, `src/new/a.ts:1:14 - ${error}`, failed])

    project.remove('src/new/a.ts')
    expect(await next()).toEqual([changed, complete])

    project.write('src/.hidden.ts', '')
    expect(await next()).toEqual([changed, complete])

    // Not a source.
    project.write('src/b.js', '')
    project.write('.git/index', '')
    project.edit('tsconfig.json', '"skipLibCheck": true', '"skipLibCheck": true, "a": 1')
    const unknown = "Unknown compiler option 'a'."
    expect(await next(unknown)).toEqual([changed, `error TS5023: ${unknown}`])
    expect(output.stdout).toBe('')
  })

  it('goes on with the error that ends `ngc` if nothing can be watched', async () => {
    const project = createProject()
    const args = ['--import', NO_WATCHERS, NGC_FILE, '--noEmit', '--watch', '-p', project.root]
    const { code, stderr } = await start(args).ended
    expect(code).toBe(1)
    const error = stderr.replaceAll('\\', '/').match(/Error: ENOSPC: .*/)?.[0]
    expect(error).toContain(project.root.replaceAll('\\', '/'))

    const { next } = startWatching(project, ['--import', NO_WATCHERS])
    const looking = 'Looking for file changes every few seconds.'
    const printed = await next(looking)
    expect(printed.map((line) => line.replaceAll('\\', '/'))).toEqual([
      'message TS100: Compilation complete. Watching for file changes.',
      `message TS100: ${error}. ${looking}`,
    ])

    project.edit('src/app.html', 'user()', 'count')
    const changed = 'message TS100: File change detected. Starting incremental compilation.'
    const failed = 'message TS100: Compilation failed. Watching for file changes.'
    const type = "error TS2322: Type 'number' is not assignable to type 'string'."
    expect(await next()).toEqual([changed, `src/app.html:2:12 - ${type}`, failed])
  })

  it('watches nothing if the tsconfig is wrong', async () => {
    const { root } = createProject({ 'tsconfig.json': '{ "files": []' })
    const temporary = createTemporaryDirectory()
    const env = { ...process.env, ...temporaryIn(temporary) }
    const { code, stderr } = await run(OXC_NGC, ['--watch'], { cwd: root, env })
    expect(code).toBe(1)
    expect(stripVTControlCharacters(stderr)).toMatch(/^tsconfig\.json:1:14 - error TS1005: /)
    expect(readdirSync(temporary)).toEqual([])
  })
})

/** Watches a project, and collects the names of the files that it is told of. */
function watchFilesOf(
  project: TypeCheckProject,
  onEach?: (name: string) => void,
  options?: Parameters<typeof watchFiles>[4],
) {
  const changed = new Set<string>()
  const onChange = (path: string) => {
    const name = path.replaceAll('\\', '/').slice(project.root.length + 1)
    changed.add(name)
    onEach?.(name)
  }
  const isIgnored = (name: string) => name === 'node_modules'
  const watcher = watchFiles(project.root, isIgnored, onChange, () => {}, options)
  onTestFinished(() => watcher.close())
  /** Waits until these are told, and returns all that were. */
  const waitFor = async (expected: string[]) => {
    // The system can also tell what was written before.
    const areFound = () => expect([...changed]).toEqual(expect.arrayContaining(expected))
    await vi.waitFor(areFound, { timeout: 20_000, interval: 20 })
    const names = [...changed]
    changed.clear()
    return names
  }
  return { changed, watcher, waitFor }
}

/** Watches a project, and knows of its files what a check that runs after each change would read. */
function followContents(project: TypeCheckProject, options?: Parameters<typeof watchFiles>[4]) {
  const known = new Map<string, string>()
  const read = (name: string, names: string[] = [name]) => {
    for (const inner of names) {
      const path = join(project.root, inner)
      if (existsSync(path)) known.set(inner, readFileSync(path, 'utf8'))
      else known.delete(inner)
    }
  }
  const list = (directory: string): string[] => {
    const path = join(project.root, directory)
    if (!existsSync(path)) return []
    const names = readdirSync(path).filter((name) => name !== 'node_modules')
    return names.flatMap((name) => {
      const inner = directory === '' ? name : `${directory}/${name}`
      if (!existsSync(join(project.root, inner))) return []
      return statSync(join(project.root, inner)).isDirectory() ? list(inner) : [inner]
    })
  }
  const watched = watchFilesOf(project, read, options)
  read('', list(''))
  /** Waits until it knows of all changes. */
  const catchUp = async () => {
    const isSame = () => {
      const contents = list('').map((name) => [
        name,
        readFileSync(join(project.root, name), 'utf8'),
      ])
      expect(Object.fromEntries(known)).toEqual(Object.fromEntries(contents))
    }
    await vi.waitFor(isSame, { timeout: 20_000, interval: 20 })
  }
  return { ...watched, known, catchUp }
}

/** Removes a directory with all that is in it. */
const removeAll = (path: string) => rmSync(path, { recursive: true, maxRetries: 5 })

/** Creates a link, maybe in place of another one. On Windows, it can only lead to a directory. */
function writeLink(target: string, path: string) {
  // Not `rmSync`: in some versions of Node.js, that does not remove a link to a directory.
  if (lstatSync(path, { throwIfNoEntry: false })) unlinkSync(path)
  symlinkSync(target, path, 'junction')
}

describe('watchFiles', () => {
  /**
   * Removes a directory and makes it again. Its id and those of the ones below it are the same then,
   * as on a file system that gives a number to another directory and does not say when it was made.
   */
  function makeAgain({ path, write }: TypeCheckProject, directory: string, files: string[]) {
    const directories = [...new Set([directory, ...files.map((file) => dirname(file))])]
    const ids = () => directories.map((name) => idOf(statSync(path(name))))
    const old = ids()
    removeAll(path(directory))
    for (const file of files) write(file, 'made again')
    for (const [index, id] of ids().entries()) otherIds.set(id, old[index])
    onTestFinished(() => otherIds.clear())
  }

  it('follows links', async () => {
    const outside = createProject({ 'shared/a.ts': '', 'shared/deep/b.ts': '', 'c.html': '' })
    const project = createProject({ 'node_modules/d.ts': '' })
    const link = (target: string, path: string) =>
      symlinkSync(target, join(project.root, path), 'junction')
    link(join(outside.root, 'shared'), 'src/shared')
    // Links that have no end.
    link(project.root, 'src/root')
    link(join(outside.root, 'shared'), 'src/shared/deep/again')
    const files = ['src/new.ts', 'src/shared/a.ts', 'src/shared/deep/b.ts']
    if (process.platform !== 'win32') {
      symlinkSync(join(outside.root, 'c.html'), project.path('src/c.html'))
      symlinkSync('itself.ts', project.path('src/itself.ts'))
      files.push('src/c.html')
    }

    const watched = watchFilesOf(project)
    const waitFor = async (expected: string[]) => {
      const names = await watched.waitFor(expected)
      expect(names.filter((path) => /root|again/.test(path))).toEqual([])
    }
    for (const file of files) project.write(file, 'changed')
    await waitFor(files)

    outside.write('shared/new/e.ts', '')
    await waitFor(['src/shared/new/e.ts'])
    unlinkSync(project.path('src/shared'))
    await waitFor(['src/shared/a.ts', 'src/shared/deep/b.ts', 'src/shared/new/e.ts'])
  })

  it('tells of a file in place of a directory, and the other way around', async () => {
    const project = createProject({ 'src/a.ts': '', 'src/b.ts/c.ts': '' })
    const { waitFor } = watchFilesOf(project)
    renameSync(project.path('src/a.ts'), project.path('src/old-a.ts'))
    project.write('src/a.ts/d.ts', '')
    renameSync(project.path('src/b.ts'), project.path('src/old-b.ts'))
    project.write('src/b.ts', '')
    await waitFor(['src/a.ts', 'src/a.ts/d.ts', 'src/b.ts/c.ts', 'src/b.ts'])
    project.remove('src/b.ts')
    await waitFor(['src/b.ts'])
  })

  it('tells what is in a directory that takes the place of another', async () => {
    const project = createProject({
      'src/made/a.ts': 'old',
      'src/made/old.ts': 'old',
      'src/made/deep/b.ts': 'old',
      'src/next/a.ts': 'new',
      'src/next/deep/b.ts': 'new',
      'src/next/new.ts': 'new',
    })
    const { catchUp } = followContents(project)
    renameSync(project.path('src/made'), project.path('src/before'))
    renameSync(project.path('src/next'), project.path('src/made'))
    await catchUp()
    project.write('src/made/a.ts', 'edited')
    project.write('src/made/deep/b.ts', 'edited')
    await catchUp()

    // What writes code often removes all of it first.
    removeAll(project.path('src/made'))
    project.write('src/made/a.ts', 'made again')
    project.write('src/made/deep/b.ts', 'made again')
    await catchUp()
    project.write('src/made/a.ts', 'edited again')
    project.write('src/made/deep/b.ts', 'edited again')
    project.write('src/made/deep/new.ts', '')
    await catchUp()
  })

  it.each([
    ['if it is told of each', 'win32'],
    ['if it looks for them', 'darwin'],
  ] as const)('finds many removed directories as fast as new ones, %s', async (_, platform) => {
    const project = createProject()
    const names = Array.from({ length: 2000 }, (_, index) => `many/${index}`)
    for (const name of names) project.write(`${name}/a.ts`, '')
    project.write('node_modules/many/a.ts', '')
    // The directory that they are in stays there.
    const move = (from: string, to: string) => {
      for (const name of names) renameSync(project.path(from + name), project.path(to + name))
    }
    const measure = async (action: () => void) => {
      const before = process.cpuUsage()
      action()
      await new Promise((resolve) => setImmediate(resolve))
      const { user, system } = process.cpuUsage(before)
      return user + system
    }
    const ratios: number[] = []
    for (let round = 0; round < 3; round++) {
      const listeners: Parameters<Watch>[2][] = []
      const watch: Watch = (_directory, _options, listener) => {
        listeners.push(listener)
        return { on() {}, close() {} }
      }
      let watched: ReturnType<typeof watchFilesOf> | undefined
      const start = await measure(() => {
        watched = watchFilesOf(project, undefined, { platform, watch })
      })
      move('', 'node_modules/')
      // On macOS, it looks when it is told of a temporary directory.
      const told = platform === 'win32' ? names.map((name) => join(name)) : ['touch']
      const removal = await measure(() => {
        for (const tell of listeners) for (const name of told) tell('rename', name)
      })
      expect(watched!.changed.size).toBe(names.length)
      watched!.watcher.close()
      move('node_modules/', '')
      ratios.push(removal / start)
    }
    // And not each time as long as it takes to look at all that is known.
    expect(Math.min(...ratios)).toBeLessThan(5)
  })

  it('tells what a link leads to if something else is put on its way', async () => {
    const outside = createProject({
      'one/a.ts': 'one',
      'one/deep/b.ts': 'one',
      'two/a.ts': 'two',
      'two/deep/b.ts': 'two',
      'other/deep/a.ts': 'other',
    })
    const project = createProject()
    const link = (target: string, path: string) => writeLink(join(outside.root, target), path)
    link('one', outside.path('middle'))
    link('middle', project.path('src/chain'))
    link('middle/deep', project.path('src/through'))
    link('later/deep', project.path('src/later'))
    const linkFile = (target: string, path: string) => {
      if (process.platform !== 'win32') symlinkSync(join(outside.root, target), project.path(path))
    }
    linkFile('middle/a.ts', 'src/chain.ts')
    linkFile('later/deep/a.ts', 'src/later.ts')
    const { catchUp } = followContents(project)

    link('two', outside.path('middle'))
    await catchUp()
    outside.write('two/a.ts', 'two, edited')
    outside.write('two/deep/b.ts', 'two, edited')
    await catchUp()

    outside.write('later/deep/a.ts', 'later')
    await catchUp()
    outside.write('later/deep/a.ts', 'later, edited')
    await catchUp()

    // Windows does not always let a directory be moved that is watched, or one around that.
    if (process.platform === 'win32') return
    renameSync(outside.path('later'), outside.path('moved'))
    await catchUp()
    renameSync(outside.path('other'), outside.path('later'))
    await catchUp()
    outside.write('later/deep/a.ts', 'other, edited')
    await catchUp()
    renameSync(outside.path('two'), outside.path('three'))
    renameSync(outside.path('one'), outside.path('two'))
    await catchUp()
    outside.write('two/a.ts', 'one, edited')
    outside.write('two/deep/b.ts', 'one, edited')
    await catchUp()
    removeAll(outside.path('two'))
    outside.write('two/a.ts', 'made again')
    await catchUp()
    outside.write('two/a.ts', 'edited again')
    await catchUp()
  })

  it('notices a directory that is made again if nothing tells it from the old one', async () => {
    const outside = createProject({ 'work/made/a.ts': 'old' })
    const project = createProject({
      'src/gen/a.ts': 'old',
      'src/gen/gen/b.ts': 'old',
      'src/lib/c.ts': 'old',
      'src/next/c.ts': 'next',
    })
    if (process.platform !== 'win32') {
      symlinkSync(outside.path('work/made'), project.path('src/linked'))
    }
    const started: string[] = []
    const { catchUp } = followContents(project, {
      watch(directory, ...rest) {
        started.push(directory)
        return watch(directory, ...rest)
      },
    })
    const inGen = ['src/gen/a.ts', 'src/gen/gen/b.ts']
    const edit = async ({ write }: TypeCheckProject, files: string[], text: string) => {
      for (const file of files) write(file, text)
      await catchUp()
    }
    // One of two directories with the same name.
    makeAgain(project, 'src/gen/gen', ['src/gen/gen/b.ts'])
    await catchUp()
    await edit(project, inGen, 'edited')
    makeAgain(project, 'src/gen', inGen)
    await catchUp()
    await edit(project, inGen, 'edited again')

    // Linux tells the end of this one by the name that it had before.
    renameSync(project.path('src/lib'), project.path('src/old'))
    renameSync(project.path('src/next'), project.path('src/lib'))
    await catchUp()
    makeAgain(project, 'src/lib', ['src/lib/c.ts'])
    await catchUp()
    await edit(project, ['src/lib/c.ts'], 'edited')

    // No watcher is started again and again.
    const { length } = started
    await edit(project, [...inGen, 'src/lib/c.ts'], 'and once more')
    expect(started).toHaveLength(length)

    // Windows does not remove a directory around one that is watched.
    if (process.platform === 'win32') return
    makeAgain(outside, 'work', ['work/made/a.ts'])
    await catchUp()
    renameSync(outside.path('work/made'), outside.path('work/old'))
    outside.write('work/made/a.ts', 'another')
    await catchUp()
    await edit(outside, ['work/made/a.ts'], 'edited')
  })

  it.runIf(process.platform === 'linux')(
    'tells what changed in a directory that was made again before it is watched',
    async () => {
      const outside = createProject({ 'closed/made/a.ts': 'old' })
      const project = createProject()
      symlinkSync(outside.path('closed/made'), project.path('src/made'))
      let starts = 0
      const { catchUp } = followContents(project, {
        watch(directory, options, listener) {
          const name = basename(directory)
          // So only the watcher of the directory itself tells that it has ended.
          if (name === 'closed') throw Object.assign(new Error('EACCES'), { code: 'EACCES' })
          if (name === 'made' && ++starts === 2) outside.write('closed/made/a.ts', 'edited')
          return watch(directory, options, listener)
        },
      })
      makeAgain(outside, 'closed/made', ['closed/made/a.ts'])
      await vi.waitFor(() => expect(starts).toBe(2), { timeout: 20_000, interval: 20 })
      await catchUp()
    },
  )

  it('tells of no other file if something with the name of its directory is new or gone', async () => {
    const project = createProject({ 'src/deep/a.ts': '' })
    const told = new Set<string>()
    const { waitFor } = watchFilesOf(project, (name) => told.add(name))
    /** Waits until the system has told all that was before. It can tell of a file twice. */
    const catchUp = async (name: string) => {
      project.write(name, '')
      await waitFor([name])
    }
    await catchUp('src/1.ts')
    told.clear()
    const directories = [project.path('src/src'), join(project.root, basename(project.root))]
    for (const path of directories) mkdirSync(path)
    await catchUp('src/2.ts')
    for (const path of directories) removeAll(path)
    await catchUp('src/3.ts')
    expect([...told].filter((name) => !/^src\/\d\.ts$/.test(name))).toEqual([])
  })

  it('does not take what Windows tells of a directory for the root, which has the same name', async () => {
    const project = createProject()
    const listeners: Parameters<Watch>[2][] = []
    const watch: Watch = (_directory, { recursive }, listener) => {
      // Not the directory that the root is in.
      if (recursive) listeners.push(listener)
      return { on() {}, close() {} }
    }
    const { changed } = watchFilesOf(project, undefined, { platform: 'win32', watch })
    expect(listeners).toHaveLength(1)
    const tell = async (event: string, name: string) => {
      listeners[0](event, name)
      await new Promise((resolve) => setImmediate(resolve))
    }
    const name = basename(project.root)
    mkdirSync(project.path(name))
    await tell('rename', name)
    removeAll(project.path(name))
    await tell('change', name)
    await tell('rename', name)
    expect([...changed]).toEqual([])
  })

  it.runIf(process.platform === 'linux')(
    'looks for changes in a directory that may not be listed any more',
    async ({ skip }) => {
      const project = createProject({ 'src/closed/a.ts': '' })
      const path = project.path('src/closed')
      const errors: (string | undefined)[] = []
      const { waitFor } = watchFilesOf(project, undefined, {
        onError: ({ code }: NodeJS.ErrnoException) => void errors.push(code),
      })
      chmodSync(path, 0o311)
      onTestFinished(() => chmodSync(path, 0o755))
      // An administrator may list everything.
      if (isReadable(path)) skip()
      // The watcher that could go on is closed, as the system tells the same when one has ended.
      await vi.waitFor(() => expect(errors).toEqual(['EACCES']), { timeout: 20_000, interval: 20 })
      project.write('src/closed/a.ts', 'edited')
      await waitFor(['src/closed/a.ts'])
    },
  )

  it('goes on if the root is removed and made again', async () => {
    const project = createProject({ 'src/deep/a.ts': '' })
    const { known, catchUp } = followContents(project)
    removeAll(project.root)
    await catchUp()
    expect([...known]).toEqual([])
    // Windows removes it only after its watcher is closed.
    const make = () => project.write('src/deep/a.ts', 'made again')
    await vi.waitFor(make, { timeout: 20_000, interval: 20 })
    await catchUp()
    project.write('src/deep/a.ts', 'edited')
    await catchUp()
  })

  it.each(['its path', 'an error'])(
    'goes on if Windows tells the end of a directory above the root by %s',
    async (kind) => {
      const work = createProject({ 'above/project/a.ts': '' })
      const project = { ...work, root: work.path('above/project') }
      interface Handle {
        directory: string
        tell: Parameters<Watch>[2]
        fail: (error: Error) => void
      }
      const handles = new Set<Handle>()
      const watch: Watch = (directory, _, tell) => {
        const handle: Handle = { directory, tell, fail: () => {} }
        handles.add(handle)
        return {
          on: (_, onError) => (handle.fail = onError),
          close: () => void handles.delete(handle),
        }
      }
      const errors: Error[] = []
      const onError = (error: Error) => void errors.push(error)
      const options = { onError, platform: 'win32', watch } as const
      const { waitFor } = watchFilesOf(project, undefined, options)
      const open = () => [...handles].map(({ directory }) => relative(work.root, directory)).sort()
      /** Tells of something in a directory, or of its end. */
      const tell = async (directory: string, name?: string) => {
        for (const handle of handles) {
          if (relative(work.root, handle.directory) !== directory) continue
          if (name !== undefined) handle.tell('rename', name)
          else if (kind === 'its path') handle.tell('rename', handle.directory)
          else handle.fail(Object.assign(new Error('EPERM'), { code: 'EPERM' }))
        }
        await new Promise((resolve) => setImmediate(resolve))
      }
      const all = ['above', join('above', 'project')]
      expect(open()).toEqual(all)
      removeAll(project.root)
      await tell(all[1])
      await tell(all[0], 'project')
      await waitFor(['a.ts'])
      expect(open()).toEqual(['above'])

      removeAll(work.path('above'))
      await tell('above')
      // The closest one that is still there.
      expect(open()).toEqual([''])
      work.write('above/project/a.ts', 'made again')
      await tell('', 'above')
      await waitFor(['a.ts'])
      expect(open()).toEqual(all)
      expect(errors).toEqual([])
    },
  )

  it('looks for changes as long as a directory cannot be watched', () => {
    vi.useFakeTimers()
    onTestFinished(() => void vi.useRealTimers())
    const project = createProject({ 'src/full/a.ts': '' })
    const beginning = Date.now()
    const errorOf = (code: string) => Object.assign(new Error(code), { code })
    let isFull = true
    /** When it was tried to watch `src/full`, in seconds. */
    let attempts: number[] = []
    interface Handle {
      tell: Parameters<Watch>[2]
      fail: (error: Error) => void
    }
    const handles = new Map<string, Handle>()
    const watch: Watch = (directory, _, tell) => {
      const name = basename(directory)
      if (name === 'full') attempts.push((Date.now() - beginning) / 1000)
      if (name === 'full' && isFull) throw errorOf('ENOSPC')
      const handle: Handle = { tell, fail: () => {} }
      handles.set(name, handle)
      return { on: (_, onError) => (handle.fail = onError), close() {} }
    }
    const errors: string[] = []
    const onError = (error: Error) => void errors.push(error.message)
    const { changed } = watchFilesOf(project, undefined, { platform: 'linux', watch, onError })
    const expectChanges = (expected: string[]) => {
      expect([...changed]).toEqual(expected)
      changed.clear()
    }
    expect(errors).toEqual(['ENOSPC'])
    project.write('src/full/a.ts', 'changed')
    project.write('src/app.html', 'changed')
    vi.advanceTimersByTime(999)
    expectChanges([])
    vi.advanceTimersByTime(1)
    expect([...changed].sort()).toEqual(['src/app.html', 'src/full/a.ts'])
    changed.clear()
    vi.advanceTimersByTime(35_000)
    // Less often each time, and it is said only once.
    expect(attempts).toEqual([0, 1, 3, 7, 15, 25, 35])
    expect(errors).toEqual(['ENOSPC'])
    expectChanges([])

    isFull = false
    project.write('src/full/b.ts', '')
    vi.advanceTimersByTime(10_000)
    expectChanges(['src/full/b.ts'])
    vi.advanceTimersByTime(10_000)
    expect(vi.getTimerCount()).toBe(0)
    expect(attempts).toEqual([0, 1, 3, 7, 15, 25, 35, 45])

    // One that ends later.
    attempts = []
    isFull = true
    const ended = Date.now()
    handles.get('full')!.fail(errorOf('EIO'))
    expect(errors).toEqual(['ENOSPC', 'EIO'])
    project.write('src/full/b.ts', 'changed')
    vi.advanceTimersByTime(1000)
    expectChanges(['src/full/b.ts'])
    isFull = false
    vi.advanceTimersByTime(2000)
    expect(attempts.map((time) => time - (ended - beginning) / 1000)).toEqual([1, 3])
    project.write('src/full/a.ts', 'told')
    handles.get('full')!.tell('change', 'a.ts')
    vi.advanceTimersByTime(0)
    expectChanges(['src/full/a.ts'])
  })

  it('goes on if a directory may not be watched or is gone by then', async () => {
    const files = { 'closed/a.ts': '', 'closed/b.ts': '', 'lost/deep/a.ts': '' }
    const outside = createProject(files)
    const project = createProject({ 'src/open/a.ts': '', 'src/gone/a.ts': '' })
    symlinkSync(outside.path('closed'), project.path('src/closed'), 'junction')
    symlinkSync(outside.path('lost/deep'), project.path('src/lost'), 'junction')
    const lost = new Set(['gone', 'lost'])
    const isWindows = process.platform === 'win32'
    if (!isWindows) symlinkSync(outside.path('closed/b.ts'), project.path('src/b.ts'))
    const errors: string[] = []
    const { waitFor } = watchFilesOf(project, undefined, {
      onError: (error) => void errors.push(error.message),
      platform: 'linux',
      watch(directory, options, listener) {
        const name = basename(directory)
        if (name === 'closed') throw Object.assign(new Error('EACCES'), { code: 'EACCES' })
        if (lost.delete(name)) removeAll(directory)
        return watch(directory, options, listener)
      },
    })
    // Not that it is gone, as that is told by the directory that it was in.
    expect(errors).toEqual(['EACCES'])
    outside.write('closed/b.ts', 'changed')
    project.write('src/open/a.ts', 'changed')
    project.write('src/gone/b.ts', '')
    outside.write('lost/deep/b.ts', '')
    const expected = ['src/closed/b.ts', 'src/open/a.ts', 'src/gone/b.ts', 'src/lost/b.ts']
    await waitFor(isWindows ? expected : [...expected, 'src/b.ts'])
  })

  it('tells what changes while it begins to watch', async () => {
    const outside = createProject({ 'shared/a.ts': '' })
    const project = createProject()
    const { waitFor } = watchFilesOf(project, (name) => {
      if (name !== 'src/shared/a.ts' || existsSync(project.path('src/b.ts'))) return
      // The watcher of what the link leads to was started just now.
      project.write('src/b.ts', '')
      outside.write('shared/c.ts', '')
    })
    symlinkSync(join(outside.root, 'shared'), project.path('src/shared'), 'junction')
    await waitFor(['src/shared/a.ts', 'src/b.ts', 'src/shared/c.ts'])
  })
})

// On macOS, whenever a watcher is started or closed, all of them are told nothing for a moment.
describe('watchFiles, if all watchers share one stream', () => {
  const isWindows = process.platform === 'win32'

  /** A directory for the temporary files of the code that is tested. */
  function useTemporaryDirectory(directory: string) {
    for (const [name, value] of Object.entries(temporaryIn(directory))) vi.stubEnv(name, value)
    onTestFinished(() => void vi.unstubAllEnvs())
  }

  function createWatched(files: Record<string, string> = {}) {
    // The directory of the project is watched, so nothing else is in it.
    useTemporaryDirectory(createTemporaryDirectory())
    const outside = createProject({
      'one/a.ts': '',
      'one/deep/b.ts': '',
      'two/c.ts': '',
      'three/d.ts': '',
    })
    const project = createProject({ 'src/edited.ts': '', 'src/old/f.ts': '', ...files })
    const temporary = createTemporaryDirectory()
    useTemporaryDirectory(temporary)
    const stream = new SharedStream()
    const changed = new Set<string>()

    /** Links a directory of `outside`, or a file if there can be links to files. */
    const link = (target: string, path: string) =>
      writeLink(join(outside.root, target), project.path(path))
    const watch = (onEach?: (name: string) => void, platform: 'darwin' | 'win32' = 'darwin') => {
      const onChange = (name: string) => {
        changed.add(name)
        onEach?.(name)
      }
      return watchFilesOf(project, onChange, { platform, watch: stream.watch }).watcher
    }
    /** Waits until all that has changed was found. */
    const settle = async () => {
      const isSettled = () => {
        expect(stream.isRunning).toBe(true)
        expect(readdirSync(temporary)).toEqual([])
      }
      await vi.waitFor(isSettled, { timeout: 20_000, interval: 5 })
    }
    const waitForStop = () =>
      vi.waitFor(() => expect(stream.isStopped).toBe(true), { timeout: 20_000, interval: 1 })
    /** Waits for these changes, and for no other ones. */
    const expectChanges = async (expected: string[]) => {
      const areFound = () => expect([...changed].sort()).toEqual([...expected].sort())
      await vi.waitFor(areFound, { timeout: 20_000, interval: 5 })
      await settle()
      areFound()
      changed.clear()
    }
    return {
      outside,
      project,
      temporary,
      stream,
      changed,
      link,
      watch,
      settle,
      waitForStop,
      expectChanges,
    }
  }

  it('tells what changed before the stream began', async () => {
    const { outside, project, stream, link, watch, expectChanges } = createWatched()
    link('one', 'src/one')
    stream.isHeld = true
    watch()
    project.write('src/new.ts', '')
    project.write('src/edited.ts', 'changed')
    project.remove('src/app.html')
    outside.write('one/a.ts', 'changed')
    outside.write('one/new/e.ts', '')
    const expected = ['src/new.ts', 'src/edited.ts', 'src/app.html']
    expected.push('src/one/a.ts', 'src/one/new/e.ts')
    stream.isHeld = false
    await expectChanges(expected)
  })

  it('tells nothing if nothing changed', async () => {
    const { outside, project, link, watch, settle, expectChanges, changed } = createWatched()
    link('one', 'src/one')
    if (!isWindows) {
      link('two/c.ts', 'src/c.ts')
      symlinkSync('itself.ts', project.path('src/itself.ts'))
    }
    watch()
    await settle()
    expect([...changed]).toEqual([])

    project.write('src/edited.ts', 'changed')
    outside.write('two/c.ts', 'changed')
    await expectChanges(isWindows ? ['src/edited.ts'] : ['src/edited.ts', 'src/c.ts'])
    // Not a second time, when it looks at all files again.
    unlinkSync(project.path('src/one'))
    await expectChanges(['src/one/a.ts', 'src/one/deep/b.ts'])
  })

  it('tells what changed while the watcher of a link is replaced', async () => {
    const { outside, project, stream, link, watch, settle, waitForStop, expectChanges } =
      createWatched({ 'src/removed.ts': '', 'src/from.ts': '', 'src/both/h.ts': '' })
    link('one', 'src/link')
    if (!isWindows) link('one/a.ts', 'src/a.ts')
    watch()
    await settle()

    const edit = () => {
      project.write('src/edited.ts', 'changed')
      project.write('src/new.ts', '')
      project.write('src/new/deep/g.ts', '')
      project.remove('src/removed.ts')
      renameSync(project.path('src/from.ts'), project.path('src/to.ts'))
      rmSync(project.path('src/old'), { recursive: true, maxRetries: 5 })
      renameSync(project.path('src/both'), project.path('src/moved'))
      project.write('src/both', '')
    }
    const names = ['edited.ts', 'new.ts', 'new/deep/g.ts', 'removed.ts', 'from.ts', 'to.ts']
    names.push('old/f.ts', 'both/h.ts', 'moved/h.ts', 'both')
    const expected = names.map((name) => `src/${name}`)
    stream.isHeld = true
    link('two', 'src/link')
    await waitForStop()
    edit()
    outside.write('two/c.ts', 'changed')
    stream.isHeld = false
    // The files of both directories.
    expected.push('src/link/a.ts', 'src/link/deep/b.ts', 'src/link/c.ts')
    await expectChanges(expected)

    // What the link leads to now, and no longer what it led to.
    outside.write('one/a.ts', 'changed')
    outside.write('two/c.ts', 'again')
    await expectChanges(isWindows ? ['src/link/c.ts'] : ['src/link/c.ts', 'src/a.ts'])

    if (isWindows) return
    stream.isHeld = true
    link('three/d.ts', 'src/a.ts')
    await waitForStop()
    outside.write('three/d.ts', 'changed')
    project.write('src/edited.ts', 'again')
    stream.isHeld = false
    await expectChanges(['src/a.ts', 'src/edited.ts'])
    outside.write('three/d.ts', 'again')
    await expectChanges(['src/a.ts'])
  })

  // On Windows too, a directory is watched with all that is below it.
  it.each(['darwin', 'win32'] as const)(
    'does not watch what a link led to if a directory takes its place, on %s',
    async (platform) => {
      const { outside, project, temporary, stream, link, watch, settle, expectChanges } =
        createWatched()
      const directories = () => {
        const all = [...stream.watchers].map(({ real }) => real)
        return all.filter((directory) => dirname(directory) !== temporary).sort()
      }
      watch(undefined, platform)
      await settle()
      const before = directories()
      link('one', 'src/link')
      await expectChanges(['src/link/a.ts', 'src/link/deep/b.ts'])
      expect(directories()).toHaveLength(before.length + 2)

      unlinkSync(project.path('src/link'))
      project.write('src/link/a.ts', 'own')
      await expectChanges(['src/link/a.ts', 'src/link/deep/b.ts'])
      expect(directories()).toEqual(before)
      outside.write('one/a.ts', 'changed')
      project.write('src/edited.ts', 'changed')
      await expectChanges(['src/edited.ts'])
    },
  )

  it('tells what the stream had not told when it stopped', async () => {
    const { project, stream, link, watch, settle, waitForStop, expectChanges } = createWatched()
    link('one', 'src/link')
    watch()
    await settle()
    stream.onStop = () => project.write('src/edited.ts', 'changed')
    unlinkSync(project.path('src/link'))
    await waitForStop()
    await expectChanges(['src/link/a.ts', 'src/link/deep/b.ts', 'src/edited.ts'])
  })

  it('tells what changed while it begins to watch a new link', async () => {
    const { outside, project, stream, link, watch, settle, waitForStop, expectChanges } =
      createWatched()
    link('three', 'src/another')
    watch()
    await settle()
    stream.isHeld = true
    link('one', 'src/link')
    await waitForStop()
    link('two', 'src/another')
    project.write('src/edited.ts', 'changed')
    outside.write('one/deep/new.ts', '')
    stream.isHeld = false
    const names = ['link/a.ts', 'link/deep/b.ts', 'link/deep/new.ts', 'edited.ts']
    names.push('another/d.ts', 'another/c.ts')
    await expectChanges(names.map((name) => `src/${name}`))
    outside.write('two/c.ts', 'changed')
    outside.write('one/deep/b.ts', 'changed')
    await expectChanges(['src/another/c.ts', 'src/link/deep/b.ts'])
  })

  it('tells what changed if the stream is stopped again before it was seen to run', async () => {
    const { project, temporary, stream, link, watch, settle, waitForStop, expectChanges } =
      createWatched()
    watch()
    await settle()
    stream.isHeld = true
    link('one', 'src/one')
    await waitForStop()
    project.write('src/first.ts', '')
    // The next one runs, and has something to tell of the temporary directory, but has not yet.
    const isWaiting = () => expect(readdirSync(temporary)).toHaveLength(1)
    await vi.waitFor(isWaiting, { timeout: 20_000, interval: 1 })
    stream.isManual = true
    stream.isHeld = false
    stream.tick()
    const hasNews = () => expect(stream.hasNewsOf(temporary)).toBe(true)
    await vi.waitFor(hasNews, { timeout: 20_000, interval: 1 })
    link('two', 'src/two')
    stream.tick()
    expect(stream.isRunning).toBe(false)
    project.write('src/second.ts', '')
    stream.isManual = false
    const names = ['one/a.ts', 'one/deep/b.ts', 'two/c.ts', 'first.ts', 'second.ts']
    await expectChanges(names.map((name) => `src/${name}`))
  })

  it.runIf(!isWindows)(
    'notices that a link leads somewhere else if only the change of the old file is told',
    async () => {
      const { outside, stream, link, watch, settle, waitForStop, expectChanges } = createWatched()
      link('one/a.ts', 'src/a.ts')
      watch()
      await settle()
      stream.isHeld = true
      link('two', 'src/two')
      await waitForStop()
      link('three/d.ts', 'src/a.ts')
      stream.isManual = true
      stream.isHeld = false
      stream.tick()
      outside.write('one/a.ts', 'changed')
      stream.tick()
      stream.isManual = false
      await expectChanges(['src/a.ts', 'src/two/c.ts'])
      outside.write('three/d.ts', 'changed')
      await expectChanges(['src/a.ts'])
    },
  )

  it('tells what changed while it looks for that', async () => {
    const { project, stream, link, watch, expectChanges } = createWatched()
    stream.isHeld = true
    watch((name) => {
      // The watcher of the link was started just now.
      if (name === 'src/one/a.ts') project.write('src/edited.ts', 'changed')
    })
    link('one', 'src/one')
    stream.isHeld = false
    await expectChanges(['src/one/a.ts', 'src/one/deep/b.ts', 'src/edited.ts'])
  })

  it('tells what is in a directory that was moved', async () => {
    const { outside, project, watch, settle, expectChanges } = createWatched({
      'src/old/deep/g.ts': '',
      'src/next/f.ts': 'next',
    })
    watch()
    await settle()
    renameSync(project.path('src/old'), project.path('src/moved'))
    const [old, moved] = ['src/old', 'src/moved'].map((path) => [
      `${path}/f.ts`,
      `${path}/deep/g.ts`,
    ])
    await expectChanges([...old, ...moved])
    renameSync(project.path('src/next'), project.path('src/old'))
    await expectChanges(['src/next/f.ts', 'src/old/f.ts'])

    // In place of another one, before that is told.
    renameSync(project.path('src/old'), project.path('src/next'))
    renameSync(project.path('src/moved'), project.path('src/old'))
    await expectChanges([...old, ...moved, 'src/next/f.ts'])
    renameSync(project.path('src/old'), outside.path('old'))
    await expectChanges(old)
    renameSync(outside.path('old'), project.path('src/old'))
    await expectChanges(old)
  })

  it('tells what a link leads to if something else is put on its way', async () => {
    const { outside, link, watch, settle, expectChanges } = createWatched()
    const lead = (target: string) => writeLink(outside.path(target), outside.path('middle'))
    lead('one')
    link('middle', 'src/chain')
    watch()
    await settle()
    lead('two')
    await expectChanges(['src/chain/a.ts', 'src/chain/deep/b.ts', 'src/chain/c.ts'])
    outside.write('two/c.ts', 'changed')
    await expectChanges(['src/chain/c.ts'])
    lead('later')
    await expectChanges(['src/chain/c.ts'])
    outside.write('later/e.ts', '')
    await expectChanges(['src/chain/e.ts'])
    outside.write('later/e.ts', 'changed')
    await expectChanges(['src/chain/e.ts'])
  })

  it('looks for changes as long as the stream cannot be started', () => {
    vi.useFakeTimers()
    onTestFinished(() => void vi.useRealTimers())
    const { project, stream, changed } = createWatched()
    const errors: string[] = []
    const onError = (error: Error) => void errors.push(error.message)
    const onEach = (name: string) => void changed.add(name)
    const options = { onError, platform: 'darwin', watch: stream.watch } as const
    /** Waits so long, and tells what was found by then. */
    const changesAfter = (time: number) => {
      vi.advanceTimersByTime(time)
      const names = [...changed]
      changed.clear()
      return names
    }
    stream.isBroken = true
    watchFilesOf(project, onEach, options)
    changesAfter(100)
    expect(errors).toEqual([expect.stringMatching(/^EMFILE: /)])
    project.write('src/edited.ts', 'changed')
    expect(changesAfter(1100)).toEqual(['src/edited.ts'])
    const { length } = stream.started
    changesAfter(60_000)
    // It is not started again and again.
    expect(stream.started.length - length).toBeLessThan(60)
    expect(errors).toHaveLength(1)

    stream.isBroken = false
    changesAfter(20_000)
    expect(stream.isRunning).toBe(true)
    project.write('src/edited.ts', 'changed again')
    expect(changesAfter(20)).toEqual(['src/edited.ts'])
  })

  it('does not stop the stream for a link that leads to the same place', async () => {
    const { outside, project, stream, link, watch, settle, expectChanges } = createWatched()
    link('one', 'src/one')
    if (!isWindows) link('two/c.ts', 'src/c.ts')
    watch()
    await settle()
    const { length } = stream.started
    // One tick has to tell of both.
    stream.isManual = true
    link('one', 'src/one')
    if (!isWindows) link('two/c.ts', 'src/c.ts')
    stream.isManual = false
    project.write('src/edited.ts', 'changed')
    const changed = isWindows ? ['src/edited.ts'] : ['src/edited.ts', 'src/c.ts']
    await expectChanges(changed)
    expect(stream.started).toHaveLength(length)
    outside.write('one/a.ts', 'changed')
    outside.write('two/c.ts', 'changed')
    await expectChanges(isWindows ? ['src/one/a.ts'] : ['src/one/a.ts', 'src/c.ts'])
  })

  it('leaves nothing behind if it is closed before the stream runs', () => {
    const { project, temporary, stream, link, watch, changed } = createWatched()
    link('one', 'src/one')
    stream.isManual = true
    vi.useFakeTimers()
    onTestFinished(() => void vi.useRealTimers())
    const end = (watcher: { close(): void }) => {
      expect(vi.getTimerCount()).toBeGreaterThan(0)
      watcher.close()
      expect(vi.getTimerCount()).toBe(0)
      expect(stream.watchers.size).toBe(0)
      expect(readdirSync(temporary)).toEqual([])
    }
    end(watch())

    const watcher = watch()
    const { size } = stream.watchers
    vi.advanceTimersByTime(20)
    // It waits for news of a temporary directory.
    expect(stream.watchers.size).toBe(size + 1)
    expect(readdirSync(temporary)).toHaveLength(1)
    project.write('src/new.ts', '')
    end(watcher)
    stream.tick()
    vi.runAllTimers()
    expect([...changed]).toEqual([])
  })

  it('stays closed if it is closed by what it tells', async () => {
    const { outside, project, temporary, stream, link, watch, settle } = createWatched()
    /** Watches until something is told. Returns what waits for that. */
    const watchOnce = () => {
      const told: string[] = []
      const watcher = watch((name) => {
        told.push(name)
        watcher.close()
      })
      return async () => {
        await vi.waitFor(() => expect(told).not.toEqual([]), { timeout: 20_000, interval: 5 })
        // What it would still begin.
        await new Promise((resolve) => setImmediate(resolve))
        expect(told).toHaveLength(1)
        expect(stream.watchers.size).toBe(0)
        expect(readdirSync(temporary)).toEqual([])
      }
    }
    const expectFirstClosed = watchOnce()
    link('one', 'src/old/one')
    link('two', 'src/old/two')
    project.write('src/edited.ts', 'changed')
    await expectFirstClosed()

    const expectSecondClosed = watchOnce()
    await settle()
    // The watchers of both links are to be closed after the first file is told.
    renameSync(project.path('src/old'), outside.path('old'))
    await expectSecondClosed()
  })

  it('works without a temporary directory', async () => {
    const { project, temporary, stream, watch, changed } = createWatched()
    useTemporaryDirectory(join(temporary, 'missing'))
    stream.isHeld = true
    watch()
    project.write('src/new.ts', '')
    stream.isHeld = false
    const areFound = () => expect([...changed]).toEqual(['src/new.ts'])
    await vi.waitFor(areFound, { timeout: 20_000, interval: 5 })
  })

  it('works if the temporary directory is in one that is watched', async () => {
    const { project, stream, watch, expectChanges } = createWatched()
    mkdirSync(project.path('temporary'))
    useTemporaryDirectory(project.path('temporary'))
    stream.isManual = true
    watch()
    stream.tick()
    expect(stream.isRunning).toBe(true)
    const isWaiting = () => expect(readdirSync(project.path('temporary'))).toHaveLength(1)
    await vi.waitFor(isWaiting, { timeout: 20_000, interval: 1 })
    // If the stream still goes on, it tells of the temporary directory now.
    stream.isHeld = true
    stream.tick()
    stream.isManual = false
    project.write('src/new.ts', '')
    stream.isHeld = false
    await expectChanges(['src/new.ts'])
  })
})

describe('parseNgcArguments', () => {
  it.each([
    [[], 'check'],
    [['-p', 'a', '--noEmit'], 'check'],
    [['-w'], 'watch'],
    [['--watch', '-p', 'a'], 'watch'],
    [['--watch=true'], 'watch'],
    [['--watch', 'false'], 'check'],
    [['--watch', '--no-watch'], 'check'],
    [['--', '--watch'], 'check'],
    [['--watch', '--help'], 'help'],
    [['-h'], 'help'],
    [['--version'], 'version'],
    [['--missingTranslation', 'ignore'], 'check'],
    [['--missingTranslation=no'], 'error'],
    [['--missingTranslation='], 'error'],
    [['--missingTranslation'], 'error'],
    [['--missingTranslation', '--noEmit'], 'error'],
    [['--missingTranslation', '--', 'error'], 'error'],
  ])('%j', (args, action) => {
    expect(parseNgcArguments(args).action).toBe(action)
  })
})
