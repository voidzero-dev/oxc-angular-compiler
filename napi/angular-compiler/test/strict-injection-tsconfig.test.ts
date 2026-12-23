/**
 * The plugin compiles with its own `strictInjectionParameters` and
 * `strictStandalone` options, not with the tsconfig's `angularCompilerOptions`.
 * When the two differ, it warns once as the config is resolved, naming both
 * values, the one used, and how to align them.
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
  return warn.mock.calls
    .map(([message]) => message)
    .filter((message) => message.includes(option))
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
