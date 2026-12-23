/**
 * The plugin compiles with its own `strictInjectionParameters` and
 * `strictStandalone` options, not with the tsconfig's `angularCompilerOptions`.
 * When the two differ, it warns once as the config is resolved, naming both
 * values, the one used, and how to align them. The same for the other compiler
 * options that are plugin options.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { createLogger, resolveConfig, type InlineConfig } from 'vite'
import { afterAll, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []
afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

function tempRoot(files: Record<string, object>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-strict-di-')))
  roots.push(root)
  for (const [path, contents] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true })
    writeFileSync(join(root, path), JSON.stringify(contents))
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
    'warns once (%s) when it differs from the default',
    async (command) => {
      const root = tempRoot(NG_NEW)
      const logged = await warnings(root, { tsconfig: join(root, 'tsconfig.app.json') }, command)

      expect(logged).toHaveLength(1)
      expect(logged[0]).toContain('tsconfig.app.json')
      expect(logged[0]).toContain('angularCompilerOptions.strictInjectionParameters to true')
      expect(logged[0]).toContain(
        "the plugin's strictInjectionParameters option is false (its default)",
      )
      expect(logged[0]).toContain('this build uses false')
      expect(logged[0]).toContain('`strictInjectionParameters: true`')
    },
  )

  it('warns when it differs from the plugin option', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], angularCompilerOptions: { strictInjectionParameters: false } },
    })
    const logged = await warnings(root, {
      tsconfig: join(root, 'tsconfig.json'),
      strictInjectionParameters: true,
    })

    expect(logged).toHaveLength(1)
    expect(logged[0]).toContain('to false')
    expect(logged[0]).toContain('option is true.')
    expect(logged[0]).toContain('this build uses true')
    expect(logged[0]).toContain('`strictInjectionParameters: false`')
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

  it('does not warn when the default matches', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], angularCompilerOptions: { strictInjectionParameters: false } },
    })
    expect(await warnings(root, { tsconfig: join(root, 'tsconfig.json') })).toEqual([])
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
        plugins: [angular({ workspaceRoot: root })],
      },
      'serve',
      'production',
      'production',
      true,
    )
    expect(warn.mock.calls.filter(([m]) => m.includes('strictInjectionParameters'))).toEqual([])
    // The same config without preview warns.
    expect(await warnings(root, {})).toHaveLength(1)
  })

  it('does not warn in JIT mode, which does not use it', async () => {
    const root = tempRoot(NG_NEW)
    expect(await warnings(root, { tsconfig: join(root, 'tsconfig.app.json'), jit: true })).toEqual(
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
    expect(await warnings(root, {})).toHaveLength(1)
    expect(await warnings(root, {}, 'serve', { tsconfig: 'tsconfig.spec.json' })).toEqual([])
  })

  it("prefers the plugin's tsconfig over Vite's", async () => {
    const root = tempRoot({
      ...NG_NEW,
      'tsconfig.spec.json': {
        files: [],
        angularCompilerOptions: { strictInjectionParameters: false },
      },
    })
    const logged = await warnings(root, { tsconfig: join(root, 'tsconfig.app.json') }, 'serve', {
      tsconfig: 'tsconfig.spec.json',
    })
    expect(logged).toHaveLength(1)
    expect(logged[0]).toContain('tsconfig.app.json')
  })
})

describe('other compiler options in the tsconfig', () => {
  const ALL = {
    preserveWhitespaces: true,
    enableI18nLegacyMessageIdFormat: true,
    i18nPreserveWhitespaceForLegacyExtraction: false,
    forbidOrphanComponents: true,
    strictStandalone: true,
    compileNonExportedClasses: false,
    enableTemplateSourceLocations: true,
    legacyOptionalChaining: true,
  }
  const V22 = { major: 22, minor: 3, patch: 0 }
  const about = (root: string, options: PluginOptions, command: 'build' | 'serve' = 'build') =>
    warnings(root, options, command, {}, 'angularCompilerOptions')
  const project = (angularCompilerOptions: object) =>
    tempRoot({ 'tsconfig.json': { files: [], angularCompilerOptions } })

  it('warns for each that differs', async () => {
    const root = project(ALL)
    const logged = await about(root, { angularVersion: V22 })
    expect(logged.map((message) => /`(.*?)`/.exec(message)?.[1])).toEqual(
      Object.entries(ALL).map(([option, value]) => `${option}: ${value}`),
    )
    expect(await about(root, { angularVersion: V22, ...ALL })).toEqual([])
  })

  it('knows the default of legacyOptionalChaining', async () => {
    const v21 = { major: 21, minor: 0, patch: 0 }
    const legacy = project({ legacyOptionalChaining: true })
    const modern = project({ legacyOptionalChaining: false })
    expect(await about(legacy, { angularVersion: v21 })).toEqual([])
    expect(await about(modern, { angularVersion: V22 })).toEqual([])
    expect(await about(legacy, { angularVersion: V22 })).toHaveLength(1)
    expect(await about(modern, { angularVersion: v21 })).toHaveLength(1)
  })

  it('warns for partial compilation in a build', async () => {
    const root = project({ compilationMode: 'partial' })
    const [message, ...rest] = await about(root, {})
    expect(rest).toEqual([])
    expect(message).toContain("pass `compilationMode: 'partial'` to angular()")
    expect(await about(root, {}, 'serve')).toEqual([])
    expect(await about(root, { compilationMode: 'partial' })).toEqual([])
  })

  it('names an option the plugin does not have', async () => {
    const root = project({ i18nNormalizeLineEndingsInICUs: true })
    expect(await about(root, {})).toEqual([
      expect.stringContaining('i18nNormalizeLineEndingsInICUs to true, which the plugin does not'),
    ])
  })

  it('compiles with the plugin options', async () => {
    const compile = async (options: PluginOptions, modifier = 'export ') => {
      const plugin = angular({ angularVersion: V22, ...options }).find(
        (candidate) => candidate.name === '@oxc-angular/vite',
      )!
      const { handler } = plugin.transform as { handler: Function }
      const result = await handler.call(
        {
          error: ({ message }: { message: string }) => {
            throw new Error(message)
          },
          warn() {},
          addWatchFile() {},
        },
        `import { Component } from '@angular/core';
@Component({ selector: 'a', standalone: false, template: '{{ a?.b }}' })
${modifier}class A { a?: { b: string } }`,
        '/app/a.ts',
      )
      return result.code as string
    }
    expect(await compile({})).toContain('ctx.a?.b')
    expect(await compile({ legacyOptionalChaining: true })).toContain(
      '(ctx.a == null)? null: ctx.a.b',
    )
    await expect(compile({ strictStandalone: true })).rejects.toThrow(
      "Only standalone components/directives are allowed when 'strictStandalone' is enabled.",
    )
    expect(await compile({}, '')).toContain('defineComponent')
    expect(await compile({ compileNonExportedClasses: false }, '')).toContain('@Component({')
  })
})

describe('strictStandalone in the tsconfig', () => {
  it('warns in the same way', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], angularCompilerOptions: { strictStandalone: true } },
    })
    const tsconfig = join(root, 'tsconfig.json')
    const logged = await warnings(root, { tsconfig }, 'build', {}, 'strictStandalone')

    expect(logged).toHaveLength(1)
    expect(logged[0]).toContain('angularCompilerOptions.strictStandalone to true')
    expect(logged[0]).toContain("the plugin's strictStandalone option is false (its default)")
    expect(logged[0]).toContain('`strictStandalone: true`')
    expect(
      await warnings(root, { tsconfig, strictStandalone: true }, 'build', {}, 'strictStandalone'),
    ).toEqual([])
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
