/**
 * Library builds, most of them with plain Rolldown, as tsdown runs it: no Vite, so none of its
 * hooks (`config`, `configResolved`) and none of its plugins.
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
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import {
  rolldown,
  watch,
  type InputOptions,
  type OutputOptions,
  type RolldownWatcherEvent,
} from 'rolldown'
import { dts } from 'rolldown-plugin-dts'
import { build as buildWithVite, type Rolldown } from 'vite'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

const roots: string[] = []

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true, maxRetries: 5 })
})

/** The installed directory of a package this package depends on. */
function packageDir(name: string): string {
  return dirname(createRequire(import.meta.url).resolve(`${name}/package.json`))
}

/**
 * Writes `files` into a new project and returns its root. `core` is the version of its
 * `@angular/core`, of which there is no more than the package.json, or the installed one.
 */
function createProject(files: Record<string, string>, core?: string): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'library-build-')))
  roots.push(root)
  const project = {
    'package.json': JSON.stringify({ name: 'lib', type: 'module' }),
    'tsconfig.json': JSON.stringify({
      compilerOptions: {
        target: 'ES2022',
        module: 'preserve',
        strict: true,
        declaration: true,
        experimentalDecorators: true,
        skipLibCheck: true,
        types: [],
      },
    }),
    ...files,
  }
  for (const [file, content] of Object.entries(project)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), content)
  }
  const coreDir = join(root, 'node_modules/@angular/core')
  if (core === undefined) {
    mkdirSync(dirname(coreDir), { recursive: true })
    symlinkSync(packageDir('@angular/core'), coreDir, 'junction')
  } else if (core) {
    mkdirSync(coreDir, { recursive: true })
    writeFileSync(join(coreDir, 'package.json'), JSON.stringify({ version: core }))
  }
  return root
}

/** What the plugin warned about in the builds of a test. */
let warnings: string[] = []
beforeEach(() => {
  warnings = []
})

const external: InputOptions['external'] = [/^@angular\//, /^rxjs/, 'tslib']

/** Builds `src/public-api.ts` of `root` and returns the text of each file. */
async function buildLibrary(
  root: string,
  options: PluginOptions = {},
  {
    input,
    output,
    plugins,
  }: { input?: InputOptions; output?: OutputOptions; plugins?: InputOptions['plugins'] } = {},
): Promise<Record<string, string>> {
  const bundle = await rolldown({
    input: { index: join(root, 'src/public-api.ts') },
    cwd: root,
    external,
    onLog(level, log) {
      if (level === 'warn' && log.plugin === '@oxc-angular/vite') warnings.push(log.message)
    },
    plugins: [angular({ compilationMode: 'partial', ...options }), plugins],
    ...input,
  })
  try {
    const result = await bundle.generate({ format: 'es', ...output })
    return Object.fromEntries(
      result.output.map((file) => [
        file.fileName,
        file.type === 'chunk' ? file.code : String(file.source),
      ]),
    )
  } finally {
    await bundle.close()
  }
}

/** The names that `code` exports, with `type ` in front of the ones exported as types only. */
function exportedNames(code: string): string[] {
  const listed = [...code.matchAll(/^export (type )?\{([^}]*)\}/gm)].flatMap(
    ([, type = '', names]) =>
      names!
        .split(',')
        .map((name) => name.trim())
        .filter(Boolean)
        .map((name) => type + name),
  )
  const declared = [...code.matchAll(/^export declare (?:class|const) (\w+)/gm)].map((m) => m[1]!)
  return [...listed, ...declared].sort()
}

describe('declarations of a library build', () => {
  it('leaves the generated declarations of a class with a lifecycle hook alone', async () => {
    const root = createProject({
      'src/tick.ts': `import { Component, OnInit } from '@angular/core';

@Component({ selector: 'x-tick', template: '{{ n }}' })
export class Tick implements OnInit {
  n = 0;
  ngOnInit() {
    this.n++;
  }
}
`,
      'src/public-api.ts': `export { Tick } from './tick';\n`,
    })

    const files = await buildLibrary(root, {}, { plugins: dts({ cwd: root }) })

    expect(files['index.js']).toContain('ɵɵngDeclareComponent({')
    expect(files['index.d.ts']).toContain('ngOnInit(): void;')
    expect(files['index.d.ts']).toContain('static ɵcmp: i0.ɵɵComponentDeclaration<Tick, "x-tick"')
  }, 60_000)

  it('keeps the types that a public API exports', async () => {
    const root = createProject({
      'src/size.ts': `export type Size = 'small' | 'large';
export const pick = (size: Size): Size => size;
`,
      // The generated declarations have the comment.
      'src/other.ts': `/** Set on a \`@Component\` or a \`@Directive\`. */
export interface Other {
  a: string;
}
export type Alias = Other;
export class Cls {}
export interface Late {
  b: string;
}
`,
      'src/public-api.ts': `import { Late } from './other';
export { type Size, pick } from './size';
export type { Other } from './other';
export { type Alias, Cls } from './other';
export type { Late };
`,
    })

    const files = await buildLibrary(root, {}, { plugins: dts({ cwd: root }) })

    expect(exportedNames(files['index.js']!)).toEqual(['Cls', 'pick'])
    expect(exportedNames(files['index.d.ts']!)).toEqual(
      ['Cls', 'pick', 'type Alias', 'type Late', 'type Other', 'type Size'].sort(),
    )
  }, 60_000)
})

/** A library of one component with `metadata`. */
const library = (metadata = "template: '<p>x</p>'") => ({
  'src/public-api.ts': `import { Component } from '@angular/core';
@Component({ selector: 'x-a', ${metadata} })
export class A {
  field = 1;
}
`,
})

// `process.cwd()` is never the project here, as when tsdown builds a package of a workspace.
describe('the project outside Vite', () => {
  it('declares the version of Angular that the library is built with', async () => {
    const files = library()
    const older = await buildLibrary(createProject(files, '21.1.5'))
    expect(
      [...older['index.js']!.matchAll(/\bversion: "([^"]*)"/g)].map((match) => match[1]),
    ).toEqual(['21.1.5', '21.1.5', '21.1.5'])

    // The option of the plugin comes before the folder of the build.
    const root = createProject(files, '20.3.1')
    const other = createProject(files, '21.1.5')
    const given = await buildLibrary(other, { workspaceRoot: root })
    expect(given['index.js']).toContain('version: "20.3.1"')
    expect(warnings).toEqual([])
  }, 60_000)

  it('warns when it does not find that version', async () => {
    const root = createProject(library(), '')
    await buildLibrary(root)
    expect(warnings).toEqual([
      expect.stringContaining(`No version of @angular/core was found in ${root}`),
    ])

    warnings = []
    await buildLibrary(root, { compilationMode: 'full' })
    await buildLibrary(root, { angularVersion: { major: 21, minor: 0, patch: 0 } })
    expect(warnings).toEqual([])
  }, 60_000)

  it('checks the angularCompilerOptions', async () => {
    const root = createProject({
      ...library(),
      'tsconfig.json': JSON.stringify({ angularCompilerOptions: { strictStandalone: true } }),
      'lib/tsconfig.json': JSON.stringify({
        angularCompilerOptions: { strictTemplates: false, extendedDiagnostics: {} },
      }),
    })
    await buildLibrary(root, { strictStandalone: false })
    expect(warnings).toEqual([
      expect.stringContaining('tsconfig.json sets angularCompilerOptions.strictStandalone to true'),
    ])

    // Rolldown's own option. ngtsc fails, too.
    await expect(
      buildLibrary(root, {}, { input: { tsconfig: 'lib/tsconfig.json' } }),
    ).rejects.toThrow('NG4003')
  }, 60_000)

  it('tells that `generateDeepReexports` is not supported', async () => {
    const warningsFor = async (
      angularCompilerOptions: object,
      options?: Parameters<typeof buildLibrary>[1],
    ) => {
      warnings = []
      const files = { ...library(), 'tsconfig.json': JSON.stringify({ angularCompilerOptions }) }
      await buildLibrary(createProject(files), options)
      return warnings
    }
    expect(await warningsFor({ generateDeepReexports: true })).toEqual([
      expect.stringContaining('tsconfig.json sets angularCompilerOptions.generateDeepReexports'),
    ])
    // ngtsc writes none of them for these, either, or nobody needs them.
    expect(await warningsFor({ generateDeepReexports: false })).toEqual([])
    const flat = { generateDeepReexports: true, flatModuleOutFile: 'lib.js' }
    expect(await warningsFor(flat)).toEqual([])
    const app = { compilationMode: 'full' } as const
    expect(await warningsFor({ generateDeepReexports: true }, app)).toEqual([])
  }, 60_000)

  it('looks for the uses of `deferredImports` where the tsconfig has it look', async () => {
    const files = (strictTemplates: boolean) => ({
      'src/public-api.ts': `import { Component } from '@angular/core';
@Component({ selector: 'x-a', template: '' }) export class A {}
@Component({
  selector: 'x-b',
  template: '<ng-template><x-a/></ng-template> @defer (name b) {<x-a/>}',
  deferredImports: { b: [A] },
})
export class B {}
`,
      'tsconfig.json': JSON.stringify({ angularCompilerOptions: { strictTemplates } }),
    })
    await buildLibrary(createProject(files(false), '22.3.4'), { compilationMode: 'full' })
    await expect(
      buildLibrary(createProject(files(true), '22.3.4'), { compilationMode: 'full' }),
    ).rejects.toThrow("Component 'A' (used as element 'x-a') was imported")
  }, 60_000)

  it('strips TypeScript with the tsconfig of the plugin', async () => {
    const root = createProject({
      ...library(),
      'tsconfig.json': JSON.stringify({ compilerOptions: { target: 'ES2022' } }),
      'tsconfig.lib.json': JSON.stringify({
        compilerOptions: { target: 'ES2022', useDefineForClassFields: false },
      }),
    })
    const files = await buildLibrary(root, { tsconfig: 'tsconfig.lib.json' })
    expect(files['index.js']).toMatch(/constructor\(\) \{\s*this\.field = 1;/)

    const own = await buildLibrary(
      root,
      { tsconfig: 'tsconfig.lib.json' },
      { input: { tsconfig: 'tsconfig.json' } },
    )
    expect(own['index.js']).not.toContain('this.field = 1')
  }, 60_000)

  it('finds the files of fileReplacements and rootDirs', async () => {
    const root = createProject({
      'src/public-api.ts': `import { Component } from '@angular/core';
import { value } from './env';
@Component({ selector: 'x-a', template: '' })
export class A {
  value = value;
}
`,
      'src/env.ts': "export const value = 'dev';\n",
      'src/env.prod.ts': "export const value = 'prod';\n",
    })
    const files = await buildLibrary(root, {
      compilationMode: 'full',
      fileReplacements: [{ replace: 'src/env.ts', with: 'src/env.prod.ts' }],
      rootDirs: ['src'],
    })
    expect(files['index.js']).toContain("'prod'".replaceAll("'", '"'))
    expect(files['index.js']).toContain('filePath: "public-api.ts"')
  }, 60_000)

  it('builds components in JIT mode', async () => {
    const root = createProject({
      ...library("templateUrl: './a.html', styleUrl: './a.scss'"),
      'src/a.html': '<b>template</b>',
      'src/a.scss': 'a { b { color: red } }',
    })
    const files = await buildLibrary(root, { compilationMode: 'full', jit: true })
    expect(files['index.js']).toContain('"<b>template</b>"')
    expect(files['index.js']).toContain('"a b{color:red}"')
  }, 60_000)
})

// As ng-packagr: they are up to the app, whose build knows its mode, platform and zone.js.
describe('what a library built with Vite leaves to the app', () => {
  const source = `import { Component, InjectionToken } from '@angular/core';
declare const ngDevMode: boolean, ngJitMode: boolean, ngServerMode: boolean;
declare const ngI18nClosureMode: boolean;
export const flags = () => [ngDevMode, ngJitMode, ngServerMode, ngI18nClosureMode];
export const TOKEN = new InjectionToken<string>(ngDevMode ? 'TOKEN' : '');
@Component({ template: '' })
export class A {
  static x = 1;
  async load() { await Promise.resolve(); }
}
`

  it.each([false, true])(
    'the modes, the optimizer and the lowering of async (ssr: %s)',
    async (ssr) => {
      const root = createProject({
        'src/public-api.ts': source,
        'node_modules/zone.js/package.json': '{}',
      })
      const build = async (options: PluginOptions) => {
        const result = await buildWithVite({
          root,
          configFile: false,
          logLevel: 'silent',
          mode: 'production',
          plugins: [angular(options)],
          build: {
            write: false,
            minify: false,
            lib: { entry: 'src/public-api.ts', formats: ['es'] },
            ssr,
            rolldownOptions: { external },
          },
        })
        return (result as Rolldown.RolldownOutput[])[0].output[0].code
      }

      const code = await build({ compilationMode: 'partial' })
      expect(code.match(/flags = \(\) => \[([^\]]*)\]/)![1].replace(/\s/g, '')).toBe(
        'ngDevMode,ngJitMode,ngServerMode,ngI18nClosureMode',
      )
      expect(code).toContain('new InjectionToken(ngDevMode ? "TOKEN" : "")')
      expect(code).toContain('async load() {')
      expect(code).toContain('ɵɵngDeclareClassMetadata')
      expect(code).not.toContain('@__PURE__')

      const app = await build({})
      expect(app).not.toContain('ngDevMode')
      expect(app).not.toContain('ngServerMode')
      expect(app).toContain('@__PURE__')
      expect(app).not.toContain('async load() {')
    },
    60_000,
  )
})

// What ngtsc reads of the whole program.
describe('what the template of a library uses', () => {
  const files = {
    'src/public-api.ts': `import { Component } from '@angular/core';
import { A } from './dir.js';
import { M } from './module';
@Component({ selector: 'x-c', template: '<p a [value]="1">{{ 1 | p }}</p>', imports: [A, M] })
export class C {}
`,
    'src/dir.ts': `import { Directive, Input } from '@angular/core';
import { NAME } from './name.js';
@Directive({ selector: '[a]' }) export class A { @Input(NAME) one = 1; }
@Directive({ selector: '[b]' }) export class B {}
`,
    'src/name.ts': "export const NAME = 'value';\n",
    'src/module.ts': `import { NgModule, Pipe } from '@angular/core';
import { B } from './dir.js';
@Pipe({ name: 'p' }) export class P { transform(value: number) { return value; } }
@NgModule({ imports: [B, P], exports: [B, P] }) export class M {}
`,
  }
  /** The `dependencies` of `C` in `code`, on one line. */
  const dependenciesOf = (code: string) => {
    const [, ...entries] = code.replace(/\s+/g, ' ').split('{ kind: ')
    return entries.map((entry) => `{ kind: ${entry.slice(0, entry.indexOf(' }') + 2)}`).join(', ')
  }

  it('is listed in its declaration, and again after an edit of another file', async () => {
    const root = createProject(files)
    const watcher = watch({
      input: join(root, 'src/public-api.ts'),
      cwd: root,
      external,
      logLevel: 'silent',
      plugins: angular({ compilationMode: 'partial' }),
      output: { dir: join(root, 'dist') },
    })
    const built = () =>
      new Promise<string>((done, fail) => {
        const listener = (event: RolldownWatcherEvent) => {
          if (event.code !== 'BUNDLE_END' && event.code !== 'ERROR') return
          watcher.off('event', listener)
          if (event.code === 'ERROR') fail(event.error)
          else done(dependenciesOf(readFileSync(join(root, 'dist/public-api.js'), 'utf-8')))
        }
        watcher.on('event', listener)
      })
    try {
      // As ngtsc 22.3.0 lists them.
      const A = '{ kind: "directive", type: A, selector: "[a]", inputs: ["value"] }'
      const B = '{ kind: "directive", type: B, selector: "p" }'
      const M = '{ kind: "ngmodule", type: M }'
      const P = '{ kind: "pipe", type: P, name: "p" }'
      expect(await built()).toBe([A, M, P].join(', '))

      let next = built()
      const edited = files['src/dir.ts'].replace("'[b]'", "'p'")
      writeFileSync(join(root, 'src/dir.ts'), edited)
      expect(await next).toBe([A, M, B, P].join(', '))

      // An input of a class that a file imports, whose name is in a third.
      next = built()
      writeFileSync(join(root, 'src/name.ts'), "export const NAME = 'other';\n")
      expect(await next).toBe([A.replace('value', 'other'), M, B, P].join(', '))
    } finally {
      await watcher.close()
    }
  }, 60_000)
})

describe('component styles outside Vite', () => {
  /** The processes that this one waits for before it ends: Sass compilers. */
  const runningProcesses = () =>
    process.getActiveResourcesInfo().filter((resource) => resource === 'ProcessWrap')

  const styles = {
    'src/a.scss': `@use './theme/theme';
$c: red;
p { color: $c; b { color: theme.$c } background: url("./d.svg") }
`,
    'src/theme/_theme.scss': `$c: blue;
i { background: url(./e.png) }
`,
    'src/d.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
    'src/theme/e.png': 'png',
  }

  /** The `styles` of the only component of `code`. */
  const stylesOf = (code: string): string[] =>
    JSON.parse(/\bstyles: (\[(?:"(?:[^"\\]|\\.)*"|[\s,])*\])/.exec(code)?.[1] ?? '[]')

  // ng-packagr 22.3 writes the same rules for the stylesheet:
  // i{background:url(data:…)}p{color:red}p b{color:#00f}p{background:url(data:…)}
  it('compiles, minifies and inlines, as ng-packagr does', async () => {
    const nodeEnv = process.env['NODE_ENV']
    delete process.env['NODE_ENV']
    try {
      const root = createProject({
        ...library(`template: '<style>u { color: #ff0000 }</style>',
  styleUrl: './a.scss', styles: ['a { b { color: red } }']`),
        ...styles,
      })
      const code = (await buildLibrary(root, { inlineStylesExtension: 'scss' }))['index.js']!
      const svg = Buffer.from(styles['src/d.svg']).toString('base64')
      expect(stylesOf(code)).toEqual([
        `i{background:url("data:image/png;base64,cG5n")}p{color:red}p b{color:#00f}p{background:url("data:image/svg+xml;base64,${svg}")}`,
        'a b{color:red}',
        'u{color:red}',
      ])
      expect(runningProcesses()).toEqual([])
      // Vite sets it for its own builds.
      expect(process.env['NODE_ENV']).toBeUndefined()
    } finally {
      if (nodeEnv !== undefined) process.env['NODE_ENV'] = nodeEnv
    }
  }, 60_000)

  it('follows the options of the plugin and, in an app, the bundler', async () => {
    const root = createProject({
      ...library("template: '', styleUrl: './a.css'"),
      'src/a.css': 'a { color: red }',
    })
    const css = async (options: PluginOptions, minify?: boolean) =>
      stylesOf((await buildLibrary(root, options, { output: { minify } }))['index.js']!)
    expect(await css({})).toEqual(['a{color:red}'])
    expect(await css({}, false)).toEqual(['a{color:red}'])
    expect(await css({ minifyComponentStyles: false })).toEqual(['a { color: red }'])
    const app = { compilationMode: 'full' } as const
    expect(await css(app, false)).toEqual(['a[_ngcontent-%COMP%] { color: red }'])
    expect(await css(app)).toEqual(['a[_ngcontent-%COMP%]{color:red}'])
  }, 60_000)

  // As ng-packagr 22.3 does, for all browsers. With the ones of Vite's default `build.cssTarget`,
  // both colours are lost in an app that sets the `color-scheme`.
  it('keeps light-dark(), and adds the prefixes that browsers need', async () => {
    const root = createProject({
      ...library(
        "template: '', styleUrl: './a.css', styles: ['b { color: light-dark(red, blue) }']",
      ),
      'src/a.css': 'a { user-select: none; border: 1px solid light-dark(#aaa, #555) }',
    })
    expect(stylesOf((await buildLibrary(root))['index.js']!)).toEqual([
      'a{-webkit-user-select:none;user-select:none;border:1px solid light-dark(#aaa,#555)}',
      'b{color:light-dark(red,#00f)}',
    ])
  }, 60_000)

  it('says nothing of the deprecations in packages, as in Vite', async () => {
    const root = createProject({
      ...library("template: '', styleUrl: './a.scss'"),
      'src/a.scss': "@use 'old'; a { top: 0 }",
      'node_modules/old/package.json': JSON.stringify({ name: 'old', sass: './index.scss' }),
      'node_modules/old/index.scss': "@import './part';",
      'node_modules/old/_part.scss': 'b { top: 0 }',
    })
    const printed: unknown[] = []
    const print = (message: unknown) => printed.push(message) > 0
    const spies = [
      vi.spyOn(console, 'error').mockImplementation(print),
      vi.spyOn(process.stderr, 'write').mockImplementation(print),
    ]
    try {
      await buildLibrary(root)
    } finally {
      for (const spy of spies) spy.mockRestore()
    }
    expect(printed).toEqual([])
  }, 60_000)

  it('fails for an error in a style, and stops Sass', async () => {
    const root = createProject({
      ...library("template: '', styleUrls: ['./a.scss', './b.scss']"),
      ...styles,
      'src/b.scss': 'a { color: $nope }',
    })
    await expect(buildLibrary(root)).rejects.toThrow('Undefined variable')
    expect(runningProcesses()).toEqual([])
  }, 60_000)

  // The build ends while other modules are still being compiled.
  it('stops Sass when another module fails', async () => {
    const root = createProject({
      'src/public-api.ts': `import { Component } from '@angular/core';
import './broken';
@Component({ selector: 'x-a', template: '', styleUrls: ['./a.scss', './b.scss', './c.scss'] })
export class A {}
`,
      ...styles,
      'src/b.scss': 'a { b { color: red } }',
      'src/c.scss': 'a { b { color: blue } }',
      'src/broken.ts': 'export const = 1;',
    })
    await expect(buildLibrary(root)).rejects.toThrow()
    await vi.waitFor(() => expect(runningProcesses()).toEqual([]), 10_000)
  }, 60_000)

  /** Builds the library in `root` in watch mode. The function has the styles of the next build. */
  function watchStyles(root: string, options: PluginOptions = {}) {
    const watcher = watch({
      input: join(root, 'src/public-api.ts'),
      cwd: root,
      external,
      logLevel: 'silent',
      plugins: angular({ compilationMode: 'partial', ...options }),
      output: { dir: join(root, 'dist') },
    })
    const built = () =>
      new Promise<string>((done, fail) => {
        const listener = async (event: RolldownWatcherEvent) => {
          if (event.code !== 'BUNDLE_END' && event.code !== 'ERROR') return
          watcher.off('event', listener)
          if (event.code === 'ERROR') fail(event.error)
          else done(stylesOf(readFileSync(join(root, 'dist/public-api.js'), 'utf-8')).join())
        }
        watcher.on('event', listener)
      })
    return { watcher, built }
  }

  it('compiles again in watch mode', async () => {
    const root = createProject({ ...library("template: '', styleUrl: './a.scss'"), ...styles })
    const { watcher, built } = watchStyles(root)
    try {
      expect(await built()).toContain('p b{color:#00f}')
      let next = built()
      writeFileSync(join(root, 'src/theme/_theme.scss'), '$c: green;')
      expect(await next).toContain('p b{color:green}')

      next = built()
      writeFileSync(join(root, 'src/theme/_theme.scss'), '$c: $nope;')
      await expect(next).rejects.toThrow('Undefined variable')
      next = built()
      writeFileSync(join(root, 'src/theme/_theme.scss'), '$c: red;')
      expect(await next).toContain('p b{color:red}')
    } finally {
      await watcher.close()
    }
    expect(runningProcesses()).toEqual([])
  }, 60_000)

  it('inlines a file again that changed in watch mode', async () => {
    const root = createProject({
      ...library("template: '', styleUrl: './a.scss', styles: 'u { background: url(./u.png) }'"),
      ...styles,
      'src/u.png': 'u',
    })
    const inlined = (text: string) => `base64,${Buffer.from(text).toString('base64')}"`
    const { watcher, built } = watchStyles(root)
    try {
      expect(await built()).toContain(inlined('png'))
      // Of the stylesheet, of a partial, and of an inline style.
      for (const [file, text] of [
        ['src/d.svg', '<svg xmlns="http://www.w3.org/2000/svg"><g/></svg>'],
        ['src/theme/e.png', 'other png'],
        ['src/u.png', 'other u'],
      ] as const) {
        const next = built()
        writeFileSync(join(root, file), text)
        expect(await next).toContain(inlined(text))
      }
    } finally {
      await watcher.close()
    }
  }, 60_000)
})
