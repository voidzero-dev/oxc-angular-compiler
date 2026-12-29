/**
 * Decorators of JavaScript, which a project has without `experimentalDecorators`: TypeScript has
 * to lower them, as it does for ngtsc. The calls that the tests expect are those of a build of
 * ngtsc 22.3.4 for the same files, in AOT and JIT.
 */
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createRequire, SourceMap, type SourceMapPayload } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

import '@angular/compiler'
import { Injector, runInInjectionContext } from '@angular/core'
import { rolldown } from 'rolldown'
import { build, createServer, type InlineConfig, transformWithOxc } from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { mayHaveDecorator } from '../vite-plugin/angular-native-decorators-plugin.js'
import { angular, type PluginOptions } from '../vite-plugin/index.js'
import * as tsconfigUtils from '../vite-plugin/utils/tsconfig.js'

vi.mock(import('../vite-plugin/utils/tsconfig.js'), async (original) => {
  const module = await original()
  return { ...module, projectTypescript: vi.fn(module.projectTypescript) }
})
const projectTypescript = vi.mocked(tsconfigUtils.projectTypescript)
vi.mock(import('vite'), async (original) => {
  const module = await original()
  return { ...module, transformWithOxc: vi.fn(module.transformWithOxc) }
})

const roots: string[] = []

afterEach(() => {
  projectTypescript.mockClear()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

const DECO = `export const calls: unknown[] = [];
export function config(name: string) {
  return (_: undefined, context: any): any => {
    calls.push([name, context.kind, context.name]);
    context.addInitializer(function (this: any) { calls.push([name, 'init', this[context.name]]); });
    return (initial: unknown) => name + ' ' + initial;
  };
}
export function log(method: any, context: any): any {
  calls.push(['log', context.kind, context.name, typeof method]);
}
export const cls = (name: string) => (_: unknown, context: any): any => {
  calls.push([name, context.kind, context.name]);
};
`

const FILES = {
  'src/deco.ts': DECO,
  'src/dep.ts': `import { log } from './deco';
export interface Shape {}
export class Dep {
  @log run() { return 'ran'; }
}
`,
  'src/main.ts': `import { Component, HostListener, Injectable, Input, input } from '@angular/core';
import { calls, cls, config, log } from './deco';
import { Dep, Shape } from './dep';

@cls('app')
@Component({ selector: 'app-root', template: '{{size}}' })
export class App {
  @Input() @config('size') size: string | Shape = 'default';
  @config('own') own = this.dep.run();
  signal = input(3);
  @log @HostListener('click', ['$event']) click(event: unknown) { return event; }
  constructor(private dep: Dep) {}
}
@Injectable() export class Service { constructor(private dep: Dep) {} }
export { calls, Dep };
`,
}

const CALLS = [
  ['log', 'method', 'run', 'function'],
  ['log', 'method', 'click', 'function'],
  ['size', 'field', 'size'],
  ['own', 'field', 'own'],
  ['app', 'class', 'App'],
  ['size', 'init', 'size default'],
  ['own', 'init', 'own ran'],
]

/** Writes a project whose tsconfig has `compilerOptions` and returns its root. */
function createProject(
  files: Record<string, string> = {},
  compilerOptions: Record<string, unknown> = {},
): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'native-decorators-')))
  roots.push(root)
  const project = {
    'package.json': JSON.stringify({ type: 'module' }),
    'tsconfig.json': JSON.stringify({
      // The field `own` reads a parameter property.
      compilerOptions: { target: 'ES2022', useDefineForClassFields: false, ...compilerOptions },
    }),
    ...FILES,
    ...files,
  }
  for (const [file, content] of Object.entries(project)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  mkdirSync(join(root, 'node_modules/@angular'), { recursive: true })
  const require = createRequire(import.meta.url)
  for (const name of ['core', 'compiler']) {
    const dir = dirname(require.resolve(`@angular/${name}/package.json`))
    symlinkSync(dir, join(root, 'node_modules/@angular', name), 'junction')
  }
  return root
}

const external = [/^@angular\//, 'tslib']

async function buildApp(
  root: string,
  options: PluginOptions = {},
  config: InlineConfig = {},
): Promise<{ code: string; map: SourceMapPayload }> {
  await build({
    root,
    configFile: false,
    logLevel: 'silent',
    plugins: [angular({ workspaceRoot: root, ...options })],
    build: {
      minify: false,
      sourcemap: 'hidden',
      lib: { entry: 'src/main.ts', formats: ['es'], fileName: 'out' },
      rolldownOptions: { external },
    },
    ...config,
  })
  return {
    code: readFileSync(join(root, 'dist/out.js'), 'utf-8'),
    map: JSON.parse(readFileSync(join(root, 'dist/out.js.map'), 'utf-8')),
  }
}

let runs = 0
/** Runs `dist/out.js` and returns the calls of the decorators, and an `App`. */
async function run(root: string) {
  // Its imports of Angular come from the project.
  const { App, Dep, calls } = await import(
    /* @vite-ignore */ `${pathToFileURL(join(root, 'dist/out.js')).href}?${++runs}`
  )
  const app = runInInjectionContext(Injector.create({ providers: [] }), () => new App(new Dep()))
  return { App, app, calls }
}

describe('without experimentalDecorators', () => {
  it('lowers the decorators in all files, as TypeScript does', async () => {
    const root = createProject()
    const { code, map } = await buildApp(root)

    expect(code).not.toMatch(/^\s*@/m)
    const { App, app, calls } = await run(root)
    expect(calls).toEqual(CALLS)
    expect(app).toMatchObject({ size: 'size default', own: 'own ran' })
    expect(App.ɵcmp.inputs).toHaveProperty('size')

    // The map names the lines of the source.
    const lines = code.split('\n')
    const line = lines.findIndex((text) => text.includes('click(event)'))
    const entry = new SourceMap(map).findEntry(line, lines[line].indexOf('click'))
    expect(entry).toMatchObject({ originalLine: 10 })
    expect((entry as { originalSource: string }).originalSource).toMatch(/src\/main\.ts$/)
  }, 60_000)

  it('lowers one that directly follows a keyword or an operator', async () => {
    const forms = {
      default: "import { cls } from '../deco';\nexport default@cls('a') class {}",
      return:
        "import { cls } from '../deco';\nexport const f = () => { return@cls('b') class {} };",
      spread: "import { cls } from '../deco';\nexport const list = [...[1],@cls('c') class {}];",
      yield: "import { cls } from '../deco';\nexport function* g() { yield@cls('d') class {} }",
    }
    const names = Object.keys(forms)
    const root = createProject({
      ...Object.fromEntries(
        Object.entries(forms).map(([name, code]) => [`src/forms/${name}.ts`, code]),
      ),
      'src/main.ts': `${names.map((name) => `import * as _${name} from './forms/${name}';`).join('\n')}
import { calls } from './deco';
_return.f();
[..._yield.g()];
export { calls, _default, _spread };`,
    })
    const { code } = await buildApp(root)
    expect(code).not.toMatch(/@cls/)
    const { calls } = await import(/* @vite-ignore */ pathToFileURL(join(root, 'dist/out.js')).href)
    expect(calls.map(([name, kind]: string[]) => `${name} ${kind}`).sort()).toEqual([
      'a class',
      'b class',
      'c class',
      'd class',
    ])
  }, 60_000)

  it('does so in JIT mode', async () => {
    const root = createProject()
    const { code } = await buildApp(root, { jit: true })

    expect(code).not.toMatch(/^\s*@/m)
    expect(code).not.toContain('__decorate')
    const { App, app, calls } = await run(root)
    expect(calls).toEqual(CALLS)
    expect(app).toMatchObject({ size: 'size default', own: 'own ran' })
    expect(Object.keys(App.propDecorators)).toEqual(['size', 'signal', 'click'])
    expect(App.ctorParameters()).toHaveLength(1)
    expect(App.ɵcmp.inputs).toHaveProperty('size')
  }, 60_000)

  it('does so for a component with `jit: true`', async () => {
    const source = FILES['src/main.ts'].replace('selector:', 'jit: true, selector:')
    const root = createProject({ 'src/main.ts': source })
    const { code } = await buildApp(root)

    expect(code).not.toMatch(/^\s*@/m)
    expect(code).not.toContain('__decorate')
    const { calls } = await run(root)
    expect(calls).toEqual(CALLS)
  }, 60_000)

  it('follows the other options of the tsconfig', async () => {
    const main = `import { calls, config } from './deco';
import { Shape } from './dep';
export class App { @config('a') a = 1; b?: Shape; }
export { calls };
`
    const root = createProject(
      {
        'src/main.ts': main,
        'tsconfig.base.json': '{ "compilerOptions": { "importHelpers": true } }',
      },
      { useDefineForClassFields: undefined },
    )
    const tsconfig = { extends: './tsconfig.base.json', compilerOptions: { target: 'ES2022' } }
    writeFileSync(join(root, 'tsconfig.json'), JSON.stringify(tsconfig))
    const { code } = await buildApp(root)
    expect(code).toMatch(/import \{ __esDecorate, __runInitializers \} from "tslib"/)
    expect(code).toMatch(/^\s*b = /m)
    expect(code).not.toContain('dep')
  }, 60_000)

  it('goes by the tsconfig that Vite takes, also before it has an option for that', async () => {
    const { transformWithOxc: transform } = await vi.importActual<typeof import('vite')>('vite')
    vi.mocked(transformWithOxc).mockImplementation(async (code, id, options, map, config) => {
      // As before Vite 8.2.
      if (typeof options?.tsconfig === 'string') throw new TypeError('Value is none of these types')
      return transform(code, id, options, map, config)
    })
    try {
      const root = createProject()
      const compilerOptions = { target: 'ES2022', experimentalDecorators: true }
      writeFileSync(join(root, 'tsconfig.app.json'), JSON.stringify({ compilerOptions }))
      const tsconfig = join(root, 'tsconfig.app.json')
      expect((await buildApp(root)).code).toContain('__esDecorate(')
      expect((await buildApp(root, { tsconfig })).code).not.toContain('__esDecorate(')
      expect(transformWithOxc).toHaveBeenCalled()
    } finally {
      vi.mocked(transformWithOxc).mockReset()
    }
  }, 60_000)

  it('serves them', async () => {
    const root = createProject()
    const server = await createServer({
      root,
      configFile: false,
      logLevel: 'silent',
      server: { ws: false, middlewareMode: true, watch: null },
      optimizeDeps: { noDiscovery: true, include: [] },
      plugins: [angular({ workspaceRoot: root })],
    })
    try {
      for (const [file, decorated, query = ''] of [
        ['main', 'config("size")'],
        ['dep', 'log'],
        // The entry of a `new Worker()`.
        ['dep', 'log', '?worker_file&type=module'],
      ]) {
        const { code } = (await server.transformRequest(`/src/${file}.ts${query}`))!
        expect(code).toMatch(/__esDecorate\(/)
        expect(code).toContain(decorated)
        expect(code).not.toMatch(/^\s*@/m)
      }
      const { code } = (await server.transformRequest('/src/main.ts'))!
      expect(code).toContain('angular:component-update')
      expect(code).toContain('/* @vite-ignore */')
    } finally {
      await server.close()
    }
  }, 60_000)

  it('does so outside Vite', async () => {
    const root = createProject()
    const bundle = await rolldown({
      input: join(root, 'src/main.ts'),
      cwd: root,
      external,
      plugins: [angular({ compilationMode: 'partial' })],
    })
    await bundle.write({ file: join(root, 'dist/out.js') })
    await bundle.close()
    const { calls } = await run(root)
    expect(calls).toEqual(CALLS)
  }, 60_000)

  it('fails for a decorator of a parameter', async () => {
    const root = createProject({
      'src/main.ts': `import { log } from './deco';
export class App { constructor(@log private a = 1) {} }
`,
    })
    await expect(buildApp(root)).rejects.toThrow(
      /@log decorates a parameter, which JavaScript has no decorators for \(TS1206\)\. Set "experimentalDecorators": true in .*tsconfig\.json/,
    )
    expect(projectTypescript).not.toHaveBeenCalled()
  }, 60_000)

  it('fails without TypeScript, and says what to do', async () => {
    projectTypescript.mockReturnValue(undefined)
    try {
      await expect(buildApp(createProject())).rejects.toThrow(
        /@\w+ is a decorator of JavaScript, because `experimentalDecorators` is not set\.[^]*`typescript` is not installed\. Install it, or, [^]*set "experimentalDecorators": true in .*tsconfig\.json/,
      )
    } finally {
      projectTypescript.mockReset()
    }
  }, 60_000)
})

describe('projects that do not need TypeScript', () => {
  const legacy = {
    'src/deco.ts': `export const calls: unknown[] = [];
export const config = (name: string) => (target: object, key: string) => {
  calls.push([name, key]);
};
export const log = config('log');
export const cls = (name: string) => () => { calls.push([name]); };
`,
  }
  const legacyCalls = [['log', 'run'], ['size', 'size'], ['own', 'own'], ['log', 'click'], ['app']]
  const legacyRolldown = { decorator: { legacy: true } }

  it.each([false, true])(
    'has the ones of experimentalDecorators (jit: %s)',
    async (jit) => {
      const root = createProject(legacy, { experimentalDecorators: true })
      await buildApp(root, { jit })
      expect((await run(root)).calls).toEqual(legacyCalls)
      expect(projectTypescript).not.toHaveBeenCalled()
    },
    60_000,
  )

  it.each([false, true])(
    'has the ones of the option of Oxc (jit: %s)',
    async (jit) => {
      const root = createProject(legacy)
      await buildApp(root, { jit }, { oxc: legacyRolldown })
      expect((await run(root)).calls).toEqual(legacyCalls)
      expect(projectTypescript).not.toHaveBeenCalled()
    },
    60_000,
  )

  it.each([false, true])(
    'has only decorators of Angular (jit: %s)',
    async (jit) => {
      const root = createProject({
        'src/main.ts': `import { Component, Input as In } from '@angular/core';
/** @deprecated {@link App} */
@Component({ template: 'a @b c' })
export class App {
  @In() size = 'default'; // @internal
}
`,
      })
      const { code } = await buildApp(root, { jit })
      expect(code).not.toContain('__esDecorate')
      expect(projectTypescript).not.toHaveBeenCalled()
    },
    60_000,
  )
})

describe('mayHaveDecorator', () => {
  it.each([
    '@Dec() class A {}',
    'class A { @dec a = 1 }',
    'class A {\n  @(a ? b : c) a = 1\n}',
    "class A { @Input({ alias: 'http://a' }) @dec a = 1 }",
    '/** @internal */ @dec class A {}',
    '/**\n * @internal\n */@dec class A {}',
    '  * a */ @dec class A {}',
    'const A = @dec class {}',
    'f(@dec class {})',
    'class A { @ɵdec a = 1 }',
    '@A()@dec class {}',
    '@dec/* a */ class {}',
    '@ifs() class {}',
    'const f = (x) =>@dec class {}',
    'const A = b?@dec class {}:0',
    '@ dec class {}',
    '@/* a */ dec class {}',
    '@ // a\n  dec class {}',
    '@\\u0064ec class {}',
    // Without a space, after a word or an operator that an expression can follow.
    'export default@dec class {}',
    'function f() { return@dec class {} }',
    'function* f() { yield*@dec class {} }',
    'f(...@dec class {})',
    'const A = -@dec class {}',
    'class A extends@dec class {} {}',
    'const a = 2\n  * @dec class {}',
  ])('finds the one of %j', (code) => {
    expect(mayHaveDecorator(code)).toBe(true)
    const imports = "import { type B, Input, Component as A } from '@angular/core';\n"
    expect(mayHaveDecorator(imports + code, true)).toBe(true)
  })

  it.each([
    '/** @deprecated a */\nclass A {}',
    '/**\n * @param a The {@link A}\n */\nf(a);',
    '// @ts-ignore\nf(a);',
    "import '@angular/core';",
    'f(/* @ts-ignore */\n a);',
    '// a @ b\nf(a);',
    'const a = /*@__PURE__*/ f();',
    '/**@internal */ f();',
    "const a = '**/*.ts';\n/**\n * @param a\n */\nf(a);",
    "f('user@host');",
    'const a = `a@b.c`;',
    'const template = `\n  @if (a) { @for (b of c; track b) {} } @else {}`;',
  ])('finds none in %j', (code) => {
    expect(mayHaveDecorator(code)).toBe(false)
  })
})
