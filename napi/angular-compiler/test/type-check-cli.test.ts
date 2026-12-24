/** `oxc-ngc` against `ngc` of the installed `@angular/compiler-cli`. */
import { spawn, type SpawnOptions } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { stripVTControlCharacters } from 'node:util'

import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { parseNgcArguments } from '../vite-plugin/type-check/arguments.js'
import { createProject, type TypeCheckProject } from './type-check-project.js'

// `ngc` takes a few seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

const packageDirectory = join(import.meta.dirname, '..')
const OXC_NGC = join(packageDirectory, 'vite-plugin/type-check/ngc.ts')
const NGC = join(packageDirectory, 'node_modules/@angular/compiler-cli/bundles/src/bin/ngc.js')

interface Output {
  code: number | null
  stdout: string
  stderr: string
}

function start(script: string, args: string[], options: SpawnOptions) {
  const child = spawn(process.execPath, [script, ...args], { stdio: 'pipe', ...options })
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
  start(script, args, options).ended

describe('oxc-ngc', () => {
  const app = "import { App } from './app'\nexport const app: App = 1\n"
  const cases: [string, Record<string, string>, ((project: TypeCheckProject) => string[])?][] = [
    ['a project without errors', {}],
    ['an error in a template', { 'src/app.html': '<app-user [name]="count" />\n' }],
    ['an error of TypeScript', { 'src/a.ts': app }],
    ['errors of both', { 'src/a.ts': app, 'src/app.html': '<app-user [name]="count" />\n' }],
    ['the path of a tsconfig', { 'src/a.ts': app }, ({ tsconfig }) => ['--project', tsconfig]],
    ['--pretty false', { 'src/a.ts': app }, () => ['--pretty', 'false']],
    ['a tsconfig that is not JSON', { 'tsconfig.json': '{ "files": [ }' }],
    ['a directory without a tsconfig', {}, () => ['-p', 'src']],
    ['no tsconfig', {}, () => ['-p', 'tsconfig.app.json']],
    ['an unknown option', {}, () => ['--stricttt']],
    [
      'an option that wins',
      { 'src/a.ts': 'export let a: string = null\n' },
      () => ['--strictNullChecks', 'false'],
    ],
    ['no files', { 'tsconfig.json': '{ "files": [] }' }],
    [
      'a solution',
      { 'tsconfig.json': '{ "files": [], "references": [{ "path": "./tsconfig.app.json" }] }' },
    ],
  ]

  it.concurrent.for(cases)('prints what ngc prints: %s', async (testCase, context) => {
    const { expect, onTestFinished } = context
    const [, files, args] = testCase
    const project = createProject(files, onTestFinished)
    const all = [...(args?.(project) ?? []), '--noEmit']
    const options = { cwd: project.root }
    const [ours, theirs] = await Promise.all([run(OXC_NGC, all, options), run(NGC, all, options)])
    // Where in `ngc` the error was thrown.
    theirs.stderr = theirs.stderr.replace(/\n    at .*/g, '')
    expect(ours).toEqual(theirs)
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

  it('watches the directory of the tsconfig', async () => {
    const project = createProject()
    const { child, output } = start(OXC_NGC, ['--watch', '-p', project.root], {})
    onTestFinished(() => void child.kill())
    /** What is printed next, up to where the check is done, without colors. */
    const next = async (end = 'Watching for file changes.') => {
      const isDone = () => expect(output.stderr).toContain(`${end}\n\n`)
      await vi.waitFor(isDone, { timeout: 20_000, interval: 20 })
      const text = stripVTControlCharacters(output.stderr)
      output.stderr = ''
      return text.split('\n').filter((line) => /TS\d+: /.test(line))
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
