/** `oxc-ngc` against `ngc` of the installed `@angular/compiler-cli`. */
import { spawn, type SpawnOptions } from 'node:child_process'
import {
  accessSync,
  chmodSync,
  constants,
  existsSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
} from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { parseNgcArguments } from '../vite-plugin/type-check/arguments.js'
import { watchFiles } from '../vite-plugin/type-check/watch-files.js'
import { createProject, type TypeCheckProject } from './type-check-project.js'

// `ngc` takes a few seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

const packageDirectory = join(import.meta.dirname, '..')
const OXC_NGC = join(packageDirectory, 'vite-plugin/type-check/ngc.ts')
const RUN_NGC = join(import.meta.dirname, 'fixtures/run-ngc.mjs')
const NGC = pathToFileURL(
  join(packageDirectory, 'node_modules/@angular/compiler-cli/bundles/src/bin/ngc.js'),
).href

interface Output {
  code: number | null
  stdout: string
  stderr: string
}

function start(
  args: string[],
  { command = process.execPath, ...options }: SpawnOptions & { command?: string } = {},
) {
  const child = spawn(command, args, { stdio: 'pipe', ...options })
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

const run = (script: string, args: string[], options: SpawnOptions = {}) =>
  start([script, ...args], options).ended

describe('oxc-ngc', () => {
  it('prints what ngc prints', async () => {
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
    const { child, output } = start([OXC_NGC, '--watch', '-p', project.root])
    onTestFinished(() => void child.kill())
    /** What is printed next, up to where the check is done, without colors. */
    const next = async (end = 'Watching for file changes.') => {
      const isDone = () => expect(output.stderr).toMatch(new RegExp(`${end}\\r?\\n\\n`))
      await vi.waitFor(isDone, { timeout: 20_000, interval: 20 })
      const text = stripVTControlCharacters(output.stderr)
      output.stderr = ''
      return text.split(/\r?\n/).filter((line) => /TS\d+: /.test(line))
    }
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
})

/** Watches a project, and collects the names of the files that it is told of. */
function watchFilesOf(project: TypeCheckProject) {
  const changed = new Set<string>()
  const onChange = (path: string) => {
    changed.add(path.replaceAll('\\', '/').slice(project.root.length + 1))
  }
  const isIgnored = (name: string) => name === 'node_modules'
  const watcher = watchFiles(project.root, isIgnored, onChange, () => {})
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
  return { waitFor }
}

describe('watchFiles', () => {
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
    rmSync(project.path('src/shared'))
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
  ])('%j', (args, action) => {
    expect(parseNgcArguments(args).action).toBe(action)
  })
})
