/**
 * The plugin compiles with the `angularCompilerOptions` of the tsconfig, as
 * `ngc` and `ng build` do. An option of the plugin with the same name wins:
 * when the two differ, it warns once as the config is resolved, naming both
 * values and the one used.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { rolldown } from 'rolldown'
import { createLogger, normalizePath, resolveConfig, type InlineConfig } from 'vite'
import { afterAll, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

function tempRoot(files: Record<string, string | object>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-strict-di-')))
  roots.push(root)
  for (const [path, contents] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true })
    writeFileSync(
      join(root, path),
      typeof contents === 'string' ? contents : JSON.stringify(contents),
    )
  }
  return root
}

/** The warnings about `option` the plugin logs while Vite resolves its config. */
async function warnings(
  root: string,
  options: PluginOptions,
  command: 'build' | 'serve' = 'serve',
  config: InlineConfig = {},
  option = 'strictInjectionParameters',
): Promise<string[]> {
  const logger = createLogger('silent')
  const warn = vi.spyOn(logger, 'warn')
  await resolveConfig(
    {
      root,
      configFile: false,
      customLogger: logger,
      plugins: [angular({ workspaceRoot: root, ...options })],
      ...config,
    },
    command,
  )
  return warn.mock.calls.map(([message]) => message).filter((message) => message.includes(option))
}

// As `ng new` writes them: the app config extends the workspace one.
const NG_NEW = {
  'tsconfig.json': { files: [], angularCompilerOptions: { strictInjectionParameters: true } },
  'tsconfig.app.json': { extends: './tsconfig.json', files: [] },
}

describe('strictInjectionParameters in the tsconfig', () => {
  it.each(['serve', 'build'] as const)(
    'warns once (%s) when it differs from the plugin option',
    async (command) => {
      const root = tempRoot(NG_NEW)
      const tsconfig = join(root, 'tsconfig.app.json')
      const logged = await warnings(root, { tsconfig, strictInjectionParameters: false }, command)

      expect(logged).toHaveLength(1)
      expect(logged[0]).toContain('tsconfig.app.json')
      expect(logged[0]).toContain('angularCompilerOptions.strictInjectionParameters to true')
      expect(logged[0]).toContain(
        "the plugin's strictInjectionParameters option is false, which this build uses",
      )
      expect(logged[0]).toContain('Remove the option from angular()')
    },
  )

  it('does not warn when the plugin option is not set', async () => {
    const root = tempRoot(NG_NEW)
    expect(await warnings(root, { tsconfig: join(root, 'tsconfig.app.json') })).toEqual([])
  })

  it('does not warn when the plugin option matches', async () => {
    const root = tempRoot(NG_NEW)
    expect(
      await warnings(root, {
        tsconfig: join(root, 'tsconfig.app.json'),
        strictInjectionParameters: true,
      }),
    ).toEqual([])
  })

  it('does not warn when the tsconfig does not set it', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], angularCompilerOptions: { strictTemplates: true } },
    })
    expect(
      await warnings(root, {
        tsconfig: join(root, 'tsconfig.json'),
        strictInjectionParameters: true,
      }),
    ).toEqual([])
  })

  it('does not warn when the tsconfig is missing', async () => {
    const root = tempRoot({})
    expect(await warnings(root, { tsconfig: join(root, 'tsconfig.app.json') })).toEqual([])
    expect(await warnings(root, {})).toEqual([])
  })

  it('does not warn for vite preview, which compiles nothing', async () => {
    const root = tempRoot(NG_NEW)
    const logger = createLogger('silent')
    const warn = vi.spyOn(logger, 'warn')
    await resolveConfig(
      {
        root,
        configFile: false,
        customLogger: logger,
        plugins: [angular({ workspaceRoot: root, strictInjectionParameters: false })],
      },
      'serve',
      'production',
      'production',
      true,
    )
    expect(warn.mock.calls.filter(([m]) => m.includes('strictInjectionParameters'))).toEqual([])
    // The same config without preview warns.
    expect(await warnings(root, { strictInjectionParameters: false })).toHaveLength(1)
  })

  it('does not warn in JIT mode, which does not use it', async () => {
    const root = tempRoot(NG_NEW)
    const tsconfig = join(root, 'tsconfig.app.json')
    expect(await warnings(root, { tsconfig, jit: true, strictInjectionParameters: false })).toEqual(
      [],
    )
  })

  it("reads Vite's tsconfig, else the root tsconfig.json, without the plugin's", async () => {
    const root = tempRoot({
      ...NG_NEW,
      'tsconfig.spec.json': {
        files: [],
        angularCompilerOptions: { strictInjectionParameters: false },
      },
    })
    const options = { strictInjectionParameters: false }
    expect(await warnings(root, options)).toHaveLength(1)
    expect(await warnings(root, options, 'serve', { tsconfig: 'tsconfig.spec.json' })).toEqual([])
  })

  it("prefers the plugin's tsconfig over Vite's", async () => {
    const root = tempRoot({
      ...NG_NEW,
      'tsconfig.spec.json': {
        files: [],
        angularCompilerOptions: { strictInjectionParameters: false },
      },
    })
    const options = {
      tsconfig: join(root, 'tsconfig.app.json'),
      strictInjectionParameters: false,
    }
    const logged = await warnings(root, options, 'serve', { tsconfig: 'tsconfig.spec.json' })
    expect(logged).toHaveLength(1)
    expect(logged[0]).toContain('tsconfig.app.json')
  })
})

const V21 = { major: 21, minor: 2, patch: 0 }
const V22 = { major: 22, minor: 3, patch: 0 }

const COMPONENT = (template: string) => `import { Component } from '@angular/core'
@Component({ selector: 'app-x', template: '${template}' })
export class X { a?: { b: string } }
`

/** Each option with a value that is not its default, and a file that it matters for. */
const OPTIONS = {
  preserveWhitespaces: [true, COMPONENT('<a></a>   <b></b>')],
  enableI18nLegacyMessageIdFormat: [true, COMPONENT('<p i18n>x</p>')],
  i18nPreserveWhitespaceForLegacyExtraction: [false, COMPONENT('<p i18n>  x  </p>')],
  i18nNormalizeLineEndingsInICUs: [
    true,
    `import { Component } from '@angular/core'
@Component({ selector: 'app-x', templateUrl: './icu.html' })
export class X { a = '' }
`,
    // The value of the ICU is only in the legacy ids of this message.
    { enableI18nLegacyMessageIdFormat: true },
  ],
  onlyExplicitDeferDependencyImports: [
    true,
    `import { Component } from '@angular/core'
import { Dep } from './dep'
@Component({ selector: 'app-x', imports: [Dep], template: '@defer { <app-dep /> }' })
export class X {}
`,
  ],
  forbidOrphanComponents: [true, COMPONENT('x')],
  strictInjectionParameters: [
    true,
    `import { Injectable } from '@angular/core'
@Injectable()
export class X { constructor(name: string) {} }
`,
  ],
  strictStandalone: [
    true,
    `import { Directive } from '@angular/core'
@Directive({ selector: '[x]', standalone: false })
export class X {}
`,
  ],
  compileNonExportedClasses: [
    false,
    `import { Injectable } from '@angular/core'
@Injectable()
class X {}
`,
  ],
  enableTemplateSourceLocations: [true, COMPONENT('<p>x</p>')],
  legacyOptionalChaining: [true, COMPONENT('{{ a?.b }}')],
} satisfies { [option in keyof PluginOptions]: [value: boolean, code: string, others?: object] }
type Option = keyof typeof OPTIONS
const NAMES = Object.keys(OPTIONS) as Option[]
const VALUES = Object.fromEntries(NAMES.map((name) => [name, OPTIONS[name][0]]))

const SOURCES = {
  'icu.html': '<p i18n>{a\r\n, select, x {y}}</p>',
  'dep.ts': `import { Component } from '@angular/core'
@Component({ selector: 'app-dep', template: 'dep' })
export class Dep {}
`,
}

/** What the plugin makes of `code` as a file in `root`: the output, or the errors. */
async function compile(
  root: string,
  code: string,
  options: PluginOptions = {},
  config: InlineConfig = {},
): Promise<string> {
  const plugins = [angular({ workspaceRoot: root, angularVersion: V22, ...options })]
  const resolved = await resolveConfig(
    { root, configFile: false, logLevel: 'silent', plugins, ...config },
    'build',
  )
  const plugin = resolved.plugins.find(({ name }) => name === '@oxc-angular/vite')!
  const { handler } = plugin.transform as { handler: Function }
  const context = {
    error: ({ message }: { message: string }) => {
      throw new Error(message)
    },
    warn() {},
    addWatchFile() {},
  }
  try {
    return (await handler.call(context, code, normalizePath(join(root, 'x.ts')))).code
  } catch (error) {
    return (error as Error).message
  }
}

describe('the compiler options of the tsconfig', () => {
  const project = (angularCompilerOptions: object) =>
    tempRoot({ ...SOURCES, 'tsconfig.json': { files: [], angularCompilerOptions } })
  const about = (root: string, options: PluginOptions, command: 'build' | 'serve' = 'build') =>
    warnings(root, options, command, {}, 'angularCompilerOptions')

  it.each(NAMES)('compiles with %s', async (name) => {
    const [value, code, others] = OPTIONS[name] as [boolean, string, object?]
    const root = project({ ...others, [name]: value })
    const unset = project({ ...others })
    const withOption = await compile(unset, code, { [name]: value })
    const withDefault = await compile(unset, code)
    expect(withOption).not.toBe(withDefault)

    expect(await compile(root, code)).toBe(withOption)
    expect(await compile(project({ ...others, [name]: !value }), code)).toBe(withDefault)
    // An option of the plugin wins, also with the value of the default.
    expect(await compile(root, code, { [name]: !value })).toBe(withDefault)
    expect(await compile(root, code, { [name]: undefined })).toBe(withOption)
  })

  it('warns for each that the plugin has with another value', async () => {
    const root = project(VALUES)
    expect(await about(root, { angularVersion: V22 })).toEqual([])
    expect(await about(root, { angularVersion: V22, ...VALUES })).toEqual([])
    const others = Object.fromEntries(NAMES.map((name) => [name, !VALUES[name]]))
    const logged = await about(root, { angularVersion: V22, ...others })
    expect(logged.map((message) => /option is \w+/.exec(message)?.[0])).toEqual(
      NAMES.map((name) => `option is ${!VALUES[name]}`),
    )
    NAMES.forEach((name, index) => {
      expect(logged[index]).toContain(`angularCompilerOptions.${name} to ${VALUES[name]}`)
    })
  })

  it('reads them as ngtsc does: with `extends`, and without other values', async () => {
    const [, code] = OPTIONS.forbidOrphanComponents
    const root = tempRoot({
      'base.json': { angularCompilerOptions: { forbidOrphanComponents: true } },
      'tsconfig.json': { extends: './base.json', files: [], references: [{ path: './app.json' }] },
      'app.json': {
        extends: './tsconfig.json',
        angularCompilerOptions: { forbidOrphanComponents: false },
      },
      'text.json': { files: [], angularCompilerOptions: { forbidOrphanComponents: 'true' } },
    })
    // As in the workspace of `ng new`, where `tsconfig.json` only lists the others.
    expect(await compile(root, code)).toContain('forbidOrphanRendering')
    const tsconfig = (name: string) => ({ tsconfig: join(root, name) })
    expect(await compile(root, code, tsconfig('app.json'))).not.toContain('forbidOrphanRendering')
    expect(await compile(root, code, tsconfig('text.json'))).not.toContain('forbidOrphanRendering')
    // Vite's own.
    expect(await compile(root, code, {}, tsconfig('app.json'))).not.toContain(
      'forbidOrphanRendering',
    )
  })

  it('ignores the ones that the installed Angular does not have yet', async () => {
    const optional = COMPONENT('{{ a?.b }}')
    const root = project({ legacyOptionalChaining: false, enableTemplateSourceLocations: true })
    const v21 = { angularVersion: V21 }
    expect(await compile(root, optional, v21)).toBe(await compile(project({}), optional, v21))
    expect(await about(root, { ...v21, legacyOptionalChaining: true })).toEqual([])
    // An option of the plugin is for every version.
    expect(await compile(root, optional, { ...v21, legacyOptionalChaining: false })).toContain(
      'ctx.a?.b',
    )
  })

  it('warns for partial compilation in a build', async () => {
    const root = project({ compilationMode: 'partial' })
    const [message, ...rest] = await about(root, {})
    expect(rest).toEqual([])
    expect(message).toContain("pass `compilationMode: 'partial'` to angular()")
    expect(await about(root, {}, 'serve')).toEqual([])
    expect(await about(root, { compilationMode: 'partial' })).toEqual([])
  })

  it('reads them without Vite, too', async () => {
    const [, code] = OPTIONS.forbidOrphanComponents
    const root = project({})
    writeFileSync(join(root, 'x.ts'), code)
    const input = {
      cwd: root,
      input: join(root, 'x.ts'),
      external: /^@angular\//,
      plugins: [angular({ angularVersion: V22 })],
    }
    const write = (forbidOrphanComponents: boolean) =>
      writeFileSync(
        join(root, 'tsconfig.json'),
        JSON.stringify({ angularCompilerOptions: { forbidOrphanComponents } }),
      )
    const chunk = async () => {
      const bundle = await rolldown(input)
      const { output } = await bundle.generate()
      await bundle.close()
      return output[0].code
    }
    expect(await chunk()).not.toContain('forbidOrphanRendering')
    write(true)
    expect(await chunk()).toContain('forbidOrphanRendering')
  })
})

describe('errors ngtsc reports for the options in the tsconfig', () => {
  const root = () =>
    tempRoot({
      'tsconfig.json': {
        files: [],
        angularCompilerOptions: { strictTemplates: false, extendedDiagnostics: {} },
      },
    })
  const message = 'tsconfig.json: error NG4003: Angular compiler option "extendedDiagnostics" is'

  it('fails a build', async () => {
    await expect(warnings(root(), {}, 'build')).rejects.toThrow(message)
  })

  it('logs them for the dev server', async () => {
    const logger = createLogger('silent')
    const error = vi.spyOn(logger, 'error')
    await warnings(root(), {}, 'serve', { customLogger: logger })
    expect(error).toHaveBeenCalledOnce()
    expect(error.mock.calls[0]![0]).toContain(message)
  })

  it('does not report them in JIT mode', async () => {
    expect(await warnings(root(), { jit: true }, 'build')).toEqual([])
  })
})
