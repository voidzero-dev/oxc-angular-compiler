/**
 * Component styles in real Vite builds.
 */
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { stripVTControlCharacters } from 'node:util'
import { runInThisContext } from 'node:vm'

import {
  build,
  createLogger,
  normalizePath,
  type InlineConfig,
  type Plugin,
  type Rolldown,
} from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []
const watchers: Rolldown.RolldownWatcher[] = []

afterEach(async () => {
  for (const watcher of watchers.splice(0)) await watcher.close()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

/** Writes `files` into a new project and returns its root. */
function createProject(files: Record<string, string>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'component-styles-')))
  roots.push(root)
  for (const [file, content] of Object.entries({ 'tsconfig.json': '{}', ...files })) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  return root
}

function config(root: string, options: PluginOptions = {}): InlineConfig {
  return {
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [
      angular({
        tsconfig: join(root, 'tsconfig.json'),
        workspaceRoot: root,
        zoneless: true,
        emitClassMetadata: false,
        ...options,
      }),
    ],
    build: {
      write: false,
      rolldownOptions: { input: join(root, 'main.ts'), external: [/^@angular\//, 'tslib'] },
    },
  }
}

async function buildOutput(inline: InlineConfig) {
  const result = (await build(inline)) as Rolldown.RolldownOutput | Rolldown.RolldownOutput[]
  return [result].flat()[0]!.output
}

/** The `styles` of the only component of the bundle. */
function componentStyles(output: Awaited<ReturnType<typeof buildOutput>>): string[] {
  const chunk = output.find((file) => file.type === 'chunk')!
  const styles = /\bstyles: ?(\[(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|`(?:[^`\\]|\\.)*`|[\s,])*\])/
  return runInThisContext(styles.exec(chunk.code)?.[1] ?? 'undefined') as string[]
}

/** The `styles` of the only component of `code`, with `<asset>` for each URL that it imports. */
function evaluatedStyles(code: string): string[] {
  const literal = '"(?:[^"\\\\]|\\\\.)*"|\'(?:[^\'\\\\]|\\\\.)*\'|`(?:[^`\\\\]|\\\\.)*`'
  const [, styles] = new RegExp(`\\bstyles: ?(\\[(?:${literal}|[\\s,+\\w$])*\\])`).exec(code)!
  const imports = new Proxy(
    {},
    { has: () => true, get: (_, name) => (typeof name === 'string' ? '<asset>' : undefined) },
  )
  const values = new Function('imports', `with (imports) { return ${styles} }`)(imports) as string[]
  // Since Vite 8.4, the bundler can put the URL of an asset right into the text.
  return values.map((css) => css.replace(/\/assets\/[\w-]+\.\w+/g, '<asset>'))
}

/** Starts `vite build --watch` in `root`. */
async function watchBuild(
  root: string,
  options: PluginOptions = {},
  css?: InlineConfig['css'],
  worker?: InlineConfig['worker'],
) {
  const inline = { ...config(root, { minifyComponentStyles: true, ...options }), css, worker }
  const watcher = (await build({
    ...inline,
    build: { ...inline.build, write: true, outDir: join(root, 'out'), watch: {} },
  })) as Rolldown.RolldownWatcher
  watchers.push(watcher)
  return {
    /** The end of the next build, or its error. */
    ended: () =>
      new Promise<void>((done, fail) => {
        const listener = (event: Rolldown.RolldownWatcherEvent) => {
          // `END` comes after `ERROR`, too.
          if (event.code !== 'BUNDLE_END' && event.code !== 'ERROR') return
          watcher.off('event', listener)
          if (event.code === 'ERROR') fail(event.error)
          else done()
        }
        watcher.on('event', listener)
      }),
    /** The `styles` of the only component of the last build. */
    styles: () => {
      const [file] = readdirSync(join(root, 'out/assets'))
      return componentStyles([
        { type: 'chunk', code: readFileSync(join(root, 'out/assets', file!), 'utf-8') },
      ] as never)
    },
  }
}

const component = (metadata: string) => `import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', ${metadata} })
export class A {}
(globalThis as any).a = A;
`

describe('component styles: minifier targets', () => {
  const css = `@media (max-width: 600px) { .a { top: 0; right: 0; bottom: 0; left: 0; color: rgba(0,0,0,.5) } }
.b { height: 100vh; height: 100dvh }
.c { .d { color: red; user-select: none } }
`

  // Vite minifies its own CSS with the same minifier.
  it.each([
    ['safari15'],
    [['chrome80', 'ios14.5', 'safari14.1']],
    ['es2020'],
    [['es6', 'node20', 'firefox30']],
    ['esnext'],
    [undefined],
  ])('gives the CSS Vite gives for cssTarget %j', async (cssTarget) => {
    const root = createProject({
      'main.ts': `import './global.css';
import { ViewEncapsulation } from '@angular/core';
${component("styleUrl: './a.css', encapsulation: ViewEncapsulation.None")}`,
      'a.css': css,
      'global.css': css,
    })
    const inline = config(root)
    const output = await buildOutput({ ...inline, build: { ...inline.build, cssTarget } })
    const global = output.find((file) => file.fileName.endsWith('.css')) as Rolldown.OutputAsset
    expect(componentStyles(output)).toEqual([String(global.source).trim()])
  })

  it('lowers scoped styles for the target', async () => {
    const root = createProject({ 'main.ts': component("styleUrl: './a.css'"), 'a.css': css })
    const inline = config(root)
    const output = await buildOutput({
      ...inline,
      build: { ...inline.build, cssTarget: 'safari15' },
    })
    expect(componentStyles(output)).toEqual([
      '@media (max-width:600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100vh;height:100dvh}.c[_ngcontent-%COMP%] .d[_ngcontent-%COMP%]{color:red;-webkit-user-select:none;user-select:none}',
    ])
  })
})

// The Angular CLI never rewrites it. What Lightning CSS writes instead for older browsers does not
// follow a dark mode that the app switches on, and is no colour without a `color-scheme` next to it.
describe('component styles: light-dark()', () => {
  const css = `@media (width <= 600px) { .a { inset: 0; color: light-dark(red, blue) } }
.b { user-select: none; .c { border: 1px solid light-dark(#aaa, #555) } }
`

  /** The styles of a component and of the app, which are the same, and the code. */
  async function buildStyles(
    options: PluginOptions,
    { css: cssOptions, build = {} }: Pick<InlineConfig, 'css' | 'build'> = {},
  ) {
    const root = createProject({
      'main.ts': `import './global.css';
import { ViewEncapsulation } from '@angular/core';
${component("styleUrl: './a.css', encapsulation: ViewEncapsulation.None")}`,
      'a.css': css,
      'global.css': css,
    })
    const inline = config(root, options)
    const output = await buildOutput({
      ...inline,
      css: cssOptions,
      build: { ...inline.build, ...build },
    })
    const global = output.find((file) => file.fileName.endsWith('.css')) as Rolldown.OutputAsset
    const { code } = output.find((file) => file.type === 'chunk')!
    return { global: String(global.source).trim(), code }
  }

  it.each<[PluginOptions, InlineConfig['css']]>([
    [{}, undefined],
    [{ jit: true }, undefined],
    [{ compilationMode: 'partial' }, undefined],
    [{}, { transformer: 'lightningcss' }],
  ])('stays, and other syntax is lowered, with %j and css: %j', async (options, cssOptions) => {
    const kept = await buildStyles(options, { css: cssOptions })
    // The browsers of Vite's default `build.cssTarget`
    const colors = '{color:light-dark(red,#00f);inset:0}'
    expect(kept.global).toBe(
      `@media (width<=600px){.a${colors}}.b{-webkit-user-select:none;user-select:none}.b .c{border:1px solid light-dark(#aaa,#555)}`,
    )
    expect(kept.code).toContain(kept.global)

    const old = await buildStyles(options, { css: cssOptions, build: { cssTarget: 'safari14' } })
    expect(old.global).toContain('@media (max-width:600px){.a{color:light-dark(red,#00f);top:0;')
    expect(old.code).toContain(old.global)
  })

  // `Features` of Lightning CSS
  const [NESTING, MEDIA_RANGE, LIGHT_DARK] = [1, 1 << 7, 1 << 20]

  it.each<[string, { include?: number; exclude?: number }, string[], string[]]>([
    ['safari14', { exclude: 0 }, ['--lightningcss-dark', '.b .c{'], ['light-dark(']],
    ['safari14', { exclude: NESTING }, ['--lightningcss-dark', '& .c{'], ['light-dark(']],
    ['esnext', { include: MEDIA_RANGE }, ['(max-width:600px)', 'light-dark(', 'inset:0'], []],
    ['esnext', { include: LIGHT_DARK }, ['--lightningcss-dark', '(width<=600px)'], ['light-dark(']],
  ])(
    'follows css.lightningcss of the user, cssTarget: %s, options: %j',
    async (cssTarget, lightningcss, found, missing) => {
      for (const options of [{}, { jit: true }, { compilationMode: 'partial' }] as const) {
        const { global, code } = await buildStyles(options, {
          css: { lightningcss },
          build: { cssTarget },
        })
        for (const text of found) expect(global).toContain(text)
        for (const text of missing) expect(global).not.toContain(text)
        expect(code).toContain(global)
      }
    },
  )
})

describe('component styles: preprocessing', () => {
  const partial = { 'styles/_theme.scss': '$c: rgb(1, 2, 3);' }

  it('compiles inline styles in the inline style language', async () => {
    const root = createProject({
      ...partial,
      'main.ts': `import { Component } from '@angular/core';
@Component({
  selector: 'a',
  template: '<style>.t { .u { top: 0 } }</style><b class="t"></b>',
  styles: ['@use "./styles/theme"; .a { .b { color: theme.$c } }'],
})
export class A {}
(globalThis as any).a = A;
`,
    })
    const inline = config(root, { inlineStylesExtension: 'scss', minifyComponentStyles: true })
    expect(componentStyles(await buildOutput(inline))).toEqual([
      '.a[_ngcontent-%COMP%] .b[_ngcontent-%COMP%]{color:#010203}',
      '.t[_ngcontent-%COMP%] .u[_ngcontent-%COMP%]{top:0}',
    ])
  })

  // `resourceNameToFileName` of the Angular CLI joins it to the component's directory.
  it.each([false, true])(
    'reads a URL with a leading slash next to the component, jit: %j',
    async (jit) => {
      const root = createProject({
        'main.ts': `export * from './sub/a';`,
        'sub/a.ts': component("styleUrl: '/a.css'").replace(
          "template: ''",
          "templateUrl: '/a.html'",
        ),
        'sub/a.html': '<b>template</b>',
        'sub/a.css': '.a { top: 0 }',
      })
      const output = await buildOutput(config(root, { jit }))
      const { code } = output.find((file) => file.type === 'chunk')!
      expect(code).toContain('template')
      expect(code).toContain('.a')
    },
  )

  // `getResourceLanguage` of the Angular CLI's plugin: the containing file ends with `.html`.
  it('reads style elements of an external template as CSS', async () => {
    const root = createProject({
      'main.ts': component("styles: '.a { top: 0 }'").replace(
        "template: ''",
        "templateUrl: './t/a.html'",
      ),
      't/a.html': '<style>@import "./b.css"; .t { .u { top: 0 } }</style>',
      't/b.css': '.b { top: 0 }',
    })
    const inline = config(root, { inlineStylesExtension: 'scss' })
    const output = await buildOutput({ ...inline, build: { ...inline.build, minify: false } })
    expect(componentStyles(output).map((style) => style.replace(/\s+/g, ' ').trim())).toEqual([
      '.a[_ngcontent-%COMP%] { top: 0; }',
      '.b[_ngcontent-%COMP%] { top: 0 } .t[_ngcontent-%COMP%] { .u[_ngcontent-%COMP%] { top: 0 } }',
    ])
  })

  it.each([
    ['a stylesheet', "styleUrl: './a.scss'", 'a.scss'],
    ['a partial', "styleUrl: './b.scss'", '_bad.scss'],
    ['a partial of an inline style', `styles: '@use "./bad";'`, '_bad.scss'],
  ])('fails the build for an error in %s', async (_, metadata, file) => {
    const root = createProject({
      'main.ts': component(metadata),
      'a.scss': '\n.a { color: $nope }',
      'b.scss': '@use "./bad";',
      '_bad.scss': '\n.a { color: $nope }',
    })
    const error = await buildOutput(config(root, { inlineStylesExtension: 'scss' })).then(
      () => undefined,
      (e: { errors: Rolldown.RollupError[] }) => e.errors[0]!,
    )
    expect(error?.message).toContain('Undefined variable.')
    expect(error?.message).toContain(`${join(root, file)} 2:13`)
    // Rolldown would print the line as one of main.ts.
    expect(error?.loc).toBeUndefined()
  })

  it('fails the build for an error in an inline style', async () => {
    const root = createProject({ 'main.ts': component("styles: ['.a { color: $nope }']") })
    await expect(buildOutput(config(root, { inlineStylesExtension: 'scss' }))).rejects.toThrow(
      `Failed to preprocess an inline style: ${normalizePath(join(root, 'main.ts'))}\n[sass] Error: Undefined variable.`,
    )
  })

  it('reports every error of a file, at the first', async () => {
    const root = createProject({
      'main.ts': component("styleUrl: './a.scss'").replace("template: ''", "template: '{{ a b }}'"),
      'a.scss': '.a { color: $nope }',
    })
    const error = await buildOutput(config(root)).catch((e) => e.errors[0])
    expect(error.message).toContain('Undefined variable.')
    expect(error.message).toContain("NG5002: Parser Error: Unexpected token 'b' at column 4")
    expect(error.message).toContain(`${join(root, 'a.scss')} 1:13`)
    // Sass's message shows its code already.
    expect(error.loc).toBeUndefined()
    expect(error.frame).toBe(`${normalizePath(join(root, 'main.ts'))}:2:40
1  |  import { Component } from '@angular/core';
2  |  @Component({ selector: 'a', template: '{{ a b }}', styleUrl: './a.scss' })
   |                                         ^
3  |  export class A {}
4  |  (globalThis as any).a = A;`)
  })

  it('rebuilds in watch mode when a partial changes', async () => {
    const root = createProject({
      ...partial,
      'styles/_inline.scss': '$c: rgb(1, 2, 3);',
      'main.ts': component(
        `styleUrl: './a.scss', styles: '@use "./styles/inline"; .i { color: inline.$c }'`,
      ),
      'a.scss': '@use "./styles/theme"; .a { color: theme.$c }',
    })
    const { ended, styles } = await watchBuild(root, { inlineStylesExtension: 'scss' })
    await ended()
    expect(styles()).toEqual([
      '.a[_ngcontent-%COMP%]{color:#010203}',
      '.i[_ngcontent-%COMP%]{color:#010203}',
    ])
    for (const [file, expected] of [
      ['_theme', ['.a[_ngcontent-%COMP%]{color:red}', '.i[_ngcontent-%COMP%]{color:#010203}']],
      ['_inline', ['.a[_ngcontent-%COMP%]{color:red}', '.i[_ngcontent-%COMP%]{color:red}']],
    ] as const) {
      writeFileSync(join(root, `styles/${file}.scss`), '$c: red;')
      // Not after the next build: a watcher may report more than the edit.
      await vi.waitFor(() => expect(styles()).toEqual(expected), { timeout: 20_000, interval: 100 })
    }
  }, 60_000)

  // Vite watches the ones that it emits or inlines itself.
  it.each<[string, string, PluginOptions]>([
    ['a library', 'a.png', { compilationMode: 'partial' }],
    ['a library, with JIT', 'a.png', { compilationMode: 'partial', jit: true }],
    ['an app, with a `#` in its path', 'c#/a.png', {}],
    ['an app', 'a.png', {}],
    ['an app, with JIT', 'a.png', { jit: true }],
  ])(
    'rebuilds in watch mode when a file of a url() changes: %s',
    async (_, file, options) => {
      const inlined = (text: string) => `base64,${Buffer.from(text).toString('base64')}`
      const code = () => {
        const dir = join(root, 'out/assets')
        return readdirSync(dir)
          .map((name) => readFileSync(join(dir, name), 'utf-8'))
          .join('\n')
      }
      const root = createProject({
        'main.ts': component(`styleUrl: './${dirname(file)}/a.css'`),
        [`${dirname(file)}/a.css`]: '.a { background: url(./a.png) }',
        [file]: 'png 1',
      })
      const { ended } = await watchBuild(root, options)
      await ended()
      const before = code()
      expect(before).toContain(inlined('png 1'))
      writeFileSync(join(root, file), 'png 2')
      await vi.waitFor(
        () => expect(code()).toBe(before.replace(inlined('png 1'), inlined('png 2'))),
        {
          timeout: 20_000,
          interval: 100,
        },
      )
    },
    60_000,
  )

  it.each([
    ['a template', "templateUrl: './new/a.html', styles: '.a { color: red }'", 'a.html', 'text'],
    ['a stylesheet', "template: '', styleUrl: './new/a.scss'", 'a.scss', '.a { color: red }'],
  ])(
    'rebuilds in watch mode when %s that is missing is created',
    async (_, meta, file, text) => {
      const root = createProject({ 'main.ts': component('').replace("template: '', ", meta) })
      const { ended, styles } = await watchBuild(root)
      await expect(ended()).rejects.toThrow(`Could not find`)

      const rebuilt = ended()
      // In place at once, with its directory.
      mkdirSync(join(root, 'tmp'))
      writeFileSync(join(root, 'tmp', file), text)
      renameSync(join(root, 'tmp'), join(root, 'new'))
      await rebuilt
      expect(styles()).toEqual(['.a[_ngcontent-%COMP%]{color:red}'])
    },
    60_000,
  )

  it('rebuilds in watch mode when a template that is missing in JIT mode is created', async () => {
    const root = createProject({
      'main.ts': component('').replace("template: ''", "templateUrl: './new/a.html'"),
    })
    const { ended } = await watchBuild(root, { jit: true })
    await expect(ended()).rejects.toThrow('Failed to read template')

    const rebuilt = ended()
    mkdirSync(join(root, 'tmp'))
    writeFileSync(join(root, 'tmp/a.html'), 'text-1')
    renameSync(join(root, 'tmp'), join(root, 'new'))
    await rebuilt
    const [file] = readdirSync(join(root, 'out/assets'))
    expect(readFileSync(join(root, 'out/assets', file!), 'utf-8')).toContain('text-1')
  }, 60_000)

  // Vite bundles a worker on its own, in a build that does not watch.
  it('rebuilds in watch mode when a template used in a web worker is edited', async () => {
    const root = createProject({
      'main.ts': "new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' })",
      'worker.ts': component('').replace("template: ''", "templateUrl: './a.html'"),
      'a.html': 'text-1',
    })
    const { rolldownOptions } = config(root).build!
    const { ended } = await watchBuild(root, {}, undefined, {
      format: 'es',
      plugins: () => config(root).plugins!,
      rolldownOptions: { external: rolldownOptions!.external },
    })
    const worker = () => {
      const file = readdirSync(join(root, 'out/assets')).find((name) => name.startsWith('worker'))
      return readFileSync(join(root, 'out/assets', file!), 'utf-8')
    }
    await ended()
    expect(worker()).toContain('text-1')

    const rebuilt = ended()
    writeFileSync(join(root, 'a.html'), 'text-2')
    await rebuilt
    expect(worker()).toContain('text-2')
  }, 20_000)

  it('finds a partial that was missing when the stylesheet is saved', async () => {
    // Like the Angular CLI, which only watches the file with the error.
    const root = createProject({
      'main.ts': component("styleUrl: './a.scss'"),
      'a.scss': '@use "./new"; .a { color: new.$c }',
    })
    const { ended, styles } = await watchBuild(root)
    await expect(ended()).rejects.toThrow("Can't find stylesheet to import")

    writeFileSync(join(root, '_new.scss'), '$c: red;')
    const rebuilt = ended()
    writeFileSync(join(root, 'a.scss'), '@use "./new"; .b { color: new.$c }')
    await rebuilt
    expect(styles()).toEqual(['.b[_ngcontent-%COMP%]{color:red}'])
  }, 60_000)

  it('compiles only what changed in watch mode', async () => {
    const root = createProject({
      'main.ts': component("styleUrl: './a.css'"),
      'a.css': '.a { color: red }',
    })
    const compiled: string[] = []
    const { ended, styles } = await watchBuild(
      root,
      {},
      {
        postcss: {
          plugins: [
            {
              postcssPlugin: 'compiled',
              Once: (css) => void compiled.push(css.toString()),
            },
          ],
        },
      },
    )
    await ended()
    const rebuilt = ended()
    writeFileSync(join(root, 'main.ts'), `${component("styleUrl: './a.css'")}console.log(1)`)
    await rebuilt
    expect(styles()).toEqual(['.a[_ngcontent-%COMP%]{color:red}'])
    expect(compiled).toEqual(['.a { color: red }'])
  }, 60_000)

  // As in a script that builds more than once, or a test harness.
  it('reads the files again in a second build with the same plugin', async () => {
    const root = createProject({
      'main.ts': component('').replace(
        "template: ''",
        "templateUrl: './a.html', styleUrl: './a.scss', styles: ['@use \"./partial\"; .i { left: partial.$left }']",
      ),
      'a.html': 'text-1',
      'a.scss': '@use "./partial"; .a { left: partial.$left }',
      '_partial.scss': '$left: 1px;',
    })
    const inline = config(root, { inlineStylesExtension: 'scss' })
    const expectOutput = async (text: string, left: string) => {
      const output = await buildOutput(inline)
      expect(output[0]!.type === 'chunk' && output[0]!.code).toContain(text)
      const styles = componentStyles(output)
      expect(styles).toHaveLength(2)
      for (const style of styles) expect(style).toContain(`left:${left}`)
    }
    await expectOutput('text-1', '1px')
    writeFileSync(join(root, 'a.html'), 'text-2')
    await expectOutput('text-2', '1px')
    writeFileSync(join(root, '_partial.scss'), '$left: 2px;')
    await expectOutput('text-2', '2px')
  })

  // The compiler imports the resources of a `jit: true` class in both modes.
  it.each([
    ['in JIT mode', { jit: true }, ''],
    ['of a component with `jit: true`', {}, 'jit: true, '],
    [
      'of a `jit: true` component of a library',
      { compilationMode: 'partial' as const },
      'jit: true, ',
    ],
  ])('compiles styles %s', async (_, options, metadata) => {
    const styles = `styleUrl: './a.scss', styles: ['.i { .j { content: "\`\${x}" } }']`
    const root = createProject({
      ...partial,
      'main.ts': component(metadata + styles).replace("template: ''", "templateUrl: './a.html'"),
      'a.html': '<p>text of a file</p>',
      'a.scss': '@use "./styles/theme"; .a { .b { color: theme.$c; } }',
    })
    const inline = config(root, { ...options, inlineStylesExtension: 'scss' })
    const output = await buildOutput({ ...inline, build: { ...inline.build, minify: false } })
    const { code } = output.find((file) => file.type === 'chunk')!
    expect(code).toContain(JSON.stringify('.a .b {\n  color: rgb(1, 2, 3);\n}'))
    expect(code).toContain(JSON.stringify('.i .j {\n  content: "`${x}";\n}'))
    expect(code).toContain('<p>text of a file</p>')
    expect(code).not.toContain('"angular:jit:')
  })

  it.each([
    [{}, {}, true],
    [{ minify: false }, {}, false],
    [{ cssMinify: false }, {}, false],
    [{ minify: false }, { minifyComponentStyles: true }, true],
  ])('minifies styles in JIT mode, build: %j, options: %j', async (build, options, minifies) => {
    const root = createProject({
      'main.ts': component("styleUrl: './a.css', styles: [':host ::ng-deep .i { color: red; }']"),
      'a.css': '@media (max-width: 600px) { :host(.a) .b { color: red; } }',
    })
    const inline = config(root, { jit: true, ...options })
    const output = await buildOutput({
      ...inline,
      build: { ...inline.build, cssTarget: 'safari15', ...build },
    })
    const { code } = output.find((file) => file.type === 'chunk')!
    const styles = minifies
      ? ['@media (max-width:600px){:host(.a) .b{color:red}}', ':host ::ng-deep .i{color:red}']
      : [
          '@media (max-width: 600px) { :host(.a) .b { color: red; } }',
          ':host ::ng-deep .i { color: red; }',
        ]
    for (const style of styles) expect(code).toContain(style)
  })

  it('fails a JIT build for an error in a style', async () => {
    for (const [metadata, name] of [
      ["styleUrl: './a.scss'", 'style: %/a.scss'],
      ["styles: '.a { color: $nope }'", 'an inline style: %/main.ts'],
    ]) {
      const root = createProject({
        'main.ts': component(metadata!),
        'a.scss': '.a { color: $nope }',
      })
      await expect(
        buildOutput(config(root, { jit: true, inlineStylesExtension: 'scss' })),
      ).rejects.toThrow(`Failed to preprocess ${name!.replace('%', normalizePath(root))}\n[sass]`)
    }
  })
})

describe('errors of a build', () => {
  async function printed(files: Record<string, string>, options?: PluginOptions): Promise<string> {
    const root = createProject(files)
    const error = await buildOutput(config(root, options)).then(
      () => new Error('no error'),
      (e: Error) => e,
    )
    // Colored on a terminal and in CI.
    const text = stripVTControlCharacters(error.message)
    const message = text.replaceAll(normalizePath(root), '<root>')
    return message.replace(/\n +at [\s\S]*$/, '').trim()
  }

  it('show the code of the template they are in', async () => {
    const message = await printed({
      'main.ts': component('').replace("template: ''", "templateUrl: './a.html'"),
      'a.html': '<p></p>\n\n<b>\n  {{ a b }}</b>\n<i></i>\n<u></u>\n<s></s>',
    })
    expect(message).toBe(`Build failed with 1 error:

[plugin @oxc-angular/vite] <root>/main.ts
RolldownError: NG5002: Parser Error: Unexpected token 'b' at column 4 in [ a b ] in <root>/a.html@3:2
./a.html:4:3
2  |  
3  |  <b>
4  |    {{ a b }}</b>
   |    ^
5  |  <i></i>
6  |  <u></u>`)
  })

  it('show the code of the component they are in', async () => {
    const message = await printed({ 'main.ts': component('').replace("'a'", '5 as any') })
    expect(message).toContain(`[plugin @oxc-angular/vite] <root>/main.ts:2:23
RolldownError: NG1010: selector must be a string Value is of type 'number'.
1  |  import { Component } from '@angular/core';
2  |  @Component({ selector: 5 as any, template: '',  })
   |                         ^
3  |  export class A {}`)
  })

  it.each([false, true])('show where the syntax is wrong, jit: %j', async (jit) => {
    const files = { 'main.ts': component('').replace('A {}', 'A { x = ; }') }
    const message = await printed(files, { jit })
    expect(message).toContain('[plugin @oxc-angular/vite] <root>/main.ts:3:21\n')
    expect(message).toContain('3  |  export class A { x = ; }\n   |                       ^')
  })
})

describe('component styles: warnings', () => {
  /** What a build of `files` warns of. */
  async function warnings(files: Record<string, string>, css?: InlineConfig['css']) {
    const root = createProject(files)
    const messages: string[] = []
    const customLogger = createLogger('silent')
    customLogger.warn = customLogger.warnOnce = (message) => void messages.push(message)
    await build({ ...config(root, { inlineStylesExtension: 'scss' }), css, customLogger })
    return messages
  }

  it('say nothing of the deprecations in packages, as in the Angular CLI', async () => {
    const files = {
      'main.ts': component("styleUrl: './a.scss'"),
      'a.scss': "@use 'old'; .a { top: 0 }",
      'node_modules/old/package.json': JSON.stringify({ name: 'old', sass: './index.scss' }),
      'node_modules/old/index.scss': "@import './part';",
      'node_modules/old/_part.scss': '.part { top: 0 }',
    }
    /** The files with a deprecation. Sass has a logger of its own. */
    const deprecations = async (style: string, options: { quietDeps?: boolean } = {}) => {
      const messages: string[] = []
      const logger = {
        warn: (message: string, { span }: { span?: { url?: URL } }) => {
          messages.push(`${/^Sass @import/.exec(message)} ${span?.url?.pathname.split('/').pop()}`)
        },
      }
      await warnings(
        { ...files, 'a.scss': style },
        { preprocessorOptions: { scss: { logger, ...options } } },
      )
      return messages
    }
    expect(await deprecations(files['a.scss'])).toEqual([])
    expect(await deprecations("@import 'old';")).toEqual(['Sass @import a.scss'])
    expect(await deprecations(files['a.scss'], { quietDeps: false })).toEqual([
      'Sass @import index.scss',
    ])
  })

  // `@tailwindcss/vite` does not see them.
  it('tell of at-rules of Tailwind CSS that nothing has compiled, once per file', async () => {
    const files = {
      'main.ts': `import './b'\n${component("styleUrls: ['./a.css'], styles: '.i { @apply flex; }'")}`,
      'b.ts': component("styleUrls: ['./a.css', './c.css']"),
      'a.css': "@reference 'tailwindcss'; .a { @apply underline; } .b { @apply flex; }",
      'c.css': '/* @apply is not used */ .c::before { content: "me@theme.com" }',
    }
    const messages = await warnings(files)
    const about = (file: string) => messages.filter((message) => message.includes(file))
    expect(messages).toHaveLength(2)
    expect(about('a.css still has @reference')).toHaveLength(1)
    expect(about('main.ts still has @apply')).toHaveLength(1)
    expect(messages[0]).toContain('@tailwindcss/postcss')

    const tailwind = {
      postcssPlugin: 'tailwind',
      AtRule: (rule: { name: string; remove(): void }) => {
        if (/^(?:apply|reference)$/.test(rule.name)) rule.remove()
      },
    }
    expect(await warnings(files, { postcss: { plugins: [tailwind as never] } })).toEqual([])
  })
})

describe('component styles: url()', () => {
  const LARGE = 'x'.repeat(5000)
  const SVG = `<svg xmlns="http://www.w3.org/2000/svg"><!--${LARGE}--></svg>`

  /** The emitted files by content, and the styles with their URLs evaluated. */
  async function buildUrls(
    files: Record<string, string>,
    options: PluginOptions = {},
    overrides: InlineConfig | ((root: string) => InlineConfig) = {},
  ) {
    const root = createProject(files)
    const inline = config(root, options)
    const extra = typeof overrides === 'function' ? overrides(root) : overrides
    const output = await buildOutput({
      ...inline,
      ...extra,
      plugins: [inline.plugins, extra.plugins],
      build: { ...inline.build, ...extra.build },
    })
    const chunk = output.find((file) => file.type === 'chunk')!
    const assets = output.filter((file) => file.type === 'asset').map((file) => file.fileName)
    return { code: chunk.code, map: chunk.map, assets }
  }

  it('emits the files next to the stylesheet that has the url()', async () => {
    const { code, assets } = await buildUrls({
      'main.ts': component(
        `styleUrl: './css/a.scss', styles: ['.i { background: url(img/i.png) }']`,
      ),
      'css/a.scss': '@use "./p/partial"; .a { background: url("./a b.png?v=1") }',
      'css/p/_partial.scss': ".p { background: url('./p.png') }",
      'css/a b.png': `1${LARGE}`,
      'css/p/p.png': `2${LARGE}`,
      'img/i.png': `3${LARGE}`,
    })
    expect(assets.map((file) => file.replace(/-[\w-]{8}\./, '.')).sort()).toEqual([
      'assets/a b.png',
      'assets/i.png',
      'assets/p.png',
    ])
    for (const file of assets) expect(code).toContain(`/${encodeURI(file)}`)
    expect(code).not.toContain('__OXC')
  })

  // A second binding of a name is no error for the bundler, which would take the module's.
  it('does not take a name of the module for the import', async () => {
    const { code, assets } = await buildUrls({
      'main.ts': `${component("styleUrl: './a.css'")}
const __ngStyleAsset0 = 'taken';
export const _ngStyleAsset = __ngStyleAsset0;
`,
      'a.css': '.a { background: url(./a.png) }',
      'a.png': LARGE,
    })
    expect(assets).toHaveLength(1)
    expect(code).toContain(`/${assets[0]}`)
    expect(code).not.toContain('url(\\"taken')
  })

  it('inlines small files', async () => {
    const { code, assets } = await buildUrls({
      'main.ts': component("styleUrl: './a.css'"),
      'a.css': '.a { background: url(./a.png) }',
      'a.png': 'small',
    })
    expect(assets).toEqual([])
    expect(code).toContain('data:image/png;base64,c21hbGw=')
  })

  it('keeps the fragment of a URL', async () => {
    const { code, assets } = await buildUrls(
      {
        'main.ts': component("styleUrl: './a.css'"),
        'a.css':
          '.a { mask: url(./a.svg#icon); } @font-face { font-family: f; src: url("f.eot?#iefix") }',
        'a.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
        'f.eot': LARGE,
      },
      {},
      { build: { minify: false } },
    )
    expect(assets).toHaveLength(2)
    const [css] = evaluatedStyles(code)
    expect(css).toContain('url("<asset>#icon")')
    expect(css).toContain('url("<asset>?#iefix")')
  })

  it.each([true, false])('writes a fragment as it is (minify: %j)', async (minify) => {
    const { code, assets } = await buildUrls(
      {
        'main.ts': component("styleUrl: './a.css'"),
        'a.css': `.a { background: url("./a.svg#svgView(viewBox(0,0,10,10))") }
.b { background: url("./a.svg#it's") }
.c { background: url('./a.svg#"q"') }
.d { background: url(./a.svg#a\\\\b\\)c) }
.e { background: url("./a.svg#50%") }`,
        'a.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
      },
      { minifyComponentStyles: minify },
      { build: { minify } },
    )
    // One file, imported once.
    expect(assets).toHaveLength(1)
    const [css] = evaluatedStyles(code)
    const urls = [...css!.matchAll(/url\("((?:[^"\\]|\\.)*)"\)/g)].map(([, url]) => url)
    expect(urls).toEqual([
      '<asset>#svgView(viewBox(0,0,10,10))',
      "<asset>#it's",
      '<asset>#\\"q\\"',
      '<asset>#a\\\\b)c',
      '<asset>#50%',
    ])
    expect(css!.match(/<asset>/g)).toHaveLength(5)
  })

  // The text of a token of the plugin: in the module, its template and its styles.
  it('leaves text of the project alone that looks like its own', async () => {
    const text = '__OXC_STYLE_ASSET_0__'
    const { code, assets } = await buildUrls({
      'main.ts': `import { Component } from '@angular/core';
@Component({ selector: 'a', templateUrl: './a.html', styleUrl: './a.css' })
export class A {
  text = "url('${text}') '${text}'";
}
(globalThis as any).a = A;
`,
      'a.html': `<p title="url('${text}')">"${text}"</p>`,
      'a.css': `.a { background: url(./a.png); content: "${text}" }`,
      'a.png': LARGE,
    })
    expect(assets).toHaveLength(1)
    expect(evaluatedStyles(code)).toEqual([
      `.a[_ngcontent-%COMP%]{content:"${text}";background:url("<asset>")}`,
    ])
    expect(code.split(text)).toHaveLength(6)
  })

  // `?` and `#` end the path of a module, so the file has no module.
  it.runIf(process.platform !== 'win32').each(['c#', 'c?'])(
    'inlines a file in a folder named %j',
    async (folder) => {
      const { code, assets } = await buildUrls({
        'main.ts': component(`styleUrl: './${folder}/a.css'`),
        [`${folder}/a.css`]: '.a { background: url(./a.png) } .b { mask: url(./a.svg#b) }',
        [`${folder}/a.png`]: LARGE,
        [`${folder}/a.svg`]: SVG,
      })
      expect(assets).toEqual([])
      const base64 = (content: string) => Buffer.from(content).toString('base64')
      expect(code).toContain(`data:image/png;base64,${base64(LARGE)}`)
      expect(code).toContain(`data:image/svg+xml;base64,${base64(SVG)}#b`)
    },
  )

  // As esbuild does.
  it('finds a file by the text of the URL first', async () => {
    const { code, assets } = await buildUrls({
      'main.ts': component("styleUrl: './a.css'"),
      'a.css': `.a { background: url("./a#b.png"), url(./c\\20 d.png), url("./c\\000020d.png") }`,
      'a#b.png': 'one',
      'c d.png': LARGE,
    })
    expect(assets).toEqual([expect.stringMatching(/^assets\/c d-.*\.png$/)])
    expect(evaluatedStyles(code)[0]).toContain(
      `url(data:image/png;base64,b25l),url("<asset>"),url("<asset>")`,
    )
  })

  // The minifier makes the `url()`s of an `image-set()` strings.
  it('replaces the URLs of an image-set()', async () => {
    const files = {
      'main.ts': component("styleUrl: './a.css'"),
      'a.css':
        '.a { background: image-set(url("./a.png") 1x, url(./b.svg#id) 2x, url("/c.png") 3x) }',
      'a.png': LARGE,
      'b.svg': SVG,
    }
    for (const minify of [true, false]) {
      const root = createProject(files)
      const inline = config(root)
      const output = await buildOutput({
        ...inline,
        build: { ...inline.build, minify, cssTarget: 'esnext' },
      })
      const code = output.find((file) => file.type === 'chunk')!.code
      const [a, b] = output.filter((file) => file.type === 'asset').map((file) => file.fileName)
      // The values of the variables that have the URLs.
      const urls = code.replace(/["`] ?\+ ?([\w$]+) ?\+ ?["`]/g, (_, name: string) => {
        const value = new RegExp(`\\b${name.replaceAll('$', '\\$')} ?= ?(["\`])(.*?)\\1`)
        return value.exec(code)![2]!
      })
      expect(urls.replaceAll('\\', '')).toContain(
        minify
          ? `image-set("/${a}" 1x,"/${b}#id" 2x,"/c.png" 3x)`
          : `image-set(url("/${a}") 1x, url("/${b}#id") 2x, url("/c.png") 3x)`,
      )
    }
  })

  // Also of the strings in it, as in Vite's own CSS. esbuild (the Angular CLI) leaves those as they are.
  it.each(['postcss', 'lightningcss'] as const)(
    'finds the files of an image-set() with css.transformer %s',
    async (transformer) => {
      const files: Record<string, string> = {
        'main.ts': component("styleUrls: ['./a.scss']"),
        'a.scss': `@import './theme/theme.css';
.a { background: image-set(url(./a.png) 1x, "b.png" type("image/png") 2x) }
.b::before { content: "a.png"; background: image-set(linear-gradient(red, blue) 1x, './c.png' 2x) }
@media (min-width: 1px) { .c { background: url(./own.png) } }`,
        'theme/theme.css': `@import "./deep/deep.css";
.t { background: image-set(url(theme.png) 1x, "./both.png" 2x) } .u { background: url("./both.png") }`,
        'theme/deep/deep.css':
          '@media print { .d { background: url(deep.png) } } @font-face { font-family: f; src: url(f.woff) }',
        // Not the ones to use.
        'both.png': `wrong${LARGE}`,
        'deep.png': `wrong${LARGE}`,
      }
      const used = [
        'a.png',
        'b.png',
        'c.png',
        'own.png',
        'theme/both.png',
        'theme/theme.png',
        'theme/deep/deep.png',
        'theme/deep/f.woff',
      ]
      for (const file of used) files[file] = `${file}${LARGE}`
      const inline = config(createProject(files))
      const output = await buildOutput({ ...inline, css: { transformer } })
      const emitted = output.filter((file) => file.type === 'asset').map((file) => file.source)
      expect(emitted.map((source) => String(source).replace(LARGE, '')).sort()).toEqual(used.sort())
      const { code } = output.find((file) => file.type === 'chunk')!
      expect(code).toMatch(/content: ?\\?"a\.png/)
      expect(code).not.toMatch(/image-set\([^)]*["(](?:\.\/)?[abc]\.png/)
    },
  )

  it('keeps a visitor of css.lightningcss', async () => {
    const files = {
      'main.ts': component("styleUrl: './a.scss'"),
      'a.scss': '@import "./theme/theme.css"; .a { width: 1px }',
      'theme/theme.css': '.t { width: 2px; background: url(t.png) }',
      'theme/t.png': LARGE,
    }
    const build = async (visitor: object) => {
      const inline = config(createProject(files), { minifyComponentStyles: true })
      const lightningcss = { visitor }
      return buildOutput({ ...inline, css: { transformer: 'lightningcss', lightningcss } })
    }
    const Length = ({ value }: { value: number }) => ({ unit: 'px', value: value * 10 })
    const output = await build({ Length })
    const { code } = output.find((file) => file.type === 'chunk')!
    expect(code).toContain('width:10px')
    expect(code).toContain('width:20px')
    expect(output.filter((file) => file.type === 'asset')).toHaveLength(1)
  })

  // As in Vite's own CSS, and in the Angular CLI: next to the file that has the `url()`.
  it('finds the files of stylesheets that are imported', async () => {
    const files: Record<string, string> = {
      'main.ts': component("styleUrls: ['./css/a.css', './css/b.scss']"),
      'css/a.css':
        '@import "../theme/theme.css";\n@import "lib/index.css";\n@import "../theme/x.scss";\n.a { background: url(own.png) }',
      'css/b.scss':
        '@use "../theme/part"; @use "../theme/plain"; @import url("../theme/theme.css");\n.b { .c { background: url(own.png) } }',
      'theme/theme.css':
        '@import "./deep/deep.css";\n.t { background: url(./both.png), url("theme only.png") }',
      'theme/deep/deep.css': '.d { background: url(../deep.png?v=1) }',
      'theme/x.scss': '$v: "./x.png"; .x { .y { background: url($v) } }',
      'theme/_part.scss': '.p { background: url(./part.png) }',
      'theme/plain.css': '.q { background: url(./plain.png) }',
      'node_modules/lib/index.css': '.l { src: url("./fonts/lib.woff") }',
      // Not the ones to use.
      'css/both.png': `wrong${LARGE}`,
      'css/part.png': `wrong${LARGE}`,
      'css/plain.png': `wrong${LARGE}`,
    }
    const used = [
      'css/own.png',
      'theme/both.png',
      'theme/theme only.png',
      'theme/deep.png',
      'theme/x.png',
      'theme/part.png',
      'theme/plain.png',
      'node_modules/lib/fonts/lib.woff',
    ]
    for (const file of used) files[file] = `${file}${LARGE}`
    for (const transformer of ['postcss', 'lightningcss'] as const) {
      for (const jit of [false, true]) {
        const root = createProject(files)
        const inline = config(root, { jit })
        const output = await buildOutput({ ...inline, css: { transformer } })
        const emitted = output.filter((file) => file.type === 'asset').map((file) => file.source)
        expect(emitted.map((source) => String(source).replace(LARGE, '')).sort()).toEqual(
          [...used].sort(),
        )
      }
    }
  })

  it('leaves other URLs as they are', async () => {
    const urls = [
      'url(/public.png)',
      'url(//cdn.test/a.png)',
      'url(https://cdn.test/a.png)',
      'url(data:image/png;base64,AAAA)',
      'url(#id)',
    ]
    const css = `/* url(./comment.png) */ .a { content: "url(./string.png)"; background: ${urls.join()} }`
    const { code } = await buildUrls(
      { 'main.ts': component("styleUrl: './a.css'"), 'a.css': css },
      { minifyComponentStyles: false },
    )
    for (const url of ['url(./string.png)', ...urls]) expect(code).toContain(url)
  })

  // The page has the files of `publicDir` below `base`, as in the CSS that Vite bundles.
  it('leads to a file of publicDir below the base', async () => {
    const other = ['url(/app/logo.png)', 'url(/not-there.png)', 'url(//cdn.test/logo.png)']
    const files = {
      'main.ts': component("styleUrl: './css/a.scss'"),
      'css/a.scss': `.a { background: url(/logo.png), url("/i/a b.svg?v=1#c"), ${other.join()} }`,
      'public/logo.png': 'png',
      'public/i/a b.svg': '<svg/>',
    }
    const inPage = (base: string) => [`url(${base}logo.png)`, `url(${base}i/a b.svg?v=1#c)`]
    /** The code with the URLs in the styles, without quotes and encoding. */
    const urls = async (options: PluginOptions, overrides: InlineConfig) => {
      const { code, assets } = await buildUrls(files, options, overrides)
      expect(assets).toEqual([])
      expect(code).not.toContain('__OXC')
      const values = new Map([...code.matchAll(/([\w$]+)=`([^`]*)`/g)].map(([, a, b]) => [a, b]))
      return code
        .replace(/`\+([\w$]+)\+`/g, (all, name: string) => values.get(name) ?? all)
        .replaceAll('%20', ' ')
        .replace(/\\?"(?=\))|(?<=url\()\\?"/g, '')
    }
    for (const options of [{}, { jit: true }, { emitClassMetadata: true }]) {
      const withBase = await urls(options, { base: '/app/' })
      for (const url of [...inPage('/app/'), ...other]) expect(withBase).toContain(url)
      const onCdn = await urls(options, { base: 'https://cdn.test/' })
      for (const url of [...inPage('https://cdn.test/'), ...other]) expect(onCdn).toContain(url)

      expect(await urls(options, { base: './' })).toContain('import.meta.url')
      const renderBuiltUrl = (file: string) => `https://files.test/${file}`
      const rendered = await urls(options, { experimental: { renderBuiltUrl } })
      expect(rendered).toContain('https://files.test/logo.png')
    }
    const library = await urls({ compilationMode: 'partial' }, { base: '/app/' })
    for (const url of inPage('/')) expect(library).toContain(url)
    for (const url of inPage('/')) expect(await urls({}, {})).toContain(url)
    const noPublicDir = await urls({}, { base: '/app/', publicDir: false })
    for (const url of inPage('/')) expect(noPublicDir).toContain(url)
  })

  // The code of these modules has an id in it that goes by the order in which files are loaded.
  it('has no imported file in the source map', async () => {
    const files = {
      'main.ts': component(
        "styles: '.a { background: url(./a.svg), url(./a.svg#b), url(/logo.png) }'",
      ),
      'a.svg': SVG,
      'public/logo.png': 'png',
    }
    for (const options of [{}, { emitClassMetadata: true }, { jit: true }]) {
      const { map, assets } = await buildUrls(files, options, {
        base: '/app/',
        build: { sourcemap: true },
      })
      expect(assets.filter((file) => file.endsWith('.svg'))).toHaveLength(1)
      expect(map!.sources.filter((source) => !source!.endsWith('main.ts'))).toEqual([])
      expect(map!.sourcesContent).toHaveLength(1)
      expect(map!.sourcesContent![0]).toBe(files['main.ts'])
    }
  })

  it('warns about a file that does not exist', async () => {
    const warnings: string[] = []
    const collect: Plugin = {
      name: 'collect-warnings',
      options: (options) => ({ ...options, onLog: (_, log) => void warnings.push(log.message) }),
    }
    const { code } = await buildUrls(
      {
        'main.ts': component("styleUrl: './a.css'"),
        'a.css': '.a { background: url(./nope.png) }',
      },
      { minifyComponentStyles: false },
      { plugins: [collect] },
    )
    expect(code).toContain('url(./nope.png)')
    expect(warnings.join('\n')).toContain('./nope.png referenced in')
  })

  it('resolves an alias', async () => {
    const { assets } = await buildUrls(
      {
        'main.ts': component("styleUrl: './css/a.css'"),
        'css/a.css': '.a { background: url(@img/a.svg) }',
        'img/a.svg': SVG,
      },
      {},
      (root) => ({ resolve: { alias: { '@img': join(root, 'img') } } }),
    )
    expect(assets).toEqual([expect.stringMatching(/^assets\/a-.*\.svg$/)])
  })

  it('works with class metadata, a relative base and in JIT mode', async () => {
    const files = {
      'main.ts': component("styleUrl: './a.css'"),
      'a.css': ".a { background: url(./a.svg) } .b { content: '\"' }",
      'a.svg': SVG,
    }
    for (const options of [{ emitClassMetadata: true }, { jit: true }]) {
      const { code, assets } = await buildUrls(files, options, { base: './' })
      expect(assets).toHaveLength(1)
      expect(code).toContain(assets[0]!.replace('assets/', ''))
      expect(code).toContain('import.meta.url')
      expect(code).not.toContain('__OXC')
    }
  })

  // ng-packagr does, too: the linker reads the styles of a library as strings.
  it('inlines the files of a library', async () => {
    const { code, assets } = await buildUrls(
      {
        'main.ts': component("styleUrl: './a.css'"),
        'a.css': '.a { background: url(./a.svg) }',
        'a.svg': SVG,
      },
      { compilationMode: 'partial' },
    )
    expect(assets).toEqual([])
    expect(code).toContain(`data:image/svg+xml;base64,${Buffer.from(SVG).toString('base64')}`)
  })
})
