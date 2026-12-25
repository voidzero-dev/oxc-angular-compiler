/** `oxc-ngc` against `ngc` of the installed `@angular/compiler-cli`. */
import { spawn, type SpawnOptions } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { parseNgcArguments } from '../vite-plugin/type-check/arguments.js'
import { createProject } from './type-check-project.js'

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
        new RegExp(`error TS500: Error: the type check needs [\\d.]+ GiB of ${what},.*ulimit ${option}`),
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

    // Not a source.
    project.write('src/b.js', '')
    project.edit('tsconfig.json', '"skipLibCheck": true', '"skipLibCheck": true, "a": 1')
    const unknown = "Unknown compiler option 'a'."
    expect(await next(unknown)).toEqual([changed, `error TS5023: ${unknown}`])
    expect(output.stdout).toBe('')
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
