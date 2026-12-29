/** The type checker of the binding. */
import { existsSync, renameSync, symlinkSync } from 'node:fs'
import { EOL } from 'node:os'

import { describe, expect, it, vi } from 'vitest'

import { TypeChecker, typeCheckProject } from '../index.js'
import { swapCase } from '../vite-plugin/utils/case-sensitive.js'
import { createProject } from './type-check-project.js'

vi.setConfig({ testTimeout: 60_000 })

const angularVersion = { major: 22, minor: 3, patch: 3 }

describe('TypeChecker', () => {
  it('finds nothing in a project without errors', async () => {
    const { tsconfig } = createProject()
    const result = await new TypeChecker({ tsconfig, angularVersion }).check({ text: 'color' })
    expect(result).toEqual({
      diagnostics: [],
      text: '',
      isConfigured: true,
      errorCount: 0,
      warningCount: 0,
      exitCode: 0,
      files: expect.arrayContaining([tsconfig]),
    })
  })

  it('returns diagnostics as data', async () => {
    const project = createProject()
    // The position counts UTF-16 units: the emoji is two, and four bytes.
    project.write('src/app.html', '<h1>\u{1f600}</h1>\n<p>é</p><app-user [name]="count" />\n')
    const { diagnostics, errorCount, warningCount, exitCode, text } = await new TypeChecker({
      tsconfig: project.root,
      angularVersion,
    }).check()
    expect(diagnostics).toEqual([
      {
        code: 'TS2322',
        category: 'error',
        message: "Type 'number' is not assignable to type 'string'.",
        details: [],
        location: { file: project.path('src/app.html'), start: 31, end: 35, line: 2, column: 20 },
        relatedInformation: [
          {
            message: 'Error occurs in the template of component App.',
            location: expect.objectContaining({ file: project.path('src/app.ts'), line: 8 }),
          },
        ],
      },
    ])
    expect({ errorCount, warningCount, exitCode, text }).toEqual({
      errorCount: 1,
      warningCount: 0,
      exitCode: 1,
      text: '',
    })
  })

  it('returns the messages that explain a message', async () => {
    const project = createProject({
      'src/a.ts': 'const f: (a: string) => void = (a: number) => {}\nexport { f }\n',
    })
    const { tsconfig } = project
    const { diagnostics } = await new TypeChecker({ tsconfig, angularVersion }).check()
    expect(diagnostics).toHaveLength(1)
    expect(diagnostics[0].message.split('\n')).toEqual([
      "Type '(a: number) => void' is not assignable to type '(a: string) => void'.",
      "  Types of parameters 'a' and 'a' are incompatible.",
      "    Type 'string' is not assignable to type 'number'.",
    ])
    expect(diagnostics[0].details).toEqual([
      {
        text: "Types of parameters 'a' and 'a' are incompatible.",
        details: [{ text: "Type 'string' is not assignable to type 'number'.", details: [] }],
      },
    ])
  })

  it('returns the text of ngc, with and without colors', async () => {
    const { tsconfig } = createProject({ 'src/a.ts': 'export const a: string = 1\n' })
    const checker = new TypeChecker({ tsconfig, angularVersion })
    const color = await checker.check({ diagnostics: false, text: 'color' })
    expect(color.diagnostics).toEqual([])
    const lines = (...lines: string[]) => lines.map((line) => line + EOL).join('')
    expect(color.text).toBe(
      lines(
        "\x1b[96msrc/a.ts\x1b[0m:\x1b[93m1\x1b[0m:\x1b[93m14\x1b[0m - \x1b[91merror\x1b[0m\x1b[90m TS2322: \x1b[0mType 'number' is not assignable to type 'string'.",
        '',
        '\x1b[7m1\x1b[0m export const a: string = 1',
        '\x1b[7m \x1b[0m \x1b[91m             ~\x1b[0m',
      ),
    )
    const plain = await checker.check({ text: 'plain' })
    expect(plain.text).toBe(
      lines(
        "src/a.ts:1:14 - error TS2322: Type 'number' is not assignable to type 'string'.",
        '',
        '1 export const a: string = 1',
        '               ~',
      ),
    )
  })

  it('checks again after changes', async () => {
    const project = createProject()
    const { path, tsconfig } = project
    const checker = new TypeChecker({ tsconfig, angularVersion })
    const codes = async () => {
      const { diagnostics } = await checker.check()
      return diagnostics.map(({ code, location }) => `${code} ${location?.file}`)
    }
    expect(await codes()).toEqual([])

    project.edit('src/app.html', 'user()', 'count')
    checker.update({ changed: [path('src/app.html')] })
    expect(await codes()).toEqual([`TS2322 ${path('src/app.html')}`])

    // A text that is not on the disk yet, and a new file.
    checker.update({ files: { [path('src/app.html')]: '<app-user [name]="user()" />' } })
    project.write('src/new.ts', 'export const a: string = 1\n')
    checker.update({ changed: [path('src/new.ts')] })
    expect(await codes()).toEqual([`TS2322 ${path('src/new.ts')}`])

    // The file on the disk counts again.
    project.remove('src/new.ts')
    checker.update({ changed: [path('src/new.ts'), path('src/app.html')] })
    expect(await codes()).toEqual([`TS2322 ${path('src/app.html')}`])

    project.edit('tsconfig.json', '"strict": true', '"strict": tru')
    checker.update({ changed: [tsconfig] })
    expect(await checker.check()).toMatchObject({ isConfigured: false, exitCode: 1 })

    project.edit('tsconfig.json', '"strict": tru', '"strict": true')
    project.edit('src/app.html', 'count', 'user()')
    checker.update({ changed: [tsconfig, path('src/app.html')] })
    expect(await codes()).toEqual([])
  })

  it('names the files that a result depends on', async () => {
    const project = createProject({ 'package.json': '{}' })
    const { path, tsconfig } = project
    const checker = new TypeChecker({ tsconfig, angularVersion })
    const files = async () => (await checker.check()).files.sort()
    const all = ['package.json', 'src/app.html', 'src/app.ts', 'tsconfig.json'].map(path)
    expect(await files()).toEqual(all)
    expect((await checker.check({ files: false })).files).toEqual([])
    project.write('src/a.ts', "import type { B } from '../b'\nexport type A = B\n")
    project.write('b.ts', 'export type B = 1\n')
    checker.update({ changed: [path('src/a.ts'), path('b.ts')] })
    expect(await files()).toEqual([...all, path('b.ts'), path('src/a.ts')].sort())
    project.remove('src/a.ts')
    checker.update({ changed: [path('src/a.ts')] })
    expect(await files()).toEqual(all)

    // Whoever watches them has to see that the tsconfig is right again.
    project.write('tsconfig.json', '{ "extends": "./base.json", "include": ["src"] }')
    project.write('base.json', '{')
    checker.update({ changed: [tsconfig] })
    expect(await files()).toEqual([...all, path('base.json')].sort())
    const { isConfigured, files: known } = await new TypeChecker({ tsconfig }).check()
    expect(isConfigured).toBe(false)
    expect(known.sort()).toEqual([path('base.json'), path('package.json'), tsconfig])
  })

  it('puts files in the place of others, as the Angular CLI does', async () => {
    const project = createProject({
      'src/env.ts': "export const env = { name: 'dev' }\n",
      'src/env.prod.ts': 'export const env = { level: 1 }\n',
      'src/a.ts': "import { env } from './env'\nexport const a: number = env.level\n",
    })
    const { path, tsconfig } = project
    const options = { tsconfig, angularVersion }
    const codes = async (checker: TypeChecker) =>
      (await checker.check()).diagnostics.map(({ code }) => code)
    expect(await codes(new TypeChecker(options))).toEqual(['TS2339'])
    const fileReplacements = { [path('src/env.ts')]: path('src/env.prod.ts') }
    const checker = new TypeChecker({ ...options, fileReplacements })
    expect(await codes(checker)).toEqual([])
    project.edit('src/env.prod.ts', '1', "'1'")
    checker.update({ changed: [path('src/env.prod.ts')] })
    expect(await codes(checker)).toEqual(['TS2322'])
  })

  it('has only the errors of TypeScript with `jit`', async () => {
    const { write, tsconfig } = createProject({
      'src/app.html': '<app-user [name]="count" />',
    })
    const check = async (jit?: boolean) => {
      const checker = new TypeChecker({ tsconfig, angularVersion, jit })
      return (await checker.check()).diagnostics.map(({ code }) => code)
    }
    expect(await check()).toEqual(['TS2322'])
    expect(await check(true)).toEqual([])
    write('src/a.ts', 'export const a: string = 1\n')
    expect(await check(true)).toEqual(['TS2322'])
  })

  it('looks at all files after changes that nobody knows of', async () => {
    const project = createProject()
    const checker = new TypeChecker({ tsconfig: project.tsconfig, angularVersion })
    expect((await checker.check()).errorCount).toBe(0)
    project.edit('src/app.html', 'user()', 'count')
    checker.update({ isIncomplete: true })
    expect((await checker.check()).errorCount).toBe(1)
    project.edit('src/app.html', 'count', 'user()')
    project.write('src/new.ts', 'export const a: string = 1\nexport const b: string = 1\n')
    checker.update({ isIncomplete: true })
    expect((await checker.check()).errorCount).toBe(2)
  })

  it('sees a change with the check that is called after it', async () => {
    const { path, tsconfig } = createProject()
    const checker = new TypeChecker({ tsconfig, angularVersion })
    const before = checker.check()
    checker.update({ files: { [path('src/app.html')]: '<app-user [name]="count" />' } })
    const after = checker.check()
    expect((await after).errorCount).toBe(1)
    await before
  })

  it('starts with texts that are not on the disk', async () => {
    const { path, tsconfig } = createProject()
    const files = { [path('src/app.html')]: '<app-user [name]="count" />' }
    const { errorCount } = await new TypeChecker({ tsconfig, angularVersion, files }).check()
    expect(errorCount).toBe(1)
  })

  it('checks a linked package from a drive in another case', async () => {
    const project = createProject({
      'libs/lib/package.json': '{ "name": "lib", "types": "index.ts" }',
      'libs/lib/index.ts': "export { BadgeModule } from './badge.module'",
      'libs/lib/badge.ts': `import { Component, input } from '@angular/core'
        @Component({ selector: 'lib-badge', standalone: false, template: '{{ text() }}' })
        export class Badge {
          readonly text = input.required<string>()
        }`,
      'libs/lib/badge.module.ts': `import { NgModule } from '@angular/core'
        import { Badge } from './badge'
        @NgModule({ declarations: [Badge], exports: [Badge] })
        export class BadgeModule {}`,
      'src/a.ts': `import { Component } from '@angular/core'
        import { BadgeModule } from 'lib'
        @Component({ selector: 'app-a', imports: [BadgeModule], template: '<lib-badge [text]="1" />' })
        export class A {}`,
    })
    symlinkSync(project.path('libs/lib'), project.path('node_modules/lib'), 'junction')
    // `C:` in what the system says, and `c:` in some shells. There are no drives elsewhere.
    const swapDrive = (path: string) => path.replace(/^[a-z]:/i, swapCase)
    for (const spell of [(path: string) => path, swapDrive]) {
      const options = { tsconfig: spell(project.tsconfig), currentDirectory: spell(project.root) }
      const checker = new TypeChecker({ ...options, angularVersion })
      const check = async () => {
        const { diagnostics } = await checker.check()
        return diagnostics.map(({ code, location }) => [code, location?.file])
      }
      expect(await check()).toEqual([['TS2322', spell(project.path('src/a.ts'))]])
      project.edit('libs/lib/badge.ts', '<string>', '<number>')
      checker.update({ changed: [project.path('libs/lib/badge.ts')] })
      expect(await check()).toEqual([])
      project.edit('libs/lib/badge.ts', '<number>', '<string>')
    }
  })

  it('follows a rename that only changes the case', async () => {
    const project = createProject({
      'src/badge.ts': `import { Component } from '@angular/core'
        @Component({ selector: 'app-badge', template: '{{ missing }}' })
        export class Badge {}`,
      'src/a.ts': "export { Badge } from './Badge'\n",
    })
    const options = { tsconfig: project.tsconfig, angularVersion }
    const checker = new TypeChecker(options)
    const names = [project.path('src/badge.ts'), project.path('src/Badge.ts')] as const
    // Without an import that works, nothing is said about the templates.
    const wrong = [existsSync(names[1]) ? 'TS1261' : 'TS2307']
    const check = async () => {
      const result = await checker.check()
      // Whatever the system takes for the same file, it is as in a new process.
      expect(result).toEqual(await new TypeChecker(options).check())
      return result.diagnostics.map(({ code }) => code)
    }
    expect(await check()).toEqual(wrong)
    renameSync(...names)
    checker.update({ changed: [...names] })
    expect(await check()).toEqual(['TS2339'])
    renameSync(names[1], names[0])
    checker.update({ changed: [...names] })
    expect(await check()).toEqual(wrong)
  })

  it('throws for a path that is not absolute', async () => {
    const project = createProject()
    const options = { tsconfig: project.tsconfig, angularVersion }
    const checker = new TypeChecker(options)
    await checker.check()
    const wrong = [
      ['src/app.ts', () => checker.update({ changed: [project.path('src/app.ts'), 'src/app.ts'] })],
      ['', () => checker.update({ changed: [''] })],
      ['./app.html', () => checker.update({ files: { './app.html': '{{ missing }}' } })],
      ['app.ts', () => new TypeChecker({ ...options, files: { 'app.ts': '' } })],
      ['a.ts', () => new TypeChecker({ ...options, fileReplacements: { 'a.ts': '/b.ts' } })],
    ] as const
    for (const [path, run] of wrong) {
      expect(run).toThrow(`The path ${JSON.stringify(path)} is not absolute.`)
    }
    // Nothing of a call that throws is kept.
    expect(await checker.check()).toMatchObject({ errorCount: 0 })
  })

  it('takes options of the command line, which win over those of the tsconfig', async () => {
    const project = createProject({ 'src/a.ts': 'export function f(a) {}\n' })
    project.edit(
      'tsconfig.json',
      '"include"',
      '"angularCompilerOptions": { "strict": true }, "include"',
    )
    const check = (...args: string[]) =>
      new TypeChecker({ args, currentDirectory: project.root, angularVersion }).check()
    expect((await check()).diagnostics.map(({ code }) => code)).toEqual(['TS7006'])
    expect((await check('--strict', 'false')).diagnostics).toEqual([])
    expect(await check('--strictt')).toMatchObject({
      isConfigured: false,
      exitCode: 1,
      diagnostics: [{ code: 'TS5025', category: 'error' }],
    })
  })

  it('checks like the version of Angular', async () => {
    const { edit, tsconfig } = createProject({
      'src/app.html': '<app-user [name]="user() ?? \'\'" />',
    })
    const check = async (major: number, minor: number) => {
      const angularVersion = { major, minor, patch: 0 }
      const { diagnostics } = await new TypeChecker({ tsconfig, angularVersion }).check()
      return diagnostics.map(({ code, category }) => `${code} ${category}`)
    }
    expect(await check(22, 3)).toEqual([])
    // There the check is only made with `strictTemplates`, which is off if it is not set.
    expect(await check(21, 0)).toEqual([])
    edit('tsconfig.json', '{', '{ "angularCompilerOptions": { "strictTemplates": true },')
    expect(await check(22, 3)).toEqual([])
    expect(await check(21, 0)).toEqual(['NG8102 warning'])
  })
})

describe('typeCheckProject', () => {
  it('returns the path of the tsconfig', () => {
    const { root: currentDirectory, tsconfig, path } = createProject()
    const project = (options: object) => typeCheckProject({ currentDirectory, ...options })
    expect(project({})).toBe(tsconfig)
    expect(project({ tsconfig: '.' })).toBe(tsconfig)
    expect(project({ args: ['-p', 'src'] })).toBe(path('src/tsconfig.json'))
    expect(project({ args: ['-p', 'src'], tsconfig: 'tsconfig.app.json' })).toBe(
      path('tsconfig.app.json'),
    )
  })
})
