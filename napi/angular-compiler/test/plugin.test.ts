import { build, resolveConfig, type Plugin, type Rolldown } from 'vite'
import { describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'

const COMPONENT_SOURCE = `
  import { Component } from '@angular/core';

  @Component({
    selector: 'app-root',
    template: '<div class="container">Hello</div>',
    styles: ['.container { color: red; background: transparent; }'],
  })
  export class AppComponent {}
`

function getAngularPlugin() {
  const plugin = angular().find((candidate) => candidate.name === '@oxc-angular/vite')

  if (!plugin) {
    throw new Error('Failed to find @oxc-angular/vite plugin')
  }

  return plugin
}

async function callPluginHook<TArgs extends unknown[], TResult>(
  hook:
    | {
        handler: (...args: TArgs) => TResult
      }
    | ((...args: TArgs) => TResult)
    | undefined,
  ...args: TArgs
): Promise<TResult | undefined> {
  if (!hook) {
    return undefined
  }

  if (typeof hook === 'function') {
    return hook(...args)
  }

  return hook.handler(...args)
}

async function transformWithAutoMinify(
  build: { cssMinify?: boolean | string; minify?: boolean | string },
  resolvedBuild: { cssMinify?: boolean | string; minify?: boolean | string },
): Promise<string> {
  const plugin = getAngularPlugin()

  await callPluginHook(
    plugin.config as Plugin['config'],
    { build } as any,
    { command: 'build', mode: 'production' } as any,
  )
  await callPluginHook(
    plugin.configResolved as Plugin['configResolved'],
    {
      ...(await resolveConfig({ configFile: false }, 'build')),
      build: resolvedBuild,
      isProduction: true,
    } as any,
  )

  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }

  const result = await plugin.transform.handler.call(
    {
      error({ message }: { message: string }) {
        throw new Error(message)
      },
      warn() {},
    } as any,
    COMPONENT_SOURCE,
    'app.component.ts',
    {} as any,
  )

  if (!result || typeof result !== 'object' || !('code' in result)) {
    throw new Error('Expected transform result with code')
  }

  return result.code as string
}

async function transformWithAutoMinifyFromTransformContext(resolvedBuild: {
  cssMinify?: boolean | string
  minify?: boolean | string
}): Promise<string> {
  const plugin = getAngularPlugin()

  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }

  const result = await plugin.transform.handler.call(
    {
      environment: {
        config: {
          build: resolvedBuild,
        },
      },
      error({ message }: { message: string }) {
        throw new Error(message)
      },
      warn() {},
    } as any,
    COMPONENT_SOURCE,
    'app.component.ts',
    {} as any,
  )

  if (!result || typeof result !== 'object' || !('code' in result)) {
    throw new Error('Expected transform result with code')
  }

  return result.code as string
}

async function transformWithAutoMinifyFromOutputOptions(
  outputMinify: boolean | string,
  resolvedBuild: { cssMinify?: boolean | string; minify?: boolean | string },
): Promise<string> {
  const plugin = getAngularPlugin()

  await callPluginHook(
    plugin.outputOptions as Plugin['outputOptions'],
    {
      minify: outputMinify,
    } as any,
  )

  if (!plugin.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }

  const result = await plugin.transform.handler.call(
    {
      environment: {
        config: {
          build: resolvedBuild,
        },
      },
      error({ message }: { message: string }) {
        throw new Error(message)
      },
      warn() {},
    } as any,
    COMPONENT_SOURCE,
    'app.component.ts',
    {} as any,
  )

  if (!result || typeof result !== 'object' || !('code' in result)) {
    throw new Error('Expected transform result with code')
  }

  return result.code as string
}

describe('@oxc-angular/vite auto component style minification', () => {
  it('should prefer inline build.minify when auto is used', async () => {
    const code = await transformWithAutoMinify({ minify: false }, { cssMinify: true, minify: true })

    expect(code).toContain('.container[_ngcontent-%COMP%] { color: red; background: transparent; }')
  })

  it('should prefer inline build.cssMinify when auto is used', async () => {
    const code = await transformWithAutoMinify(
      { cssMinify: false, minify: true },
      { cssMinify: true, minify: true },
    )

    expect(code).toContain('.container[_ngcontent-%COMP%] { color: red; background: transparent; }')
  })

  it('should fall back to resolved config when inline build minify is not set', async () => {
    const code = await transformWithAutoMinify({}, { cssMinify: true, minify: true })

    expect(code).toContain('.container[_ngcontent-%COMP%]{color:red;background:0 0}')
  })

  it('should fall back to transform context build config when config hooks are skipped', async () => {
    const code = await transformWithAutoMinifyFromTransformContext({
      cssMinify: true,
      minify: true,
    })

    expect(code).toContain('.container[_ngcontent-%COMP%]{color:red;background:0 0}')
  })

  it('should prefer output minify when config hooks are skipped', async () => {
    const code = await transformWithAutoMinifyFromOutputOptions(false, {
      cssMinify: true,
      minify: true,
    })

    expect(code).toContain('.container[_ngcontent-%COMP%] { color: red; background: transparent; }')
  })
})

describe('@oxc-angular/vite decorator pre-check', () => {
  // The compiler takes a class decorator imported from `@angular/core` under
  // any name, so the quick text check that skips files without Angular
  // decorators must not skip `@Cmp(...)` or `@ng.Component(...)`.
  async function transform(source: string): Promise<string | undefined> {
    const plugin = getAngularPlugin()
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    const result = await plugin.transform.handler.call(
      {
        error({ message }: { message: string }) {
          throw new Error(message)
        },
        warn() {},
      } as any,
      source,
      'app.component.ts',
      {} as any,
    )
    return result && typeof result === 'object' && 'code' in result
      ? (result.code as string)
      : undefined
  }

  it.each([
    [
      'an aliased import',
      `import { Component as Cmp } from '@angular/core';
@Cmp({ selector: 'app-root', template: '' })
export class AppComponent {}`,
    ],
    [
      'a namespace import',
      `import * as ng from '@angular/core';
@ng.Component({ selector: 'app-root', template: '' })
export class AppComponent {}`,
    ],
  ])('compiles a component decorated through %s', async (_, source) => {
    expect(await transform(source)).toContain('ɵɵdefineComponent')
  })
})

describe('@oxc-angular/vite error reporting', () => {
  // Rollup shows only the message passed to `this.error`, so the location the
  // compiler puts in the help text has to be part of it.
  it('includes the location of a template parse error', async () => {
    const plugin = getAngularPlugin()
    if (!plugin.transform || typeof plugin.transform === 'function') {
      throw new Error('Expected plugin transform handler')
    }
    const source = `import { Component } from '@angular/core';
@Component({
  selector: 'app-root',
  template: \`
    <p>before</p>
    @if (on() {
  \`,
})
export class AppComponent {
  on() { return true; }
}`

    const reported: Rolldown.RollupError[] = []
    await plugin.transform.handler.call(
      {
        error(error: Rolldown.RollupError) {
          reported.push(error)
        },
        warn() {},
      } as any,
      source,
      'app.component.ts',
      {} as any,
    )

    expect(reported).toEqual([
      {
        message:
          'NG5002: Incomplete block "if". If you meant to write the @ character, you should use the "&#64;" HTML entity instead.\napp.component.ts:6:5',
        id: 'app.component.ts',
        loc: { file: 'app.component.ts', line: 6, column: 4 },
      },
    ])
  })
})

describe('@oxc-angular/vite compiled files', () => {
  // As in the Angular CLI, which loads `/\.[cm]?[jt]sx?$/`.
  it.each([
    ['/app/a.ts', true],
    ['/app/a.tsx', true],
    ['/app/a.mts', true],
    ['/app/a.cts', true],
    ['/app/my_node_modules/node_modules_copy/a.ts', true],
    ['/app/node_modules/lib/a.ts', false],
  ])('compiles %s: %j', async (file, compiled) => {
    const result = (await build({
      configFile: false,
      logLevel: 'silent',
      plugins: [
        {
          name: 'memory-file',
          resolveId: (id) => (id === file ? id : null),
          load: (id) => (id === file ? COMPONENT_SOURCE : null),
        },
        angular(),
      ],
      build: {
        write: false,
        minify: false,
        rolldownOptions: {
          input: file,
          external: /^@angular\//,
          preserveEntrySignatures: 'strict',
        },
      },
    })) as Rolldown.RolldownOutput
    expect(result.output[0].code.includes('ɵɵdefineComponent')).toBe(compiled)
  })
})
