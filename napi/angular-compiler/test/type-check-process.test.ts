/** The process that type checks, seen from the one that starts it. */
import { fork, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { existsSync, readFileSync } from 'node:fs'
import { pathToFileURL } from 'node:url'

import type { TypeCheckChanges } from '#binding'
import { describe, expect, it, onTestFinished, vi } from 'vitest'

import { swapCase } from '../vite-plugin/utils/case-sensitive.js'
import { TransformedTypeCheck } from '../vite-plugin/utils/transformed-type-check.js'
import { TypeCheckCrash, TypeCheckProcess } from '../vite-plugin/utils/type-check-process.js'
import { createProject } from './type-check-project.js'

const TIMEOUT = 60_000
vi.setConfig({ testTimeout: TIMEOUT })

const angularVersion = { major: 22, minor: 3, patch: 3 }
const FAKE = new URL('./fixtures/type-check-worker.mjs', import.meta.url)

function closed(process: TypeCheckProcess): TypeCheckProcess {
  onTestFinished(() => process.close())
  return process
}

/** A process with a script that does what the last text says. */
function fake(text: string) {
  const checker = closed(new TypeCheckProcess({ files: { '/0': text } }, undefined, FAKE))
  return {
    checker,
    change: (id: number, text: string) => checker.update({ files: { [`/${id}`]: text } }),
    /** The id of the process that checked, and the texts. */
    check: async () => {
      const [pid, ...texts] = (await checker.check()).text.split(' ')
      return { pid: Number(pid), texts: texts.join(' ') }
    },
  }
}

/**
 * Whether a process has not ended yet. One that has ended is still known to the system until its
 * parent asks how. If the parent has ended before, process 1 does that, and in a container it can
 * take its time.
 */
function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0)
    if (process.platform === 'win32') return true
    if (process.platform === 'linux') {
      // The state comes after the name, which can have anything in it.
      const stat = readFileSync(`/proc/${pid}/stat`, 'utf8')
      return !'ZX'.includes(stat[stat.lastIndexOf(')') + 2]!)
    }
  } catch {
    return false
  }
  const { error, stdout } = spawnSync('ps', ['-o', 'stat=', '-p', `${pid}`], { encoding: 'utf8' })
  if (error) throw error
  return /^\s*[^\sZ]/.test(stdout)
}

/** Waits for the end of a process, for as long as a test may take. */
const ended = (pid: number) => vi.waitFor(() => expect(isAlive(pid)).toBe(false), TIMEOUT)

describe('TypeCheckProcess', () => {
  it('type checks a project and checks it again after changes', async () => {
    const project = createProject()
    const { tsconfig } = project
    const checker = closed(new TypeCheckProcess({ tsconfig }, { text: 'plain' }))
    expect(checker.pid).toBeUndefined()
    expect(await checker.check()).toMatchObject({ exitCode: 0, diagnostics: [], text: '' })
    const { pid } = checker

    const html = project.path('src/app.html')
    project.edit('src/app.html', 'user()', 'count')
    checker.update({ changed: [html] })
    const result = await checker.check()
    expect(result.diagnostics).toMatchObject([
      { code: 'TS2322', location: { file: html, line: 2 } },
    ])
    expect(result.text).toMatch(/^src\/app\.html:2:12 - error TS2322: /)
    expect(checker.pid).toBe(pid)
    // Nothing changed.
    expect(await checker.check()).toBe(result)
  })

  it('follows files that come and go, and the tsconfig', async () => {
    const project = createProject()
    const { path, tsconfig } = project
    const checker = closed(new TypeCheckProcess({ tsconfig, angularVersion }))
    /** Says that these files changed, and returns what is found and where. */
    const follow = async (...files: string[]) => {
      checker.update({ changed: files.map(path) })
      const { diagnostics } = await checker.check()
      return diagnostics.map(({ code, location }) => [code, location?.file.slice(path('').length)])
    }
    expect(await follow()).toEqual([])
    const { pid } = checker

    // The files that the import and `templateUrl` lead to are not there yet.
    project.write(
      'src/late.ts',
      `import { Component } from '@angular/core'
      import { name } from './name'
      @Component({ selector: 'app-late', templateUrl: './late.html' })
      export class Late {
        name: string = name
      }`,
    )
    expect(await follow('src/late.ts')).toEqual([['TS2307', 'src/late.ts']])
    project.write('src/name.ts', 'export const name = 1')
    expect(await follow('src/name.ts')).toEqual([['TS2322', 'src/late.ts']])
    project.write('src/name.ts', "export const name = ''")
    expect(await follow('src/name.ts')).toEqual([['NG2008', 'src/late.ts']])
    project.write('src/late.html', '{{ missing }}')
    expect(await follow('src/late.html')).toEqual([['TS2339', 'src/late.html']])
    project.remove('src/late.html')
    expect(await follow('src/late.html')).toEqual([['NG2008', 'src/late.ts']])
    project.remove('src/late.ts')
    expect(await follow('src/late.ts')).toEqual([])

    project.write('src/a.ts', 'export function f(a) {}\n')
    expect(await follow('src/a.ts')).toEqual([['TS7006', 'src/a.ts']])
    project.edit('tsconfig.json', '"strict": true', '"strict": true, "noImplicitAny": false')
    expect(await follow('tsconfig.json')).toEqual([])
    expect(checker.pid).toBe(pid)
  })

  it('checks like the version of Angular that is installed for the project', async () => {
    const project = createProject({
      'app/tsconfig.json': `{
        "extends": "../tsconfig.json",
        "angularCompilerOptions": { "strictTemplates": true },
        "compilerOptions": { "paths": { "@angular/core": ["../node_modules/@angular/core"] } },
        "include": ["../src"]
      }`,
      'app/node_modules/@angular/core/package.json': '{ "version": "21.0.0" }',
      'src/app.html': '<app-user [name]="user() ?? \'\'" />',
    })
    const codes = async (tsconfig: string) => {
      const checker = closed(new TypeCheckProcess({ tsconfig: project.path(tsconfig) }))
      return (await checker.check()).diagnostics.map(({ code }) => code)
    }
    expect(await codes('tsconfig.json')).toEqual([])
    // Not a check of 22.3 any more.
    expect(await codes('app/tsconfig.json')).toEqual(['NG8102'])
  })

  it('starts another process after a crash, with the texts in memory', async () => {
    const { path, tsconfig } = createProject()
    const checker = closed(new TypeCheckProcess({ tsconfig, angularVersion }))
    checker.update({ files: { [path('src/app.html')]: '<app-user [name]="count" />' } })
    expect((await checker.check()).errorCount).toBe(1)
    const pid = checker.pid!
    checker.update({ files: { [path('src/a.ts')]: '' } })
    const check = checker.check()
    process.kill(pid, 'SIGKILL')
    expect((await check).errorCount).toBe(1)
    expect(checker.pid).not.toBe(pid)
  })

  it('knows a file by each way to write its path, as the type checker does', async () => {
    const { path, tsconfig } = createProject()
    const html = path('src/app.html')
    const other = existsSync(swapCase(html)) ? swapCase(html) : html
    const others = process.platform === 'win32' ? [other, html.replaceAll('/', '\\')] : [other]
    for (const other of others) {
      const wrong = '<app-user [name]="count" />'
      const checker = closed(new TypeCheckProcess({ tsconfig, files: { [other]: wrong } }))
      // Before there is a process, in one that has the text, and in the next one.
      checker.update({ files: { [html]: `${wrong}{{ missing }}` } })
      expect((await checker.check()).errorCount).toBe(2)
      checker.update({ files: { [other]: wrong } })
      expect((await checker.check()).errorCount).toBe(1)
      // The last one of two texts at the same time.
      checker.update({ files: { [other]: `${wrong}{{ missing }}`, [html]: wrong } })
      expect((await checker.check()).errorCount).toBe(1)
      checker.update({ changed: [html] })
      expect((await checker.check()).errorCount).toBe(0)
      const pid = checker.pid!
      checker.update({ changed: [] })
      process.kill(pid, 'SIGKILL')
      expect((await checker.check()).errorCount).toBe(0)
      expect(checker.pid).not.toBe(pid)
    }
  })

  it('compares paths as on Windows there', async () => {
    const platform = Object.getOwnPropertyDescriptor(process, 'platform')!
    Object.defineProperty(process, 'platform', { ...platform, value: 'win32' })
    onTestFinished(() => void Object.defineProperty(process, 'platform', platform))
    const texts = async (files: Record<string, string>, ...changes: TypeCheckChanges[]) => {
      const checker = closed(new TypeCheckProcess({ files }, undefined, FAKE))
      for (const change of changes) checker.update(change)
      return (await checker.check()).text.split(' ').slice(1).join(' ')
    }
    const files = { 'C:\\app\\main.ts': 'main', 'C:\\app\\ΟΔΟΣ.ts': 'street', 'C:\\İ.ts': 'dot' }
    expect(await texts(files)).toBe('main,street,dot')
    expect(await texts(files, { changed: ['C:/app/main.ts'] })).toBe('street,dot')
    expect(await texts(files, { changed: ['c:\\APP/Main.ts'] })).toBe('street,dot')
    // Each character alone: the last Σ of a word is not ς, and İ is no i.
    expect(await texts(files, { changed: ['C:/app/οδοσ.ts'] })).toBe('main,dot')
    expect(await texts(files, { changed: ['C:/app/οδος.ts', 'C:/i.ts', 'C:/i̇.ts'] })).toBe(
      'main,street,dot',
    )
    expect(await texts(files, { files: { 'c:/app/main.ts': 'new' } })).toBe('new,street,dot')
    // The name of a file is the one that came first, unless it is another file now.
    const names = { files: { 'c:/app/Main.ts': 'paths' } }
    const main = { 'C:/app/main.ts': 'main' }
    expect(await texts(main, names)).toBe('C:/app/main.ts')
    expect(await texts(main, { ...names, changed: ['C:/APP/main.ts'] })).toBe('c:/app/Main.ts')
  })

  it('throws for a path that is not absolute, and goes on as before', async () => {
    const { path, tsconfig } = createProject()
    const options = { tsconfig, angularVersion }
    const html = path('src/app.html')
    const wrong = '<app-user [name]="count" />'
    const checker = closed(new TypeCheckProcess(options))
    const refuse = () => {
      for (const [name, run] of [
        ['src/app.ts', () => checker.update({ changed: [html, 'src/app.ts'] })],
        ['', () => checker.update({ changed: [''] })],
        ['a.html', () => checker.update({ files: { [html]: '', 'a.html': wrong } })],
        ['app.ts', () => new TypeCheckProcess({ ...options, files: { 'app.ts': '' } })],
        ['a.ts', () => new TypeCheckProcess({ ...options, fileReplacements: { [html]: 'a.ts' } })],
      ] as const) {
        expect(run).toThrow(`The path ${JSON.stringify(name)} is not absolute.`)
      }
    }
    // Before there is a process, in one that has a text, and in the next one.
    refuse()
    expect((await checker.check()).errorCount).toBe(0)
    checker.update({ files: { [html]: wrong } })
    refuse()
    expect((await checker.check()).errorCount).toBe(1)
    const pid = checker.pid!
    checker.update({ changed: [] })
    process.kill(pid, 'SIGKILL')
    expect((await checker.check()).errorCount).toBe(1)
    expect(checker.pid).not.toBe(pid)
  })

  it('calls a file that is only in memory as before after a restart', async () => {
    const { path, tsconfig } = createProject({ 'src/b.ts': "import { a } from './New'\na.at(0)\n" })
    const file = path('src/New.ts')
    const isSame = existsSync(swapCase(path('src/b.ts')))
    const files = { [file]: "export const a = 'a'\n" }
    const checker = closed(new TypeCheckProcess({ tsconfig, files }))
    expect((await checker.check()).errorCount).toBe(0)
    checker.update({ files: { [isSame ? path('src/new.ts') : file]: "export const a = ['b']\n" } })
    const result = await checker.check()
    const pid = checker.pid!
    checker.update({ changed: [] })
    process.kill(pid, 'SIGKILL')
    expect(await checker.check()).toEqual(result)
    expect(checker.pid).not.toBe(pid)
  })

  it('never returns a result for files that have changed', async () => {
    const { check, change } = fake('slow a')
    const first = check()
    await vi.waitFor(async () => {}, 0)
    change(1, 'b')
    const second = check()
    change(2, 'c')
    const { texts } = await first
    expect(texts).toBe('slow a,b,c')
    expect(await second).toEqual(await first)
    change(1, 'd')
    expect((await check()).texts).toBe('slow a,d,c')
  })

  it('names a crash and does not start again before a change', async () => {
    const { checker, change, check } = fake('crash')
    const error = await checker.check().catch((error: unknown) => error)
    expect(error).toBeInstanceOf(TypeCheckCrash)
    expect((error as TypeCheckCrash).message).toMatch(
      /^The type checker crashed \((signal SIGABRT|exit code \d+)\)\.\nthread panicked at the disco$/,
    )
    expect(checker.pid).toBeUndefined()
    await expect(checker.check()).rejects.toBe(error)
    expect(checker.pid).toBeUndefined()

    change(1, 'crash again: crash')
    await expect(checker.check()).rejects.toThrow(TypeCheckCrash)
    change(1, 'fine')
    expect((await check()).texts).toBe('crash,fine')
  })

  it('tries once more if the process has been of use before', async () => {
    const { checker, change, check } = fake('fine')
    const { pid } = await check()
    process.kill(pid, 'SIGKILL')
    change(1, 'also')
    const after = await check()
    expect(after.texts).toBe('fine,also')
    expect(after.pid).not.toBe(pid)

    // The new process crashes too, and that is it.
    change(2, 'crash')
    await expect(checker.check()).rejects.toThrow(TypeCheckCrash)
    expect(checker.pid).toBeUndefined()
  })

  it('replaces a process that uses much more memory than at first', async () => {
    const { change, check } = fake('a')
    const { pid } = await check()
    change(1, 'grow')
    expect(await check()).toEqual({ pid, texts: 'a,grow' })
    await vi.waitFor(() => expect(isAlive(pid)).toBe(false), 2000)
    change(2, 'b')
    const after = await check()
    expect(after.texts).toBe('a,grow,b')
    expect(after.pid).not.toBe(pid)
  })

  it('says when memory ran out', async () => {
    await expect(fake('memory').checker.check()).rejects.toThrow(
      'The type checker ran out of memory (exit code 134).\nmemory allocation of 8 bytes failed',
    )
  })

  it('passes on an error without ending the process', async () => {
    const { checker, change, check } = fake('error')
    await expect(checker.check()).rejects.toThrow('something went wrong')
    const { pid } = checker
    change(1, 'fine')
    expect((await check()).pid).toBe(pid)
  })

  it('ends during a check', async () => {
    const { checker } = fake('slow slow slow slow slow slow slow slow slow slow')
    const check = checker.check()
    const pid = checker.pid!
    checker.close()
    await expect(check).rejects.toThrow('The type checker was closed.')
    await expect(checker.check()).rejects.toThrow('The type checker was closed.')
    await vi.waitFor(() => expect(isAlive(pid)).toBe(false), 2000)
  })

  describe('with a parent of its own', () => {
    /** Runs a script that has `checker`, for the project at `tsconfig`. */
    const script = (tsconfig: string, code: string) => `
      import { TypeCheckProcess } from ${JSON.stringify(new URL('../vite-plugin/utils/type-check-process.ts', import.meta.url).href)}
      const checker = new TypeCheckProcess({ tsconfig: ${JSON.stringify(tsconfig)} })
      ${code}`

    it('ends with it, and does not keep it from ending', () => {
      const { tsconfig } = createProject()
      const code = `
        const { exitCode } = await checker.check()
        console.log(exitCode, checker.pid)`
      const { status, stdout, stderr } = spawnSync(
        process.execPath,
        ['--input-type=module', '--eval', script(tsconfig, code)],
        { encoding: 'utf8', timeout: TIMEOUT },
      )
      expect({ status, stderr }).toEqual({ status: 0, stderr: '' })
      const [exitCode, pid] = stdout.trim().split(' ').map(Number)
      expect(exitCode).toBe(0)
      return ended(pid)
    })

    it('ends when it is killed, also during a check', async () => {
      const project = createProject()
      project.write(
        'parent.mjs',
        script(
          project.tsconfig,
          'void checker.check(); process.send(checker.pid); setInterval(() => {}, 1000)',
        ),
      )
      const parent = fork(pathToFileURL(project.path('parent.mjs')), { execArgv: [] })
      const [pid] = (await once(parent, 'message')) as [number]
      expect(isAlive(pid)).toBe(true)
      parent.kill('SIGKILL')
      await ended(pid)
    })

    it('works with loaders and an inspector', () => {
      const project = createProject()
      project.write('loader.mjs', "if (!process.send) console.log('loaded')")
      const loader = pathToFileURL(project.path('loader.mjs')).href
      const code = 'console.log((await checker.check()).exitCode)'
      const { status, stdout } = spawnSync(
        process.execPath,
        [
          '--inspect=0',
          '--import',
          loader,
          '--input-type=module',
          '--eval',
          script(project.tsconfig, code),
        ],
        { encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '--inspect-port=0' } },
      )
      expect({ status, stdout }).toEqual({ status: 0, stdout: 'loaded\n0\n' })
    })
  })
})

describe('TransformedTypeCheck', () => {
  it('transforms templates that change, also if nobody says which', async () => {
    const project = createProject()
    const { tsconfig } = project
    const transform = vi.fn((text: string) => text.replace('NAME', 'user()'))
    const checker = closed(new TransformedTypeCheck({ tsconfig }, {}, transform))
    const codes = async (changes: TypeCheckChanges = { isIncomplete: true }) => {
      checker.update(changes)
      return (await checker.check()).diagnostics.map(({ code }) => code)
    }
    const template = '<app-user [name]="NAME" />'
    project.write('src/app.html', template)
    expect(await codes()).toEqual([])
    project.write('src/app.html', template.replace('NAME', 'NAME + nobody'))
    expect(await codes()).toEqual(['TS2339'])
    // It is not checked with its last text.
    project.remove('src/app.html')
    expect(await codes()).toEqual(['NG2008'])
    project.write('src/app.html', template)
    expect(await codes()).toEqual([])
    project.write('src/app.html', template.replace('NAME', 'NAME + nobody'))
    expect(await codes({ changed: [project.path('src/app.html')] })).toEqual(['TS2339'])
    transform.mockClear()
    project.edit('src/app.ts', 'count = 1', 'count = 2')
    expect(await codes()).toEqual(['TS2339'])
    expect(transform).not.toHaveBeenCalled()
  })
})
