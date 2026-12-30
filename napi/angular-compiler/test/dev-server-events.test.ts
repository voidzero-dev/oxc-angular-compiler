/**
 * What Vite's dev server does with the plugin when a file is edited, created or deleted: what the
 * open page and the module runner of a server are told, and what they get after that.
 */
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs'
import { createServer as createHttpServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import {
  createServer,
  normalizePath,
  type HotPayload,
  type InlineConfig,
  type Plugin,
  type RunnableDevEnvironment,
} from 'vite'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { angular, type PluginOptions } from '../vite-plugin/index.js'

// Importing `@angular/core` in a module runner alone can take seconds on a busy machine.
vi.setConfig({ testTimeout: 60_000 })

const cleanups: (() => unknown)[] = []

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup()
})

const angularCore = fileURLToPath(import.meta.resolve('@angular/core'))

/** Starts a dev server for a new project of `files`. */
async function start(
  files: Record<string, string>,
  options: PluginOptions = {},
  config: InlineConfig = {},
) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'dev-server-events-')))
  cleanups.push(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  const path = (file: string) => join(root, file)
  const write = (file: string, content: string) => {
    mkdirSync(dirname(path(file)), { recursive: true })
    writeFileSync(path(file), content)
  }
  for (const [file, content] of Object.entries(files)) write(file, content)

  let handled = () => {}
  const server = await createServer({
    root,
    configFile: false,
    logLevel: 'silent',
    optimizeDeps: { noDiscovery: true },
    ...config,
    server: {
      middlewareMode: true,
      ws: false,
      preTransformRequests: false,
      // Vite remembers what its resolvers find if it watches files. The events come from `report`.
      watch: { ignored: ['**'] },
      async hotUpdateEnvironments(server, hmr) {
        await Promise.all(Object.values(server.environments).map((environment) => hmr(environment)))
        handled()
      },
      ...config.server,
    },
    plugins: [
      config.plugins,
      {
        // Nothing to resolve packages from in the temp root.
        name: 'external-packages',
        resolveId: (source) =>
          source === '@angular/core'
            ? { id: pathToFileURL(angularCore).href, external: true }
            : null,
      },
      angular({ workspaceRoot: root, zoneless: true, emitClassMetadata: false, ...options }),
    ],
  })
  cleanups.push(() => server.close())
  const http = createHttpServer(server.middlewares).listen(0, '127.0.0.1')
  await new Promise((done) => http.once('listening', done))
  cleanups.push(() => http.close())
  const { port } = http.address() as AddressInfo

  const sent = vi.spyOn(server.environments.client.hot, 'send')
  const messages = () => sent.mock.calls.map(([message]) => message as unknown as HotPayload)
  const names = () =>
    messages().map((message) => ('event' in message ? message.event : message.type))

  /** Reports `event` of `file` like the watcher, and returns what the page is told. */
  async function report(event: 'change' | 'add' | 'unlink', file: string): Promise<string[]> {
    sent.mockClear()
    const done = new Promise<void>((resolve) => (handled = resolve))
    server.watcher.emit(event, normalizePath(path(file)))
    await done
    return names()
  }

  return {
    server,
    root,
    path,
    messages,
    names,
    report,
    edit: (file: string, content: string) => {
      write(file, content)
      return report('change', file)
    },
    create: (file: string, content: string) => {
      write(file, content)
      return report('add', file)
    },
    remove: (file: string) => {
      unlinkSync(path(file))
      return report('unlink', file)
    },
    /** The code of the module at `url` in an environment. */
    code: async (url: string, environment = 'client'): Promise<string> => {
      return (await server.environments[environment]!.transformRequest(url))!.code
    },
    /**
     * What the page gets for an update of the component `id` (`a.ts@A`), or, with the current time,
     * when it loads the component.
     */
    update: async (id: string, timestamp = Date.now()): Promise<string> => {
      const query = `c=${encodeURIComponent(id)}&t=${timestamp}`
      return (await fetch(`http://127.0.0.1:${port}/@ng/component?${query}`)).text()
    },
    /** The module of the template or style that the component `/a.ts` imports in JIT mode. */
    jitResource: async (): Promise<string> => {
      const { client } = server.environments
      const { code } = (await client.transformRequest('/a.ts'))!
      const [, url] = /from "([^"]*(?:&raw|angular:jit)[^"]*)"/.exec(code)!
      // As Vite's middleware does.
      const id = url!.replace('/@id/__x00__', '\0').replace('?import&', '?')
      return (await client.transformRequest(id))!.code
    },
    runner: (server.environments.ssr as RunnableDevEnvironment).runner,
  }
}

const UPDATE = 'angular:component-update'

const component = (metadata: string, imports = '') => `import { Component } from '@angular/core';
${imports}
@Component({ selector: 'a-c', ${metadata} })
export class A {}
`

describe('a component that is also compiled for a server', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
  }

  it.each([
    ['the page', ['client', 'ssr', 'edge']],
    ['a server', ['ssr', 'edge', 'client']],
  ])('is updated everywhere when %s asked for it first', async (_, environments) => {
    const { server, code, edit, update } = await start(files, {}, { environments: { edge: {} } })
    const expectCode = async (text: string) => {
      for (const environment of environments) {
        if (environment === 'ssr') {
          const { A } = await server.ssrLoadModule('/a.ts')
          expect(`${A.ɵcmp.template} ${A.ɵcmp.styles}`).toContain(text)
        } else {
          expect(await code('/a.ts', environment)).toContain(text)
        }
      }
    }
    await expectCode('text-1')
    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['a.scss', '.a { left: 3px }', 'left: 3px'],
      ['a.ts', files['a.ts'].replace('1px', '4px'), 'top: 4px'],
    ]
    for (const [file, content, text] of edits) {
      const messages = await edit(file, content)
      expect(messages, file).toContain(UPDATE)
      expect(messages, file).not.toContain('full-reload')
      expect(await update('a.ts@A')).toContain(text)
      await expectCode(text)
    }
  })

  it('is loaded again by the module runner', async () => {
    const { edit, runner, code } = await start({
      ...files,
      'a.ts': component(
        "templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }'], host: { id: ID }",
        "import { ID } from './id';",
      ),
      'id.ts': "export const ID = 'id-1';",
      'main.ts': `import { A } from './a';
const { template, styles, hostAttrs } = (A as any).ɵcmp;
((globalThis as any).devServerEvents ??= []).push([template, styles, hostAttrs].join());
`,
    })
    const loads: string[] = ((globalThis as any).devServerEvents = [])
    await runner.import('/main.ts')
    await code('/a.ts')
    expect(loads).toEqual([expect.stringMatching(/text-1.*left: 1px.*id-1/s)])
    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['a.scss', '.a { left: 3px }', 'left: 3px'],
      ['id.ts', "export const ID = 'id-2';", 'id-2'],
      ['a.ts', component("template: 'text-5'"), 'text-5'],
    ]
    for (const [file, content, text] of edits) {
      loads.length = 0
      await edit(file, content)
      // Once.
      await vi.waitFor(() => expect(loads, file).toEqual([expect.stringContaining(text)]), 10_000)
    }
  })

  // The compile for the page does not find the file that the server has a value of.
  it('is compiled again for a server when a script that was deleted is there again', async () => {
    const { code, create, path, report } = await start({
      'tsconfig.json': '{}',
      'a.ts': component('template: ID', "import { ID } from './id';"),
      'id.ts': "export const ID = 'id-1';",
    })
    expect(await code('/a.ts', 'ssr')).toContain('id-1')
    unlinkSync(path('id.ts'))
    // What is known of other files is dropped.
    await create('other.txt', '')
    await expect(code('/a.ts')).rejects.toThrow('template must be a string')
    await report('unlink', 'id.ts')
    await create('id.ts', "export const ID = 'id-2';")
    expect(await code('/a.ts')).toContain('id-2')
    expect(await code('/a.ts', 'ssr')).toContain('id-2')
  })

  // A page with an error loads again at once: its request must not reach a runner that still has
  // the modules from before the edit.
  it('is loaded again by the module runner before the page is told', async () => {
    const { server, code, edit } = await start(files)
    await code('/a.ts')
    await code('/a.ts', 'ssr')
    const toPage = vi.spyOn(server.environments.client.hot, 'send')
    const toRunner = vi.spyOn(server.environments.ssr.hot, 'send')
    for (const [file, content] of [
      ['a.html', 'text-2'],
      ['_partial.scss', '$left: 2px;'],
      ['a.scss', '.a { left: 3px }'],
    ] as const) {
      toRunner.mockClear()
      expect(await edit(file, content), file).toContain(UPDATE)
      expect(toRunner, file).toHaveBeenCalledWith(expect.objectContaining({ type: 'full-reload' }))
      expect(toRunner.mock.invocationCallOrder[0], file).toBeLessThan(
        toPage.mock.invocationCallOrder[0]!,
      )
    }
  })

  // `Parent` does not import `Child`, and keeps the one that it was rendered with.
  it.each([{ hmr: undefined }, { hmr: false }])(
    'is loaded again with the other components by `ssrLoadModule`: %j',
    async (options) => {
      const compiled: string[] = []
      const { server, path } = await start(
        {
          'child.ts': component(
            "selector: 'app-child', standalone: false, templateUrl: './child.html'",
          ),
          'child.html': 'text-1',
          'parent.ts': component("standalone: false, template: '<app-child />'"),
          'state.ts': 'export const state = {};',
          'main.ts': `import { NgModule } from '@angular/core';
import { A as Child } from './child';
import { A as Parent } from './parent';
@NgModule({ declarations: [Parent, Child] })
export class Module {}
export { Child, Parent };
export { state } from './state';
`,
        },
        {},
        {
          server: options,
          plugins: [
            { name: 'compiled', transform: (_, id) => void compiled.push(id.split('/').at(-1)!) },
          ],
        },
      )
      const before = await server.ssrLoadModule('/main.ts')
      const childOf = ({ Parent }: Record<string, any>) =>
        Parent.ɵcmp.directiveDefs().find((def: any) => def.selectors[0][0] === 'app-child').type
      expect(childOf(before)).toBe(before.Child)

      for (const [file, content, text] of [
        ['child.html', 'text-2', 'text-2'],
        [
          'child.ts',
          component("selector: 'app-child', standalone: false, template: 'text-3'"),
          'text-3',
        ],
      ] as const) {
        const last = await server.ssrLoadModule('/main.ts')
        compiled.length = 0
        writeFileSync(path(file), content)
        server.watcher.emit('change', normalizePath(path(file)))
        const next = await vi.waitFor(async () => {
          const next = await server.ssrLoadModule('/main.ts')
          expect(String(next.Child.ɵcmp.template), file).toContain(text)
          return next
        }, 10_000)
        expect(next.Parent, file).not.toBe(last.Parent)
        expect(childOf(next), file).toBe(next.Child)
        // The code of the other component is still good, and other modules keep their state.
        expect(compiled, file).toContain('child.ts')
        expect(compiled, file).not.toContain('parent.ts')
        expect(next.state, file).toBe(last.state)
      }
    },
  )

  it('reloads a page that only has it from the server', async () => {
    const { code, edit } = await start(files)
    await code('/a.ts', 'ssr')
    // One is Vite's, for an `.html` file that the page has no module for.
    expect(await edit('a.html', 'text-2')).toEqual(['full-reload', 'full-reload'])
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['full-reload'])
  })
})

describe('an error that is fixed', () => {
  const files: Record<string, string> = {
    'a.ts': component("template: 'text-1', exportAs: ID", "import { ID } from './id.js';"),
    'id.js': "export const ID = 'id-1';",
    'service.ts': `import { Injectable } from '@angular/core';
import { Dependency } from './dependency';
@Injectable()
export class Service { constructor(d: Dependency) {} }
`,
    'dependency.ts': 'export class Dependency {}',
    'plain.ts': `import { signal } from '@angular/core';
export class Plain { value = signal(1); }
`,
    'base.ts': `import { Directive, ElementRef } from '@angular/core';
@Directive()
export class Base { constructor(e: ElementRef) {} }
`,
    'derived.ts': `import { Directive } from '@angular/core';
import { Base } from './base';
@Directive({ selector: '[derived]' })
export class Derived extends Base {}
`,
  }

  it.each([
    ['a class ngtsc rejects', 'a.ts', 'a.ts', "'a-c'", '5 as any', 'NG1010'],
    ['a syntax error', 'a.ts', 'a.ts', 'A {}', 'A {', 'Expected `}`'],
    [
      'a class without a decorator',
      'plain.ts',
      'plain.ts',
      'value',
      'ngOnInit() {} value',
      'NG2007',
    ],
    [
      'a parameter without a token',
      'service.ts',
      'service.ts',
      'd: D',
      'd: string, e: D',
      'NG2003',
    ],
    ['a base class', 'base.ts', 'derived.ts', 'ElementRef)', 'string)', 'NG2016'],
    ['a value in a script', 'id.js', 'a.ts', 'ID', 'OTHER', 'exportAs must be a string'],
  ])('reloads the page: %s', async (_, file, failing, from, to, message) => {
    const { code, edit } = await start(files, { strictInjectionParameters: true })
    for (const module of ['a.ts', 'service.ts', 'plain.ts', 'base.ts', 'derived.ts']) {
      await code(`/${module}`)
    }
    const bad = files[file]!.replace(from, to)
    expect(await edit(file, bad)).toEqual(['full-reload'])
    await expect(code(`/${failing}`)).rejects.toThrow(message)

    expect(await edit(file, files[file]!)).toEqual(['full-reload'])
    await code(`/${failing}`)
  })

  // Sass finds the error in the style, not in the partial that lacks the variable.
  it.each([
    ['a stylesheet', "styleUrl: './a.scss'"],
    ['an inline style', `styles: '@use "./partial"; .a { left: partial.$left }'`],
  ])('reloads the page: a partial of %s', async (_, styles) => {
    const { code, edit } = await start(
      {
        'a.ts': component(`template: '', ${styles}`),
        'a.scss': '@use "./partial"; .a { left: partial.$left }',
        '_partial.scss': '$left: 1px;',
      },
      { inlineStylesExtension: 'scss' },
    )
    await code('/a.ts')
    expect(await edit('_partial.scss', '$right: 1px;')).toEqual([UPDATE])
    await expect(code('/a.ts')).rejects.toThrow('Undefined variable')

    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('left: 2px')
  })

  // The other one asked for it after the file was written, and before the watcher noticed.
  it.each([
    ['a file that is edited', 'a.ts', component("template: ''"), 'change'],
    ['a file that is created', 'b.css', '', 'add'],
  ] as const)('reloads the page when another one has %s', async (_, file, content, event) => {
    const { code, path, report } = await start({
      'a.ts': component(file === 'a.ts' ? "template: '</i>'" : "template: '', styleUrl: './b.css'"),
    })
    await expect(code('/a.ts')).rejects.toThrow()
    // Later than the plugin looks for a file that the watcher does not report.
    await new Promise((resolve) => setTimeout(resolve, 100))
    writeFileSync(path(file), content)
    await code('/a.ts')
    expect(await report(event, file)).toContain('full-reload')
    // Only once.
    await code('/a.ts')
    expect(await report(event, file)).not.toContain('full-reload')
  })

  it('reloads the page for an edit that is undone at once', async () => {
    const { code, edit } = await start(files)
    await code('/a.ts')
    // The page may have asked for the file in between.
    expect(await edit('a.ts', files['a.ts']!.replace('A {}', 'A {'))).toEqual(['full-reload'])
    expect(await edit('a.ts', files['a.ts']!)).toEqual(['full-reload'])
    expect(await edit('a.ts', files['a.ts']!.replace('text-1', 'text-2'))).toEqual(['full-reload'])
    await code('/a.ts')
    expect(await edit('a.ts', files['a.ts']!.replace('text-1', 'text-3'))).toEqual([UPDATE])
  })
})

describe('a component file that other modules are made of', () => {
  // Like Tailwind, which looks for class names in it.
  const scanner = (path: (file: string) => string): Plugin => ({
    name: 'scanner',
    enforce: 'pre',
    transform(code, id) {
      if (!id.endsWith('.css')) return
      this.addWatchFile(path('a.ts'))
      return code + (/text-\d/.exec(readFileSync(path('a.ts'), 'utf-8'))?.[0] ?? '')
    },
  })

  it('updates them with an update of the component', async () => {
    let path: (file: string) => string = String
    const { server, code, edit, messages, update, ...started } = await start(
      { 'a.ts': component("template: 'text-1'"), 'main.ts': "import './a'; import './a.css'" },
      {},
      { plugins: [scanner((file) => path(file))] },
    )
    path = started.path
    writeFileSync(path('a.css'), '.a { top: 0 }')
    for (const url of ['/main.ts', '/a.ts', '/a.css']) await code(url)
    expect(await code('/a.css')).toContain('text-1')
    await server.ssrLoadModule('/a.ts')

    expect(await edit('a.ts', component("template: 'text-2'"))).toEqual([UPDATE, 'update'])
    expect(messages().at(-1)).toMatchObject({
      updates: [{ path: '/a.css', acceptedPath: expect.stringMatching(/a\.(?:css|ts)$/) }],
    })
    expect(await code('/a.css')).toContain('text-2')
    expect(await update('a.ts@A')).toContain('text-2')
    const { A } = await server.ssrLoadModule('/a.ts')
    expect(String(A.ɵcmp.template)).toContain('text-2')
  })
})

/**
 * The Angular CLI sends the page an `error` message when a build fails, and none of its updates. The
 * page shows the error on top of the app, until the next build succeeds.
 */
describe('an update that fails', () => {
  it('reloads the page once the first error of a style is fixed in JIT mode', async () => {
    const { edit, jitResource } = await start(
      { 'a.ts': component("template: '', styleUrl: './a.scss'"), 'a.scss': '.a { top: 0' },
      { jit: true },
    )
    await expect(jitResource()).rejects.toThrow('Failed to preprocess')
    expect(await edit('a.scss', '.a { top: 1px }')).toEqual(['full-reload'])
    expect(await jitResource()).toContain('1px')
  })

  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': '<p>text-1</p>',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
    'b.ts': component("template: '', styleUrl: './b.scss'"),
    'b.scss': '@use "./partial"; .b { left: partial.$left }',
  }
  const options: PluginOptions = { inlineStylesExtension: 'scss' }

  it.each([
    ['a.html', '\n<b></p>', 'NG5002', { line: 2, column: 3 }, '<p>text-2</p>', 'text-2'],
    ['a.scss', '\n.a { left: $no }', 'Undefined variable', { line: 2 }, '.c {top: 0}', '.c['],
    [
      '_partial.scss',
      '\n$left: $no;',
      'Undefined variable',
      { line: 2 },
      '$left: 2px;',
      'left: 2px',
    ],
    [
      'a.ts',
      files['a.ts'].replace('1px', '$no'),
      'Undefined variable',
      undefined,
      files['a.ts'].replace('1px', '2px'),
      'top: 2px',
    ],
  ])('shows the error of %s until it is fixed', async (file, broken, message, loc, fixed, text) => {
    const { code, edit, messages, names, path, update } = await start(files, options)
    await code('/a.ts')

    expect(await edit(file, broken)).toContain(UPDATE)
    expect(await update('a.ts@A')).toBe('')
    expect(names()).not.toContain('angular:invalidate')
    expect(names()).not.toContain('full-reload')
    const error = messages().at(-1)
    expect(error).toMatchObject({
      type: 'error',
      err: { message: expect.stringContaining(message), plugin: '@oxc-angular/vite', stack: '' },
    })
    if (loc) {
      expect(error).toMatchObject({ err: { loc: { ...loc, file: path(file) } } })
    }

    expect(await edit(file, fixed)).toContain(UPDATE)
    expect(await update('a.ts@A')).toContain(text)
    // What the Angular CLI sends to remove it.
    expect(messages().at(-1)).toEqual({ type: 'update', updates: [] })

    // Only once.
    await edit(file, fixed)
    await update('a.ts@A')
    expect(messages()).not.toContainEqual({ type: 'update', updates: [] })
  })

  it('shows one error for all components of a stylesheet, and then what is left', async () => {
    const { code, edit, messages, names, update } = await start(files, options)
    await code('/a.ts')
    await code('/b.ts')
    const errors = () => messages().filter((message) => message.type === 'error')

    await edit('_partial.scss', '$left: $no;')
    expect(await update('a.ts@A')).toBe('')
    expect(await update('b.ts@A')).toBe('')
    expect(errors()).toHaveLength(1)

    // The other component still has it.
    await edit('a.scss', '.a { top: 0 }')
    expect(await update('a.ts@A')).toContain('top: 0')
    expect(errors()).toHaveLength(1)

    await edit('_partial.scss', '$left: 2px;')
    expect(await update('b.ts@A')).toContain('left: 2px')
    expect(names().at(-1)).toBe('update')
  })

  it.each([
    ['a template', 'a.ts', files['a.ts'].replace('a.html', 'new.html'), 'new.html', 'text-2'],
    [
      'a stylesheet',
      'a.ts',
      files['a.ts'].replace('a.scss', 'n.scss'),
      'n.scss',
      '.text-2 {top: 0}',
    ],
    ['a partial', 'a.scss', '@use "./new";', '_new.scss', '.text-2 {top: 0}'],
  ])(
    'is made again when %s that is missing is created',
    async (_, file, content, created, text) => {
      const { code, create, edit, messages, update } = await start(files, options)
      await code('/a.ts')
      const told = await edit(file, content)
      if (!told.includes(UPDATE)) {
        // The edit of the metadata reloads the page, which shows the error then.
        expect(told).toContain('full-reload')
        await expect(code('/a.ts')).rejects.toThrow('Could not find')
        expect(await create(created, text)).toContain('full-reload')
        expect(await code('/a.ts')).toContain('text-2')
        return
      }
      expect(await update('a.ts@A')).toBe('')
      expect(messages().at(-1)).toMatchObject({ type: 'error' })
      expect(await create(created, text)).toContain(UPDATE)
      expect(await update('a.ts@A')).toContain('text-2')
      expect(messages().at(-1)).toEqual({ type: 'update', updates: [] })
    },
  )

  it('is not one that a page asks for twice', async () => {
    const { code, edit, names, update } = await start(files, options)
    await code('/a.ts')
    await edit('a.html', '<b></p>')
    // Two tabs.
    expect(await Promise.all([update('a.ts@A'), update('a.ts@A')])).toEqual(['', ''])
    expect(names().filter((name) => name === 'error')).toHaveLength(1)
  })
})

describe('an update', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss'"),
    'a.html': 'text-1',
    'a.scss': '.a { left: 1px }',
  }
  /** Of the last update that the page was told. */
  const timestampOf = (messages: HotPayload[]): number =>
    messages.filter((message) => message.type === 'custom').at(-1)!.data.timestamp

  it('is for every page that is open', async () => {
    const { code, edit, messages, update } = await start(files)
    await code('/a.ts')
    // In the same millisecond, too.
    vi.spyOn(Date, 'now').mockReturnValue(Date.now())
    cleanups.push(() => vi.restoreAllMocks())
    for (const [file, content, text] of [
      ['a.html', 'text-2', 'text-2'],
      ['a.scss', '.a { left: 2px }', 'left: 2px'],
    ] as const) {
      await edit(file, content)
      const timestamp = timestampOf(messages())
      const first = await update('a.ts@A', timestamp)
      expect(first).toContain(text)
      expect(await update('a.ts@A', timestamp)).toBe(first)
      // A page that has the module from before it, and asks when it runs that.
      expect(await update('a.ts@A', timestamp + 1000)).toBe(first)
      // A page that is opened after it has the new code already.
      expect(await code('/a.ts')).toContain(text)
      expect(await update('a.ts@A', timestamp + 1000)).toBe('')
    }
  })

  it('is not lost when the one before it is still compiled', async () => {
    let started = () => {}
    let wait: Promise<void> | undefined
    const { code, edit, messages, update } = await start(
      files,
      {},
      {
        css: {
          postcss: {
            plugins: [
              {
                postcssPlugin: 'wait',
                async Once() {
                  started()
                  await wait
                },
              },
            ],
          },
        },
      },
    )
    await code('/a.ts')
    await edit('a.html', 'text-2')
    let end = () => {}
    wait = new Promise((resolve) => (end = resolve))
    const isStarted = new Promise<void>((resolve) => (started = resolve))
    const first = update('a.ts@A', timestampOf(messages()))
    await isStarted
    await edit('a.html', 'text-3')
    end()
    expect(await first).toContain('text-2')
    expect(await update('a.ts@A', timestampOf(messages()))).toContain('text-3')
  })
})

describe('a file that is created or deleted', () => {
  it('is read again by the components compiled from it', async () => {
    const { code, create, remove, update } = await start({
      'tsconfig.json': '{}',
      'a.ts': component(
        "templateUrl: './a.html', styleUrl: './a.scss', exportAs: ID",
        "import { ID } from './id';",
      ),
      'a.html': 'text-1',
      'a.scss': '@use "./partial"; .a { left: partial.$left }',
      '_partial.scss': '$left: 1px;',
      'id.ts': "export const ID = 'id-1';",
    })
    expect(await code('/a.ts')).toContain('id-1')

    expect(await remove('id.ts')).toEqual(['full-reload'])
    await expect(code('/a.ts')).rejects.toThrow('exportAs must be a string')
    expect(await create('id.ts', "export const ID = 'id-2';")).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('id-2')

    // Deleted and written again, as by `git checkout`.
    for (const [file, content, text] of [
      ['a.html', 'text-2', 'text-2'],
      ['a.scss', '@use "./partial"; .b { left: partial.$left }', '.b[_ngcontent-%COMP%]'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
    ] as const) {
      expect(await remove(file)).toContain(UPDATE)
      const messages = await create(file, content)
      expect(messages).toContain(UPDATE)
      expect(messages).not.toContain('full-reload')
      expect(await update('a.ts@A')).toContain(text)
      expect(await code('/a.ts')).toContain(text)
    }
  })

  // As when another branch is checked out.
  it('is no error in an update of a component that is gone, which comes later if it is back', async () => {
    const files = { 'a.ts': component("templateUrl: './a.html'"), 'a.html': 'text-1' }
    const { code, edit, names, path, update } = await start(files)
    await code('/a.ts')
    unlinkSync(path('a.ts'))
    expect(await edit('a.html', 'text-2')).toContain(UPDATE)
    expect(await update('a.ts@A')).toBe('')
    expect(names()).not.toContain('error')
    // The watcher reports it as edited if it is created again within 100 ms.
    expect(await edit('a.ts', files['a.ts'])).toContain(UPDATE)
    expect(await update('a.ts@A')).toContain('text-2')
  })

  it.each([
    ['a template', "templateUrl: './b.html'", 'b.html', 'text-1'],
    ['a stylesheet', "template: '', styleUrl: './b.scss'", 'b.scss', '.text-1 { top: 0 }'],
    ['a partial', "template: '', styleUrl: './a.scss'", '_b.scss', '.text-1 { top: 0 }'],
    ['an import', "template: '', styleUrl: './a.css'", 'b.css', '.text-1 { top: 0 }'],
  ])('reloads a page with an error for %s that was missing', async (_, metadata, file, content) => {
    const { code, create } = await start({
      'a.ts': component(metadata),
      'a.scss': '@use "./b";',
      'a.css': '@import "./b.css";',
    })
    await expect(code('/a.ts')).rejects.toThrow(/Could not find|Can't find|ENOENT/)
    // Vite reloads for a new `.html` file as well.
    expect(new Set(await create(file, content))).toEqual(new Set(['full-reload']))
    expect(await code('/a.ts')).toContain('text-1')
  })

  // The watcher reports it as edited if it is created again within 100 ms. Not found, and not only
  // not read, if another file is created in between.
  it.each([{ jit: false }, { jit: true }])(
    'reloads a page with an error for a partial that was missing for a moment: %j',
    async (options) => {
      const { code, create, edit, jitResource, path } = await start(
        {
          'a.ts': component("template: '', styleUrl: './a.scss'"),
          'a.scss': '@use "./partial"; .a { left: partial.$left }',
          '_partial.scss': '$left: 1px;',
        },
        options,
      )
      const style = () => (options.jit ? jitResource() : code('/a.ts'))
      expect(await style()).toContain('left: 1px')
      unlinkSync(path('_partial.scss'))
      await create('other.txt', '')
      await edit('a.scss', '@use "./partial"; .b { left: partial.$left }')
      await expect(style()).rejects.toThrow("Can't find")
      expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['full-reload'])
      expect(await style()).toContain('left: 2px')
    },
  )

  it('reloads a page with an error for a script that was missing for a moment', async () => {
    const using = (value: string) => `import { ID } from './id'\n${component(`template: ${value}`)}`
    const { code, create, edit, path } = await start({
      'tsconfig.json': '{}',
      'a.ts': using('ID'),
      'id.ts': "export const ID = 'id-1'",
    })
    expect(await code('/a.ts')).toContain('id-1')
    unlinkSync(path('id.ts'))
    await create('other.txt', '')
    await edit('a.ts', using("ID + '!'"))
    await expect(code('/a.ts')).rejects.toThrow('template must be a string')
    expect(await edit('id.ts', "export const ID = 'id-2'")).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('id-2!')
  })

  // There, templates and styles are modules of their own.
  it.each([
    ['a template', "templateUrl: './b.html'", 'b.html', 'text-1'],
    ['a stylesheet', "template: '', styleUrl: './b.scss'", 'b.scss', '.text-1 { top: 0 }'],
    ['a partial', "template: '', styleUrl: './a.scss'", '_b.scss', '.text-1 { top: 0 }'],
    [
      'a partial of an inline style',
      "template: '', styles: '@use \"./b\";'",
      '_b.scss',
      '.text-1 { top: 0 }',
    ],
  ])('reloads a page with an error for %s in JIT mode', async (_, metadata, file, content) => {
    const { code, create, edit, jitResource, remove } = await start(
      { 'a.ts': component(metadata), 'a.scss': '@use "./b";' },
      { jit: true, inlineStylesExtension: 'scss' },
    )
    await expect(jitResource()).rejects.toThrow(/Failed to read|Can't find/)
    expect(new Set(await create(file, content))).toEqual(new Set(['full-reload']))
    expect(await jitResource()).toContain('text-1')

    // The component does not use it any more.
    expect(await remove(file)).toContain('full-reload')
    await expect(jitResource()).rejects.toThrow(/Failed to read|Can't find/)
    expect(await edit('a.ts', component("template: ''"))).toEqual(['full-reload'])
    await code('/a.ts')
    expect(await create('other.txt', '')).toEqual([])
  })

  it('reloads a page that has a script of it', async () => {
    const files = {
      'main.ts': "import './a'; import './late'; import './a.css';",
      'a.ts': component("template: ''", "import { b } from './b'; console.log(b);"),
      'b.ts': "export const b = 'text-1';",
      'late.ts': component("template: 'text-1'"),
      'a.css': '',
      // Only a class name in the stylesheet of the page.
      'scanned.ts': "export const c = 'text-1';",
    }
    let path: (file: string) => string = String
    const { code, create, edit, remove, ...started } = await start(
      files,
      {},
      {
        plugins: [
          {
            name: 'scanner',
            enforce: 'pre',
            transform(_, id) {
              if (id.endsWith('.css')) this.addWatchFile(path('scanned.ts'))
            },
          },
        ],
      },
    )
    path = started.path
    for (const file of ['main.ts', 'a.ts', 'b.ts', 'late.ts', 'a.css']) await code(`/${file}`)

    // Deleted and written again, as by `git checkout`: a component, and what one imports.
    for (const file of ['late.ts', 'b.ts'] as const) {
      expect(await remove(file), file).toContain('full-reload')
      expect(await create(file, files[file].replace('text-1', 'text-2')), file).toContain(
        'full-reload',
      )
      expect(await code(`/${file}`), file).toContain('text-2')
    }

    expect(await remove('scanned.ts')).toEqual(['update'])
    expect(await create('scanned.ts', files['scanned.ts'])).toEqual(['update'])
    // The page was loaded without it before it is deleted.
    expect(await edit('main.ts', "import './a';")).toEqual(['full-reload'])
    await code('/main.ts')
    expect(await remove('late.ts')).not.toContain('full-reload')
  })

  it('is a file of the component after that, too', async () => {
    const { code, edit, create, update } = await start(
      {
        'a.ts': component("template: '', styleUrl: './a.scss', styles: ['.b { top: 0 }']"),
        'a.scss': '.a { top: 0 }',
      },
      { inlineStylesExtension: 'scss' },
    )
    await code('/a.ts')
    // First a partial of a stylesheet, then one of an inline style.
    const inline = component(`template: '', styleUrl: './a.scss', styles: ['@use "./inline";']`)
    for (const [user, use, partial] of [
      ['a.scss', '@use "./partial";', '_partial.scss'],
      ['a.ts', inline, '_inline.scss'],
    ] as const) {
      expect(await edit(user, use)).toContain(UPDATE)
      expect(await update('a.ts@A')).toBe('')
      expect(await create(partial, '.c { left: 1px }')).toContain(UPDATE)
      expect(await update('a.ts@A')).toContain('left: 1px')
      expect(await edit(partial, '.c { left: 2px }')).toContain(UPDATE)
      expect(await update('a.ts@A')).toContain('left: 2px')
    }
  })

  it('does nothing for one that no component uses', async () => {
    const { code, create, remove } = await start({ 'a.ts': component("template: ''") })
    await code('/a.ts')
    expect(await create('b.ts', '')).toEqual([])
    expect(await create('b.scss', '')).toEqual([])
    expect(await remove('b.ts')).toEqual([])
  })
})

describe('a file that is emptied before it is written', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']"),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
  }

  it.each([
    ['a.html', 'text-2', 'text-2'],
    ['a.scss', '.b { top: 0 }', '.b[_ngcontent-%COMP%]'],
    ['_partial.scss', '$left: 2px;', 'left: 2px'],
    ['a.ts', files['a.ts'].replace('1px', '2px'), 'top: 2px'],
  ])('is read when it has its contents: %s', async (file, content, text) => {
    const { code, path, report, update } = await start(files)
    await code('/a.ts')
    writeFileSync(path(file), '')
    // The watcher drops the event of the second write.
    setTimeout(() => writeFileSync(path(file), content), 60)
    const messages = await report('change', file)
    expect(messages).toContain(UPDATE)
    expect(messages).not.toContain('full-reload')
    expect(await update('a.ts@A')).toContain(text)
    expect(await code('/a.ts')).toContain(text)
  })

  it('is loaded again by a page that got it empty, when it is as before', async () => {
    const { code, edit, path, server } = await start(files)
    const { moduleGraph } = server.environments.client
    await code('/a.ts')
    writeFileSync(path('a.ts'), '')
    moduleGraph.invalidateModule(moduleGraph.getModuleById(normalizePath(path('a.ts')))!)
    expect(await code('/a.ts')).not.toContain('class A')
    expect(await edit('a.ts', files['a.ts'])).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('class A')
  })
})

describe('a file that is emptied for good', () => {
  const files = {
    'a.ts': component("templateUrl: './a.html', styleUrl: './a.css'"),
    'a.html': '<b>text-1</b>',
    'a.css': 'b { top: 0 }',
  }

  it('gives the component an empty template', async () => {
    const { code, edit, names, update } = await start(files)
    await code('/a.ts')
    expect(await edit('a.html', '')).toContain(UPDATE)
    const updated = await update('a.ts@A')
    // Like a page that is loaded now.
    const templateOf = (js: string) =>
      /template:\s*function A_Template[^]*?\}/.exec(js)?.[0].replace(/\s+/g, '')
    expect(updated).toContain('ɵɵdefineComponent')
    expect(templateOf(updated)).toBeDefined()
    expect(templateOf(updated)).toBe(templateOf(await code('/a.ts')))
    expect(updated).toContain('b[_ngcontent-%COMP%]')
    // The page has it now, so there is nothing to do for the same text.
    expect(await edit('a.html', '')).not.toContain(UPDATE)
    expect(await edit('a.html', '<b>text-2</b>')).toContain(UPDATE)
    expect(await update('a.ts@A')).toContain('text-2')
    expect(names()).not.toContain('full-reload')
  })
})

// As by an editor that saves a file, and formats it. The watcher drops the event of a change that
// is less than 50 ms after another one of the file.
describe('a file that is saved twice in a moment', () => {
  const files = {
    'a.ts': component(
      "templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }']",
      "import { value } from './value';\nvalue();",
    ),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
    'value.ts': "export const value = () => 'text-1';",
  }
  const started = async ({ jit = false, files: other = {}, plugins = [] as Plugin[] } = {}) => {
    const options = { inlineStylesExtension: 'scss' as const, jit }
    const project = await start({ ...files, ...other }, options, { plugins })
    await project.code('/a.ts')
    await project.code('/value.ts')
    // The time of the steps of a test does not count, however long they take.
    vi.useFakeTimers({ toFake: ['setTimeout', 'performance'] })
    cleanups.push(() => vi.useRealTimers())
    return {
      ...project,
      /** The number of changes that the watcher reports. */
      countChanges: () => {
        const changes = vi.fn()
        project.server.watcher.on('change', changes)
        return () => changes.mock.calls.length
      },
      /** Lets the time pass in which the watcher drops changes, and what comes of that. */
      settle: async () => {
        await vi.advanceTimersByTimeAsync(100)
        vi.useRealTimers()
        await new Promise((resolve) => setTimeout(resolve, 100))
      },
      /** Writes `content`, after which the watcher is silent. Returns what the page is told. */
      writeAgain: async (file: string, content: string) => {
        writeFileSync(project.path(file), content)
        const known = project.names().length
        await vi.advanceTimersByTimeAsync(100)
        vi.useRealTimers()
        await vi.waitFor(() => expect(project.names().length).toBeGreaterThan(known), 10_000)
        return project.names().slice(known)
      },
    }
  }

  it.each([
    ['a.html', '<b', 'text-2', 'text-2'],
    ['a.scss', '.a { left: $nope }', '.b { top: 0 }', '.b[_ngcontent-%COMP%]'],
    ['_partial.scss', '$right: 1px;', '$left: 2px;', 'left: 2px'],
    ['a.ts', files['a.ts'].replace('1px', '$nope'), files['a.ts'].replace('1px', '2px'), 'top: 2'],
  ])('has no error of the first time: %s', async (file, first, second, text) => {
    const { edit, code, names, update, writeAgain } = await started()
    expect(await edit(file, first)).toContain(UPDATE)
    expect(await update('a.ts@A')).toBe('')
    expect(names()).toContain('error')

    const messages = await writeAgain(file, second)
    expect(messages).toContain(UPDATE)
    expect(messages).not.toContain('full-reload')
    expect(await update('a.ts@A')).toContain(text)
    // Vite's client removes the error.
    expect(names().at(-1)).toBe('update')
    expect(await code('/a.ts')).toContain(text)
  })

  it('reloads the page for the second time, too', async () => {
    const { edit, code, writeAgain } = await started()
    expect(await edit('value.ts', files['value.ts'].replace('1', '2'))).toEqual(['full-reload'])
    expect(await code('/value.ts')).toContain('text-2')
    expect(await writeAgain('value.ts', files['value.ts'].replace('1', '3'))).toEqual([
      'full-reload',
    ])
    expect(await code('/value.ts')).toContain('text-3')
  })

  it('has no error of the first time in JIT mode', async () => {
    const { edit, jitResource, writeAgain } = await started({
      jit: true,
      files: { 'a.ts': component("template: '', styleUrl: './a.scss'") },
    })
    expect(await jitResource()).toContain('left: 1px')
    expect(await edit('a.scss', '.a { left: $nope }')).toEqual(['full-reload'])
    await expect(jitResource()).rejects.toThrow('Undefined variable')
    const messages = await writeAgain('a.scss', '.a { left: 2px }')
    expect(new Set(messages)).toEqual(new Set(['full-reload']))
    expect(await jitResource()).toContain('left: 2px')
  })

  // By the time the file changes, no component is known to be compiled from it.
  it.each([
    ['a.html', 'a.ts', "template: ''", "templateUrl: './a.html'", (text: string) => text],
    [
      'a.css',
      'a.ts',
      "template: '<b></b>'",
      "template: '<b></b>', styleUrl: './a.css'",
      (text: string) => `.${text} { top: 0 }`,
    ],
    [
      '_new.scss',
      'a.ts',
      "template: '<b></b>', styles: 'b { left: 0 }'",
      "template: '<b></b>', styles: '@use \"./new\"; b { left: 0 }'",
      (text: string) => `.${text} { top: 0 }`,
    ],
    [
      '_new.scss',
      'b.scss',
      'b { left: 0 }',
      '@use "./new"; b { left: 0 }',
      (text: string) => `.${text} { top: 0 }`,
    ],
    [
      'text.js',
      'a.ts',
      "template: ''",
      'template: TEXT',
      (text: string) => `export const TEXT = '${text}'`,
    ],
  ])(
    'is read again by a component that has just started to use it: %s in %s',
    async (file, user, without, using, content) => {
      const source = (text: string) =>
        user === 'a.ts' ? component(text, "import { TEXT } from './text.js';\nTEXT;") : text
      const { edit, code, names, countChanges, writeAgain } = await started({
        files: {
          'text.js': "export const TEXT = 'text-0'",
          'a.ts': component("template: '<b></b>', styleUrl: './b.scss'"),
          'b.scss': 'b { left: 1px }',
          [file]: content('text-0'),
          [user]: source(without),
        },
      })
      const count = countChanges()
      await edit(file, content('text-1'))
      vi.advanceTimersByTime(1)
      await edit(user, source(using))
      expect(await code('/a.ts')).toContain('text-1')

      const messages = await writeAgain(file, content('text-2'))
      expect(messages[0]).toBe(file === 'text.js' ? 'full-reload' : UPDATE)
      expect(await code('/a.ts')).toContain('text-2')
      expect(count()).toBe(3)
      expect(names()).not.toContain('error')
    },
  )

  it('is not reported again when it did not change', async () => {
    const { edit, names, countChanges, settle } = await started()
    const count = countChanges()
    await edit('a.html', 'text-2')
    await edit('a.html', 'text-3')
    await settle()
    expect(count()).toBe(2)
    expect(names().filter((name) => name === UPDATE)).toHaveLength(1)
  })

  it('is not reported again when it did not change for a component that has just started to use it', async () => {
    const { edit, code, countChanges, settle } = await started({
      files: { 'a.ts': component("template: ''") },
    })
    const count = countChanges()
    await edit('a.html', 'text-2')
    vi.advanceTimersByTime(1)
    await edit('a.ts', component("templateUrl: './a.html'"))
    expect(await code('/a.ts')).toContain('text-2')
    await settle()
    expect(count()).toBe(2)
  })

  it('is left to the watcher if no component uses it', async () => {
    const { edit, path, countChanges, settle } = await started({ files: { 'b.html': '' } })
    const count = countChanges()
    await edit('b.html', 'text-1')
    writeFileSync(path('b.html'), 'text-2')
    await settle()
    expect(count()).toBe(1)
  })

  it('is not reported again when Vite is about to handle the second time', async () => {
    let handles = Promise.resolve()
    const plugin: Plugin = { name: 'slow', watchChange: () => handles }
    const { edit, countChanges, settle } = await started({ plugins: [plugin] })
    const count = countChanges()
    await edit('a.html', 'text-2')
    let handle = () => {}
    handles = new Promise((resolve) => (handle = resolve))
    const edited = edit('a.html', 'text-3')
    await settle()
    handle()
    await edited
    expect(count()).toBe(2)
  })
})

describe('while a component is compiled', () => {
  /** A project in which a stylesheet waits after Sass has read it, once `hold` was called. */
  const startSlow = async (component: string, options: PluginOptions = {}) => {
    let started = () => {}
    let wait: Promise<void> | undefined
    const plugin = {
      postcssPlugin: 'wait',
      async Once() {
        started()
        await wait
      },
    }
    const project = await start(
      {
        'a.ts': component,
        'a.scss': '@use "./partial"; .a { left: partial.$left }',
        '_partial.scss': '$left: 1px;',
        'a.html': 'text-1',
      },
      options,
      { css: { postcss: { plugins: [plugin] } } },
    )
    return {
      ...project,
      hold: () => {
        let end = () => {}
        wait = new Promise((resolve) => (end = resolve))
        const isStarted = new Promise<void>((resolve) => (started = resolve))
        return { isStarted, end }
      },
    }
  }

  it('a file that is saved is in what the component gives after that', async () => {
    // The update of an open page would compile the styles before the test does.
    const { code, edit, hold } = await startSlow(component("template: '', styleUrl: './a.scss'"), {
      liveReload: false,
    })
    await code('/a.ts')
    await edit('_partial.scss', '$left: 2px;')

    // The partial is read, but the stylesheet not compiled yet.
    const { isStarted, end } = hold()
    const first = code('/a.ts')
    await isStarted
    const edited = edit('_partial.scss', '$left: 3px;')
    await new Promise((resolve) => setTimeout(resolve, 50))
    end()
    await first
    await edited
    expect(await code('/a.ts')).toContain('left: 3px')
  })

  // Until it is compiled, nothing tells that the component has the file.
  it.each([
    ['_partial.scss', '$left: 2px;', 'left: 1px', 'left: 2px'],
    ['a.scss', '.a { left: 2px }', 'left: 1px', 'left: 2px'],
    ['a.html', 'text-2', 'text-1', 'text-2'],
  ])(
    'a file that is saved updates a component that is new: %s',
    async (file, content, before, after) => {
      const { code, edit, names, update, hold } = await startSlow(
        component("templateUrl: './a.html', styleUrl: './a.scss'"),
      )
      const { isStarted, end } = hold()
      const first = code('/a.ts')
      await isStarted
      expect(await edit(file, content)).not.toContain(UPDATE)
      end()
      expect(await first).toContain(before)
      await vi.waitFor(() => expect(names()).toContain(UPDATE), 10_000)
      expect(await update('a.ts@A')).toContain(after)
      expect(await code('/a.ts')).toContain(after)
    },
  )

  describe('several components', () => {
    /** Starts to compile a component for each name, which end one after another. */
    const startSeveral = async (options: PluginOptions = {}, environment = 'client') => {
      const project = await startSlow('', options)
      const { server, code, hold, path } = project
      const events = vi.fn()
      for (const event of ['change', 'add', 'unlink']) server.watcher.on(event, events)
      /** Has only what `run` compiles wait. */
      const wait = async (name: string, run: () => Promise<string>) => {
        const { isStarted, end } = hold()
        cleanups.push(end)
        // Not thrown before the test looks at it.
        const result = run().catch(({ message }: Error) => `error: ${message}`)
        await isStarted
        hold().end()
        return { name, result, end }
      }
      const compile = (name: string, metadata = '', styleUrl = '') => {
        const urls = [styleUrl, `./${name}.css`].filter(Boolean)
        const use = `${metadata || "template: ''"}, styleUrls: ${JSON.stringify(urls)}`
        writeFileSync(path(`${name}.ts`), component(use))
        writeFileSync(path(`${name}.css`), `.${name} { top: 0 }`)
        return wait(name, () => code(`/${name}.ts`, environment))
      }
      const moment = () => new Promise((resolve) => setTimeout(resolve, 100))
      return { ...project, wait, compile, moment, watched: () => events.mock.calls.length }
    }

    it('are told of a file that is saved once', async () => {
      const { compile, code, edit, moment, names, update, watched } = await startSeveral()
      const using = "templateUrl: './a.html'"
      const early = [
        await compile('b', using),
        await compile('c', using),
        await compile('d', using),
      ]
      expect(await edit('a.html', 'text-2')).not.toContain(UPDATE)
      // This one has the new text.
      const late = await compile('e', using)
      for (const { result, end } of early) {
        end()
        expect(await result).toContain('text-1')
        await moment()
      }
      const told = [UPDATE, UPDATE, UPDATE]
      await vi.waitFor(
        () => expect(names().filter((name) => name === UPDATE)).toEqual(told),
        10_000,
      )
      for (const { name } of early) {
        expect(await update(`${name}.ts@A`)).toContain('text-2')
        expect(await code(`/${name}.ts`)).toContain('text-2')
      }
      late.end()
      expect(await late.result).toContain('text-2')
      await moment()
      expect(names().filter((name) => name === UPDATE)).toEqual(told)
      // Vite and other plugins know of it.
      expect(watched()).toBe(1)
    })

    it('are told of files that are created once', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const { compile, code, create, moment, names, watched } = await startSeveral()
      const early = [
        await compile('b', '', './new-1.css'),
        await compile('c', '', './new-2.css'),
        await compile('d', '', './new-1.css'),
        await compile('e', "template: '</i>'"),
      ]
      expect(await create('new-1.css', '.new { top: 1px }')).toEqual([])
      expect(await create('new-2.css', '.new { top: 2px }')).toEqual([])
      expect(await create('new.txt', '')).toEqual([])
      // Not of what begins after that, or the page is loaded again and again.
      const late = await compile('f', "template: '</i>'")
      for (const { result, end } of early) {
        end()
        expect(await result).toMatch(/^error: .*(new-|Unexpected closing tag)/s)
        await moment()
      }
      await vi.waitFor(() => expect(names()).toContain('full-reload'), 10_000)
      expect(await code('/b.ts')).toContain('top: 1px')
      expect(await code('/c.ts')).toContain('top: 2px')
      expect(await code('/d.ts')).toContain('top: 1px')
      late.end()
      expect(await late.result).toContain('error: ')
      await moment()
      expect(names()).toEqual(['full-reload'])
      expect(watched()).toBe(3)

      // A later one is told again.
      const next = [await compile('g', '', './new-3.css'), await compile('h', '', './new-3.css')]
      expect(await create('new-3.css', '.new { top: 3px }')).toEqual(['full-reload'])
      for (const { result, end } of next.reverse()) {
        end()
        expect(await result).toContain('new-3.css')
        await moment()
      }
      await vi.waitFor(() => expect(names()).toEqual(['full-reload', 'full-reload']), 10_000)
      expect(await code('/g.ts')).toContain('top: 3px')
      expect(await code('/h.ts')).toContain('top: 3px')
      await moment()
      expect(names()).toEqual(['full-reload', 'full-reload'])
      expect(watched()).toBe(4)
    })

    // Only the one that the component names is known to be missing.
    it.each([
      ['new.css', './new.css'],
      ['_new.scss', './a.scss'],
    ])('are updated once when their updates fail without %s', async (file, styleUrl) => {
      const { wait, code, create, edit, moment, names, path, update, watched } =
        await startSeveral()
      writeFileSync(path('a.scss'), '@use "./new";')
      const files = ['b', 'c', 'd']
      const updates = []
      for (const name of files) {
        await edit(`${name}.ts`, component("template: ''"))
        await code(`/${name}.ts`)
        await edit(`${name}.css`, `.${name} { top: 0 }`)
        const use = component(`template: '', styleUrls: ['${styleUrl}', './${name}.css']`)
        expect(await edit(`${name}.ts`, use)).toEqual([UPDATE])
        updates.push(await wait(name, () => update(`${name}.ts@A`)))
      }
      const known = watched()
      expect(await create(file, '.new { top: 1px }')).toEqual([])
      for (const { result, end } of updates) {
        end()
        expect(await result).toBe('')
        await moment()
      }
      const updated = () => names().filter((name) => name === UPDATE)
      await vi.waitFor(() => expect(updated()).toHaveLength(3), 10_000)
      for (const name of files) expect(await update(`${name}.ts@A`)).toContain('top: 1px')
      await moment()
      expect(updated()).toHaveLength(3)
      expect(names()).not.toContain('full-reload')
      expect(watched()).toBe(known + 1)
    })

    it('are told when another page has compiled what failed', async () => {
      const { compile, code, edit, names, path } = await startSeveral()
      writeFileSync(path('a.html'), '</i>')
      const failed = await compile('b', "templateUrl: './a.html'")
      const other = await compile('c')
      // Vite reloads the page for an `.html` file that it knows no module of.
      expect(await edit('a.html', 'text-2')).toEqual(['full-reload'])
      failed.end()
      expect(await failed.result).toContain('error: ')
      expect(await code('/b.ts')).toContain('text-2')
      expect(names()).toEqual(['full-reload'])
      other.end()
      expect(await other.result).toContain('.c')
      await vi.waitFor(() => expect(names()).toEqual(['full-reload', 'full-reload']), 10_000)
    })

    it.each([{}, { liveReload: false }])(
      'are loaded again by a server once: %j',
      async (options) => {
        vi.spyOn(console, 'warn').mockImplementation(() => {})
        const { server, compile, code, create, edit, moment, names, path } = await startSeveral(
          options,
          'ssr',
        )
        // It may have been rendered with the others.
        const parent = component(
          "template: ''",
          '((globalThis as any).devServerEvents ??= []).push(1);',
        )
        writeFileSync(path('parent.ts'), parent)
        const loads: number[] = ((globalThis as any).devServerEvents = [])
        await server.ssrLoadModule('/parent.ts')

        const missing = [await compile('b', '', './new.css'), await compile('c', '', './new.css')]
        const using = "templateUrl: './a.html'"
        const old = [await compile('d', using), await compile('e', using)]
        await edit('a.html', 'text-2')
        await create('new.css', '.new { top: 1px }')
        const toRunner = vi.spyOn(server.environments.ssr.hot, 'send')
        for (const { result, end } of [...missing, ...old]) {
          end()
          expect(await result).toMatch(/new\.css|text-1/)
          await moment()
        }
        await vi.waitFor(() => expect(toRunner).toHaveBeenCalled(), 10_000)
        for (const { name } of missing)
          expect(await code(`/${name}.ts`, 'ssr')).toContain('top: 1px')
        for (const { name } of old) expect(await code(`/${name}.ts`, 'ssr')).toContain('text-2')
        expect(loads).toHaveLength(1)
        await server.ssrLoadModule('/parent.ts')
        expect(loads).toHaveLength(2)
        await moment()
        // The runner asks for its modules in other messages.
        const told = toRunner.mock.calls.filter(
          ([message]) => (message as unknown as HotPayload).type === 'full-reload',
        )
        expect(told).toHaveLength(1)
        if (options.liveReload === false) expect(names()).toEqual([])
      },
    )
  })

  it.each([
    ['_partial.scss', '$left: 2px;', 'left: 1px', 'left: 2px'],
    ['a.html', 'text-2', 'text-1', 'text-2'],
  ])(
    'a file that is saved updates one that is about to use it: %s',
    async (file, content, before, after) => {
      const { code, edit, names, update, hold } = await startSlow(component("template: ''"))
      await code('/a.ts')
      const { isStarted, end } = hold()
      const use = component("templateUrl: './a.html', styleUrl: './a.scss'")
      expect(await edit('a.ts', use)).toEqual([UPDATE])
      const first = update('a.ts@A')
      await isStarted
      expect(await edit(file, content)).not.toContain(UPDATE)
      end()
      expect(await first).toContain(before)
      await vi.waitFor(() => expect(names()).toContain(UPDATE), 10_000)
      expect(await update('a.ts@A')).toContain(after)
      expect(await code('/a.ts')).toContain(after)
    },
  )

  it('a page that gets the old one is updated by the next save', async () => {
    const { code, edit, update, hold } = await startSlow(component("templateUrl: './a.html'"))
    await code('/a.ts')
    const { isStarted, end } = hold()
    // The page has not asked for the update yet when a second one loads the component.
    const using = component("templateUrl: './a.html', styleUrl: './a.scss'")
    expect(await edit('a.ts', using)).toEqual([UPDATE])
    const second = code('/a.ts')
    await isStarted
    expect(await edit('a.html', 'text-2')).toContain(UPDATE)
    end()
    expect(await second).toContain('text-1')
    // That is the first page. The second one had no component yet when the update was sent.
    expect(await update('a.ts@A')).toContain('text-2')

    expect(await edit('a.html', 'text-2')).toContain(UPDATE)
    expect(await update('a.ts@A')).toContain('text-2')
    expect(await edit('a.html', 'text-2')).not.toContain(UPDATE)
  })

  // The update has an edit that the watcher reports later: the page has it by then, it seems.
  it('a page that gets the old one is updated with what another page has', async () => {
    const using = (style: string) => component(`templateUrl: './a.html', styleUrl: './${style}'`)
    const { code, create, edit, hold, path, report, update } = await startSlow(using('a.scss'))
    await code('/a.ts')
    writeFileSync(path('b.css'), '')
    expect(await edit('a.ts', using('b.css'))).toEqual([UPDATE])
    const { isStarted, end } = hold()
    const second = code('/a.ts')
    await isStarted
    hold().end()
    // The styles are compiled anew.
    await create('other.txt', '')
    writeFileSync(path('a.html'), 'text-2')
    expect(await update('a.ts@A')).toContain('text-2')
    expect(await report('change', 'a.html')).not.toContain(UPDATE)
    end()
    expect(await second).toContain('text-1')
    expect(await update('a.ts@A')).toContain('text-2')
    expect(await code('/a.ts')).toContain('text-2')
  })

  // As above, but the update is still being compiled when the page has the component.
  it('a page that got the old one is updated with what another page gets then', async () => {
    const using = (styles: string) => component(`template: '', styleUrls: [${styles}]`)
    const { code, edit, hold, path, report, update } = await startSlow(using("'./a.scss'"))
    await code('/a.ts')
    writeFileSync(path('b.css'), '')
    writeFileSync(path('c.css'), '.c { left: 1px }')
    expect(await edit('a.ts', using("'./b.css', './c.css'"))).toEqual([UPDATE])
    const { isStarted, end } = hold()
    const first = update('a.ts@A')
    await isStarted
    hold().end()
    expect(await code('/a.ts')).toContain('left: 1px')
    writeFileSync(path('c.css'), '.c { left: 2px }')
    end()
    expect(await first).toContain('left: 2px')
    expect(await update('a.ts@A')).toContain('left: 2px')
    expect(await report('change', 'c.css')).toContain(UPDATE)
  })

  it('two pages that ask for an update at the same time get the same one', async () => {
    const { code, edit, hold, path, report, update } = await startSlow(
      component("template: '', styleUrls: ['./b.css', './c.css']"),
    )
    writeFileSync(path('b.css'), '.b { left: 1px }')
    writeFileSync(path('c.css'), '')
    await code('/a.ts')
    expect(await edit('c.css', '.c { top: 1px }')).toContain(UPDATE)
    // The first one has read the old `b.css`.
    const { isStarted, end } = hold()
    const first = update('a.ts@A')
    await isStarted
    hold().end()
    writeFileSync(path('b.css'), '.b { left: 2px }')
    expect(await update('a.ts@A')).toContain('left: 2px')
    // The pages have that.
    expect(await report('change', 'b.css')).not.toContain(UPDATE)
    end()
    expect(await first).toContain('left: 2px')
  })

  it('a page that got a newer one is not updated with an older one', async () => {
    const using = (styles: string) => component(`template: '', styleUrls: [${styles}]`)
    const { code, create, edit, hold, path, update } = await startSlow(using("'./a.scss'"))
    await code('/a.ts')
    writeFileSync(path('b.css'), '')
    writeFileSync(path('c.css'), '.c { left: 1px }')
    writeFileSync(path('d.ts'), component("template: '</i>'"))
    expect(await edit('a.ts', using("'./b.css', './c.css'"))).toEqual([UPDATE])
    // As above: a page has the old one, which needs the update.
    const { isStarted, end } = hold()
    const first = update('a.ts@A')
    await isStarted
    hold().end()
    expect(await code('/a.ts')).toContain('left: 1px')
    writeFileSync(path('c.css'), '.c { left: 2px }')
    end()
    expect(await first).toContain('left: 2px')
    // A new file reloads a page with an error. No update is sent.
    await expect(code('/d.ts')).rejects.toThrow('Unexpected closing tag')
    expect(await create('c.css', '.c { left: 3px }')).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('left: 3px')
    expect(await update('a.ts@A')).toBe('')
  })

  // The update for the page that got the old one is from before the edit of the other file.
  it.each([
    ['id.ts', "import { ID } from './id';"],
    ['b.ts', "import { ID } from './b';"],
  ])('a page that gets the old one has an edit of %s after that', async (file, importId) => {
    const using = (style: string) =>
      component(`templateUrl: './a.html', styleUrl: './${style}', host: { id: ID }`, importId)
    const { code, edit, create, remove, update, hold, path } = await startSlow(using('a.scss'))
    const idOf = (id: string) =>
      `${file === 'b.ts' ? component("template: ''") : ''}export const ID = '${id}';`
    await create(file, idOf('id-1'))
    if (file === 'b.ts') await code('/b.ts')

    const makeOutdated = async (text: string) => {
      // Not compiled yet.
      writeFileSync(path(`${text}.css`), '.a { top: 0 }')
      expect(await edit('a.ts', using(`${text}.css`))).toEqual([UPDATE])
      const { isStarted, end } = hold()
      const first = code('/a.ts')
      await isStarted
      expect(await edit('a.html', text)).toContain(UPDATE)
      end()
      expect(await first).not.toContain(`${text}"`)
      expect(await update('a.ts@A')).toContain(`${text}"`)
    }

    await code('/a.ts')
    await makeOutdated('text-2')
    expect(await edit(file, idOf('id-2'))).toEqual(['full-reload'])
    expect(await code('/a.ts')).toMatch(/text-2.*id-2|id-2.*text-2/s)
    expect(await update('a.ts@A')).toBe('')

    await makeOutdated('text-3')
    await remove(file)
    expect(await create(file, idOf('id-3'))).toContain('full-reload')
    expect(await code('/a.ts')).toMatch(/text-3.*id-3|id-3.*text-3/s)
    expect(await update('a.ts@A')).toBe('')
  })

  it.each([
    ["template: '</i>'", "template: 'text-2'", 'text-2', [UPDATE]],
    ["template: 'text-1'", "template: 'text-2'", 'text-2', [UPDATE]],
    ["template: 'text-1'", "template: '</i>'", '', [UPDATE, 'error']],
  ])('an update that is later than the next one is dropped: %s', async (slow, next, text, told) => {
    const { code, edit, names, update, hold } = await startSlow(component("template: ''"))
    await code('/a.ts')
    const { isStarted, end } = hold()
    await edit('a.ts', component(`${slow}, styleUrl: './a.scss'`))
    const first = update('a.ts@A')
    await isStarted
    expect(await edit('a.ts', component(next))).toEqual([UPDATE])
    expect(await update('a.ts@A')).toContain(text)
    end()
    expect(await first).toBe('')
    expect(names()).toEqual(told)
  })

  // An update does not help the page that has only the error.
  it.each([
    ['a.ts', component("template: '</i>', styleUrl: './a.scss'"), component("template: 'text-2'")],
    ['a.html', '</i>', 'text-2'],
  ])('a page that gets the error of the old one is reloaded: %s', async (file, broken, fixed) => {
    const { code, edit, names, hold } = await startSlow(
      component(file === 'a.ts' ? "template: ''" : "templateUrl: './a.html'"),
    )
    await code('/a.ts')
    const { isStarted, end } = hold()
    if (file !== 'a.ts') {
      await edit('a.ts', component("templateUrl: './a.html', styleUrl: './a.scss'"))
    }
    await edit(file, broken)
    const second = expect(code('/a.ts')).rejects.toThrow('Unexpected closing tag')
    await isStarted
    expect(await edit(file, fixed)).toContain(UPDATE)
    end()
    await second
    await vi.waitFor(() => expect(names()).toContain('full-reload'), 10_000)
    expect(await code('/a.ts')).toContain('text-2')
  })

  // Vite resolves the import of the template after the component is compiled.
  it('a page that did not find a deleted template is reloaded when it is there again', async () => {
    const using = (style: string) => component(`templateUrl: './a.html', styleUrl: './${style}'`)
    const { code, create, edit, hold, path, report } = await startSlow(using('a.scss'))
    await code('/a.ts')
    writeFileSync(path('b.css'), '')
    await edit('a.ts', using('b.css'))
    const { isStarted, end } = hold()
    const failed = expect(code('/a.ts')).rejects.toThrow('Failed to resolve import')
    await isStarted
    unlinkSync(path('a.html'))
    await report('unlink', 'a.html')
    end()
    await failed
    // Vite also updates the template itself.
    expect(await create('a.html', 'text-2')).toEqual(['full-reload', 'update'])
    expect(await code('/a.ts')).toContain('text-2')
  })

  // It is not reported if Vite's watcher is told to watch it just before it would find it.
  describe.each([['reported'], ['not reported']])('a file that is created and %s', (how) => {
    const create = async (project: Awaited<ReturnType<typeof startSlow>>, content: string) => {
      if (how === 'reported') await project.create('b.css', content)
      else writeFileSync(project.path('b.css'), content)
    }
    const using = component("template: '<b></b>', styleUrls: ['./b.css', './a.scss']")

    it('is found by a component of a new page', async () => {
      const project = await startSlow(using)
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const { isStarted, end } = project.hold()
      const failed = expect(project.code('/a.ts')).rejects.toThrow('b.css')
      await isStarted
      await create(project, '.b { top: 2px }')
      expect(project.names()).not.toContain('full-reload')
      end()
      await failed
      await vi.waitFor(() => expect(project.names()).toContain('full-reload'), 10_000)
      expect(await project.code('/a.ts')).toContain('top: 2px')
    })

    it('reloads the page also when another one has the component by then', async () => {
      const project = await startSlow(using)
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const { isStarted, end } = project.hold()
      const failed = expect(project.code('/a.ts')).rejects.toThrow('b.css')
      await isStarted
      if (how === 'not reported') writeFileSync(project.path('b.css'), '.b { top: 2px }')
      end()
      await failed
      if (how === 'reported') writeFileSync(project.path('b.css'), '.b { top: 2px }')
      expect(await project.code('/a.ts')).toContain('top: 2px')
      // The plugin reports it, too, if it is not reported soon. `report` forgets what was sent.
      const messages = project.names()
      if (how === 'reported') await project.report('add', 'b.css')
      const all = () => [...messages, ...project.names()]
      await vi.waitFor(() => expect(all()).toContain('full-reload'), 10_000)
    })

    it('is found by the update of a component', async () => {
      const project = await startSlow(component("template: ''"))
      const { code, edit, names, update, hold } = project
      await code('/a.ts')
      const { isStarted, end } = hold()
      expect(await edit('a.ts', using)).toEqual([UPDATE])
      const failed = update('a.ts@A')
      await isStarted
      await create(project, '.b { top: 2px }')
      const known = names().length
      end()
      expect(await failed).toBe('')
      await vi.waitFor(() => expect(names().slice(known)).toContain(UPDATE), 10_000)
      expect(await update('a.ts@A')).toContain('top: 2px')
      expect(names().at(-1)).toBe('update')
    })
  })

  // The watcher is told to watch the file for the component that has it, and never reports it then.
  it('a file that is created and not reported is found when another component has it', async () => {
    const { code, names, path } = await start({
      'a.ts': component("template: '', styleUrl: './b.css'"),
      'c.ts': component("template: '<b></b>', styleUrl: './b.css'"),
    })
    await expect(code('/a.ts')).rejects.toThrow('b.css')
    // The watcher has time to find it, and does not.
    await new Promise((resolve) => setTimeout(resolve, 300))
    writeFileSync(path('b.css'), '.b { top: 2px }')
    expect(await code('/c.ts')).toContain('top: 2px')
    await vi.waitFor(() => expect(names()).toContain('full-reload'), 10_000)
    expect(await code('/a.ts')).toContain('top: 2px')
  })

  it('a partial that is missing for a moment and reported as edited is found', async () => {
    const using = (styles: string) => component(`template: '', styleUrls: [${styles}]`)
    const { code, create, edit, names, path, hold } = await startSlow(using("'./a.scss'"))
    expect(await code('/a.ts')).toContain('left: 1px')
    unlinkSync(path('_partial.scss'))
    await create('other.txt', '')
    await edit('a.scss', '@use "./partial"; .b { left: partial.$left }')
    writeFileSync(path('b.css'), '')
    await edit('a.ts', using("'./a.scss', './b.css'"))
    const { isStarted, end } = hold()
    const failed = expect(code('/a.ts')).rejects.toThrow('./partial')
    await isStarted
    await edit('_partial.scss', '$left: 2px;')
    end()
    await failed
    await vi.waitFor(() => expect(names()).toContain('full-reload'), 10_000)
    expect(await code('/a.ts')).toContain('left: 2px')
  })

  it.each([
    [
      'a stylesheet',
      'a.scss',
      (top: number) => `@use "./partial"; .a { top: ${top}px; left: partial.$left }`,
    ],
    ['an inline style', '_other.scss', (top: number) => `$top: ${top}px;`],
  ])(
    'a partial that is missing while %s is updated and reported as edited is found',
    async (_, file, content) => {
      const { code, create, edit, path, update } = await start(
        {
          'a.ts': component(
            "template: '', styleUrl: './a.scss', styles: '@use \"./partial\"; @use \"./other\"; .b { top: other.$top; left: partial.$left }'",
          ),
          'a.scss': content(1),
          '_other.scss': '$top: 1px;',
          '_partial.scss': '$left: 1px;',
        },
        { inlineStylesExtension: 'scss' },
      )
      await code('/a.ts')
      unlinkSync(path('_partial.scss'))
      await create('other.txt', '')
      expect(await edit(file, content(2))).toEqual([UPDATE])
      expect(await edit('_partial.scss', '$left: 2px;')).toEqual([UPDATE])
      expect(await update('a.ts@A')).toContain('left: 2px')
    },
  )

  // There, a style is a module of its own. Vite does not know yet what that is made of.
  it('a file that is saved reloads a page that has a new style in JIT mode', async () => {
    let started = () => {}
    let end = () => {}
    const wait = new Promise<void>((resolve) => (end = resolve))
    const isStarted = new Promise<void>((resolve) => (started = resolve))
    const { edit, jitResource, names } = await start(
      {
        'a.ts': component("template: '', styleUrl: './a.scss'"),
        'a.scss': '@use "./partial"; .a { top: wait(0); left: partial.$left }',
        '_partial.scss': '$left: 1px;',
      },
      { jit: true },
      {
        css: {
          preprocessorOptions: {
            scss: {
              functions: {
                'wait($value)': async ([value]) => {
                  started()
                  await wait
                  return value!
                },
              },
            },
          },
        },
      },
    )
    const first = jitResource()
    await isStarted
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual([])
    end()
    expect(await first).toContain('left: 1px')
    await vi.waitFor(() => expect(names()).toEqual(['full-reload']), 10_000)
    expect(await jitResource()).toContain('left: 2px')

    // Vite knows it now. The error is not in the partial.
    for (const [content, result] of [
      ['$right: 1px;', 'Undefined variable'],
      ['$left: 3px;', 'left: 3px'],
    ] as const) {
      expect(await edit('_partial.scss', content)).toEqual(['full-reload'])
      expect(await jitResource().catch(({ message }: Error) => message)).toContain(result)
    }
  })

  // Only the preprocessor knows which file it did not find.
  it('a partial that is deleted, and created and not reported, is found', async () => {
    const using = (styles: string) => component(`template: '', styleUrls: [${styles}]`)
    const { code, edit, names, path, remove, hold } = await startSlow(using("'./a.scss'"))
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    expect(await code('/a.ts')).toContain('left: 1px')
    expect(await remove('_partial.scss')).toEqual([UPDATE])
    writeFileSync(path('b.css'), '')
    await edit('a.ts', using("'./a.scss', './b.css'"))
    const { isStarted, end } = hold()
    const failed = expect(code('/a.ts')).rejects.toThrow('./partial')
    await isStarted
    writeFileSync(path('_partial.scss'), '$left: 2px;')
    end()
    await failed
    await vi.waitFor(() => expect(names()).toContain('full-reload'), 10_000)
    expect(await code('/a.ts')).toContain('left: 2px')
  })

  it('a file that cannot be read is no reason to compile it again', async () => {
    const { code, edit, path, server, update } = await start({ 'a.ts': component("template: ''") })
    await code('/a.ts')
    mkdirSync(path('b.html'))
    const changes = vi.fn()
    server.watcher.on('add', changes)
    await edit('a.ts', component("templateUrl: './b.html'"))
    expect(await update('a.ts@A')).toBe('')
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(changes).not.toHaveBeenCalled()
  })
})

// The module of a component accepts each update, and Vite ends there.
describe('a file that a component imports', () => {
  it.each([
    ['data.json', './data.json', '{ "a": "text-1" }'],
    ['util.js', './util.js', "export const a = 'text-1';"],
    ['util.mjs', './util.mjs', "export const a = 'text-1';"],
    ['note.txt', './note.txt?raw', 'text-1'],
    ['part.html', './part.html?raw', '<p>text-1</p>'],
    ['theme.css', './theme.css?inline', '.text-1 { top: 0 }'],
    ['picture.svg', './picture.svg?raw', '<svg id="text-1"/>'],
  ])('reloads the page when it changes: %s', async (file, url, content) => {
    const { code, edit, remove, create } = await start({
      'main.ts': "import './a';",
      'a.ts': component("templateUrl: './a.html'", "import { value } from './value';\nvalue();"),
      'a.html': 'template-1',
      // Not only an import of the component's own file.
      'value.ts': `import * as all from '${url}';\nexport const value = () => all;`,
      [file]: content,
    })
    const path = url.slice(1)
    const load = async () => {
      for (const module of ['/main.ts', '/a.ts', '/value.ts']) await code(module)
      return code(path)
    }
    expect(await load()).toContain('text-1')
    // Vite reloads for an `.html` file as well.
    const reloaded = (messages: string[]) =>
      expect(new Set(messages), file).toEqual(new Set(['full-reload']))

    reloaded(await edit(file, content.replace('text-1', 'text-2')))
    expect(await load()).toContain('text-2')
    // As a library build does that empties its directory first.
    expect(await remove(file)).toContain('full-reload')
    expect(await create(file, content.replace('text-1', 'text-3'))).toContain('full-reload')
    expect(await load()).toContain('text-3')

    // The template keeps its own update.
    expect(await edit('a.html', 'template-2')).not.toContain('full-reload')
  })

  it.each(['a.ts', 'value.ts'])(
    'reloads the page when one that `import.meta.glob` finds is created or deleted: in %s',
    async (file) => {
      const glob = "export const all = import.meta.glob('./data/*.json');"
      const { code, create, remove } = await start({
        'main.ts': "import './a';",
        'a.ts': component("template: ''", "export * from './value';"),
        'value.ts': '',
        'data/a.json': '1',
        [file]: file === 'a.ts' ? component("template: ''", glob) : glob,
      })
      const load = async () => {
        for (const module of ['/main.ts', '/a.ts', '/value.ts']) await code(module)
        return code(`/${file}`)
      }
      expect(await load()).toContain('./data/a.json')

      expect(await create('data/b.json', '2')).toContain('full-reload')
      expect(await load()).toContain('./data/b.json')
      expect(await remove('data/b.json')).toContain('full-reload')
      expect(await load()).not.toContain('./data/b.json')
      expect(await create('other/b.json', '2')).toEqual([])
    },
  )

  it('reloads the page for a component whose text another one shows', async () => {
    const { code, edit } = await start({
      'main.ts': "import './a'; import './source';",
      'a.ts': component("template: 'text-1'"),
      'source.ts': component("template: ''", "import text from './a.ts?raw';\nconsole.log(text);"),
    })
    const modules = ['/main.ts', '/a.ts', '/source.ts', '/a.ts?raw']
    for (const module of modules) await code(module)
    expect(await edit('a.ts', component("template: 'text-2'"))).toContain('full-reload')
    expect(await code('/a.ts?raw')).toContain('text-2')
  })

  it('is left to Vite if another module takes the update', async () => {
    const { code, edit } = await start({
      'main.ts': "import './a'; import './chart';",
      'a.ts': component("template: ''", "import './chart';\nimport './global.css';"),
      'chart.ts': `import data from './data.json';
export let chart = data;
import.meta.hot?.accept('./data.json', (update) => (chart = update!.default));`,
      'data.json': '{ "a": "text-1" }',
      'global.css': '.g { top: 0 }',
    })
    for (const module of ['/main.ts', '/a.ts', '/chart.ts', '/data.json', '/global.css']) {
      await code(module)
    }
    expect(await edit('data.json', '{ "a": "text-2" }')).toEqual(['update'])
    expect(await edit('global.css', '.g { top: 1px }')).toEqual(['update'])
  })
})

describe('with `liveReload: false`', () => {
  const files = {
    'a.ts': component(
      "templateUrl: './a.html', styleUrl: './a.scss', styles: ['.i { top: 1px }'], host: { id: ID }",
      "import { ID } from './id';",
    ),
    'a.html': 'text-1',
    'a.scss': '@use "./partial"; .a { left: partial.$left }',
    '_partial.scss': '$left: 1px;',
    'id.ts': "export const ID = 'id-1';",
    'data.json': '{ "data": 1 }',
    'global.css': '.g { top: 0 }',
    'main.ts': `import './global.css';
import { data } from './data.json';
import { A } from './a';
((globalThis as any).devServerEvents ??= []).push(String((A as any).ɵcmp.template) + data);
`,
  }

  it('leaves the page alone, which gets the new code when it is loaded', async () => {
    const { code, edit, create, remove, runner } = await start(files, { liveReload: false })
    const loads: string[] = ((globalThis as any).devServerEvents = [])
    await runner.import('/main.ts')
    for (const url of ['/main.ts', '/a.ts', '/id.ts', '/data.json', '/global.css']) await code(url)

    const edits: [file: string, content: string, text: string][] = [
      ['a.html', 'text-2', 'text-2'],
      ['a.scss', '@use "./partial"; .b { left: partial.$left }', '.b[_ngcontent-%COMP%]'],
      ['_partial.scss', '$left: 2px;', 'left: 2px'],
      ['id.ts', "export const ID = 'id-2';", 'id-2'],
      ['a.ts', files['a.ts'].replace('1px', '3px'), 'top: 3px'],
    ]
    for (const [file, content, text] of edits) {
      loads.length = 0
      // The template accepts the update, and the page does not have it.
      expect(await edit(file, content), file).toEqual(file === 'a.html' ? ['update'] : [])
      expect(await code('/a.ts'), file).toContain(text)
      // A server is no page.
      await vi.waitFor(() => expect(loads, file).toHaveLength(1), 10_000)
    }
    expect(await edit('data.json', '{ "data": 2 }')).toEqual([])
    expect(await edit('main.ts', files['main.ts'])).toEqual([])
    expect(await remove('id.ts')).toEqual([])
    expect(await create('id.ts', "export const ID = 'id-3';")).toEqual([])
    expect(await code('/a.ts')).toContain('id-3')
    expect(await remove('a.html')).toEqual(['update'])
    // Vite's own update of a stylesheet of the page.
    expect(await edit('global.css', '.g { top: 1px }')).toEqual(['update'])
  })
})

// What the compiler knows of other files is kept from one compile to the next.
describe('an edit of a file that a component has a value of', () => {
  it('is in the component, and that of a file next to it', async () => {
    const reads = (name: string) =>
      component(
        'template: TEXT, host: { id: Ids.A, title: ' + name + ' }',
        `import { TEXT } from './text.js';
import { Ids } from './ids.js';
import { ${name} } from './typings';`,
      )
    const files = {
      'a.ts': reads('ONE'),
      'b.ts': reads('TWO'),
      'text.ts': "export { TEXT } from './barrel.js';",
      'barrel.ts': "export const TEXT = 'text-1';",
      'ids.ts': "export enum Ids { A = 'id-1' }",
      'typings.d.ts': "export declare const ONE: 'one-1';\nexport declare const TWO: 'two-1';",
      'typings.js': "export const ONE = 'one';\nexport const TWO = 'two';",
    }
    const { code, edit } = await start(files)
    const expectCode = async (...texts: string[]) => {
      for (const [file, title] of [
        ['/a.ts', 0],
        ['/b.ts', 1],
      ] as const) {
        const text = await code(file)
        for (const expected of [...texts.slice(0, 2), texts[2 + title]!]) {
          expect(text, file).toContain(expected)
        }
      }
    }
    await expectCode('text-1', 'id-1', 'one-1', 'two-1')
    const edits: [file: keyof typeof files, from: string, to: string][] = [
      ['barrel.ts', 'text-1', 'text-2'],
      ['ids.ts', 'id-1', 'id-2'],
      ['typings.d.ts', 'one-1', 'one-2'],
      ['typings.d.ts', 'two-1', 'two-2'],
      ['barrel.ts', 'text-2', 'text-3'],
    ]
    const now = ['text-1', 'id-1', 'one-1', 'two-1']
    const texts: Record<string, string> = { ...files }
    for (const [file, from, to] of edits) {
      texts[file] = texts[file]!.replace(from, to)
      now[now.indexOf(from)] = to
      expect(await edit(file, texts[file]!), file).toContain('full-reload')
      await expectCode(...now)
    }
  })
})

// `ɵɵreplaceMetadata` creates the views of the component again, whether it changed or not, and what
// is in them loses its state.
describe('an edit of some of the components of a file', () => {
  const A = "template: 'a-1', styles: ['.a { top: 1px }']"
  const B = "templateUrl: './b.html', styleUrl: './b.scss'"
  const C = "templateUrl: './b.html', styleUrl: './c.scss'"
  const source = (a = A, b = B, c = C) => `import { Component } from '@angular/core';
@Component({ selector: 'a-c', ${a} })
export class A {}
@Component({ selector: 'b-c', ${b} })
export class B {}
@Component({ selector: 'c-c', ${c} })
export class C {}
`
  const files = {
    'a.ts': source(),
    'b.html': 'b-1',
    'b.scss': '@use "./partial"; .b { left: partial.$left }',
    'c.scss': '@use "./partial"; .c { left: 1px }',
    '_partial.scss': '$left: 1px;',
    'd.ts': component("templateUrl: './b.html'"),
    'other.html': 'other-1',
    'other.scss': '@use "./partial"; .other { left: partial.$left }',
  }

  /**
   * Edits files, and returns the components that the page is told to update. Without Vite's own
   * update of a template, which no page imports.
   */
  async function open(
    options: PluginOptions = { inlineStylesExtension: 'scss' },
    of: Record<string, string> = files,
  ) {
    const started = await start(of, options)
    await started.code('/a.ts')
    const told = (names: string[]) => {
      const messages = started.messages()
      return names
        .map((name, index) => {
          const message = messages[index]!
          if (message.type !== 'custom') return name
          return decodeURIComponent(message.data.id).replace(/^(?:.*\/)?(?:a\.ts@)?/, '')
        })
        .filter((name) => name !== 'update')
    }
    return {
      ...started,
      edit: async (file: string, content: string) => told(await started.edit(file, content)),
      create: async (file: string, content: string) => told(await started.create(file, content)),
      update: (className: string) => started.update(`a.ts@${className}`),
    }
  }

  it('updates only those', async () => {
    const { edit, update } = await open()
    const edits: [file: string, content: string, changed: string[]][] = [
      ['a.ts', source(A.replace('a-1', 'a-2')), ['A']],
      ['a.ts', source(A.replace('a-1', 'a-2').replace('1px', '2px')), ['A']],
      ['a.ts', source(), ['A']],
      // Of all of them, a comment and the order
      ['a.ts', source(`${A} /* ${'c'} */,`, B.split(', ').reverse().join(', ')), []],
      ['b.html', 'b-2', ['B', 'C']],
      ['b.scss', '.b { left: 2px }', ['B']],
      ['c.scss', '.c { left: 2px }', ['C']],
    ]
    for (const [file, content, changed] of edits) {
      expect(await edit(file, content), content).toEqual(changed)
      for (const className of changed) expect(await update(className)).not.toBe('')
      expect(await edit(file, content), 'saved again').toEqual([])
    }
  })

  it('updates only those with minified styles', async () => {
    const css = '.b { top: 1px; background: url(./b.svg) }'
    const { code, edit, update } = await open(
      { minifyComponentStyles: true },
      { ...files, 'b.scss': css, 'b.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>' },
    )
    expect(await code('/a.ts')).toContain('top:1px')
    expect(await edit('b.scss', css)).toEqual([])
    expect(await edit('b.scss', css.replace('1px', '2px'))).toEqual(['B'])
    const updated = await update('B')
    expect(updated).toContain('top:2px')
    expect(updated).toContain('/b.svg')
    expect(await edit('b.scss', css.replace('1px', '2px'))).toEqual([])
  })

  it('loads the page again with the declarations of a library', async () => {
    const { code, edit } = await open({ compilationMode: 'partial', minifyComponentStyles: true })
    expect(await code('/a.ts')).toContain('left:1px')
    expect(await edit('b.scss', '.b { left: 2px }')).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('left:2px')
    expect(await edit('b.html', 'b-2')).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('b-2')
    expect(await edit('a.ts', source(A.replace('a-1', 'a-2')))).toEqual(['full-reload'])
    expect(await code('/a.ts')).toContain('a-2')
  })

  it('updates no component that a partial changes nothing of', async () => {
    const { edit, update } = await open()
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['B'])
    expect(await update('B')).toContain('left: 2px')
    expect(await edit('_partial.scss', '$left: 2px; $other: 1px')).toEqual([])
    expect(await edit('_partial.scss', '$left: 1px;')).toEqual(['B'])
  })

  it('updates those with inline styles that a partial changes something of', async () => {
    const { code, edit, update } = await open()
    const inline = source(A.replace("['", '[\'@use "./partial"; ').replace('1px', 'partial.$left'))
    expect(await edit('a.ts', inline)).toEqual(['A'])
    expect(await update('A')).toContain('top: 1px')
    expect(await edit('_partial.scss', '$left: 1px;')).toEqual([])
    expect(await edit('_partial.scss', '$left: 1px; // edited')).toEqual([])
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['A', 'B'])
    for (const [name, text] of [
      ['A', 'top: 2px'],
      ['B', 'left: 2px'],
    ]) {
      expect(await update(name!)).toContain(text)
    }

    // The styles of the file are not known to be of one of its components.
    await code('/a.ts')
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual([])
    expect(await edit('_partial.scss', '$left: 1px;')).toEqual(['A', 'B', 'C'])
    for (const name of ['A', 'B', 'C']) expect(await update(name)).toContain('1px')
    expect(await edit('_partial.scss', '$left: 1px;')).toEqual([])
  })

  it('compiles the styles that use a partial at the same time', async () => {
    let compiling = 0
    let most = 0
    let isEdited = false
    let allStarted = () => {}
    const plugin = {
      postcssPlugin: 'wait',
      async Once() {
        most = Math.max(most, ++compiling)
        if (most === 4) allStarted()
        // One after another, no other one starts.
        if (isEdited) await Promise.race([started, new Promise((end) => setTimeout(end, 10_000))])
        compiling--
      },
    }
    const started = new Promise<void>((resolve) => (allStarted = resolve))
    const style = (name: string) => `@use "./partial"; ${name} { left: partial.$left }`
    const component = (name: string, styles: string) => `
      import { Component } from '@angular/core'
      @Component({ template: '', ${styles} })
      export class ${name} {}
    `
    const { code, edit } = await start(
      {
        'a.ts': component('A', `styles: '${style('a')}'`),
        'b.ts': component('B', `styles: '${style('b')}'`),
        'c.ts': component('C', "styleUrl: './c.scss'"),
        'd.ts': component('D', "styleUrl: './d.scss'"),
        'c.scss': style('c'),
        'd.scss': style('d'),
        '_partial.scss': '$left: 1px;',
      },
      { inlineStylesExtension: 'scss' },
      { css: { postcss: { plugins: [plugin] } } },
    )
    for (const name of ['a', 'b', 'c', 'd']) await code(`/${name}.ts`)
    expect(most).toBe(1)

    isEdited = true
    await edit('_partial.scss', '$left: 2px;')
    expect(most).toBe(4)
  })

  it('knows what an inline style is built from after an edit that changes nothing', async () => {
    const styles =
      'styles: \'@use "./partial"; a { left: partial.$left; background: url(./b.svg) }\''
    const { create, edit, update } = await open(undefined, {
      ...files,
      'b.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
      'a.ts': source(`template: '', ${styles}`, "template: ''", "template: ''"),
    })
    expect(await create('_nested.scss', '$left: 1px;')).toEqual([])
    expect(await edit('_partial.scss', '@forward "./nested";')).toEqual([])
    expect(await edit('_nested.scss', '$left: 2px;')).toEqual(['A', 'B', 'C'])
    expect(await update('A')).toContain('left: 2px')

    // An error is shown, and gone when it is fixed.
    expect(await edit('_nested.scss', '$right: 2px;')).toEqual(['A', 'B', 'C'])
    expect(await update('A')).toBe('')
    expect(await edit('_nested.scss', '$left: 2px;')).toContain('A')
    expect(await update('A')).toContain('left: 2px')
    expect(await edit('_nested.scss', '$left: 2px;')).not.toContain('A')
  })

  it('updates what still waits for an update, or failed to', async () => {
    const saved = (a: string, b: string) => source(a, `template: '${b}'`)
    const { edit, update } = await open(undefined, { ...files, 'a.ts': saved(A, 'b-1') })
    const a = A.replace('a-1', 'a-2')
    expect(await edit('a.ts', saved(a, 'b-1'))).toEqual(['A'])
    expect(await edit('a.ts', saved(a, 'b-2'))).toEqual(['A', 'B'])
    expect(await update('B')).toContain('b-2')
    // The page has not asked for A yet, and has what is saved now.
    expect(await edit('a.ts', saved(A, 'b-2'))).toEqual(['A'])
    expect(await update('A')).toContain('a-1')
    expect(await edit('a.ts', saved(A, 'b-2'))).toEqual([])

    expect(await edit('a.ts', saved(A.replace('a-1', '<b></p>'), 'b-2'))).toEqual(['A'])
    expect(await update('A')).toBe('')
    expect(await edit('a.ts', saved(A, 'b-2'))).toEqual(['A'])
    expect(await update('A')).toContain('a-1')
    expect(await edit('a.ts', saved(A, 'b-2'))).toEqual([])
  })

  it('updates what one of two pages has from before it', async () => {
    const { code, edit, update } = await open()
    const [before, after] = [source(), source(A.replace('a-1', 'a-2'))]
    expect(await edit('a.ts', after)).toEqual(['A'])
    expect(await code('/a.ts')).toContain('a-2')
    expect(await edit('a.ts', after)).toEqual(['A'])
    expect(await update('A')).toContain('a-2')
    expect(await edit('a.ts', after)).toEqual([])
    expect(await edit('a.ts', before)).toEqual(['A'])
  })

  it('updates none that a page loaded after its update was sent', async () => {
    const { code, edit, update } = await open()
    const edited = A.replace('a-1', 'a-2')
    expect(await edit('a.ts', source(edited))).toEqual(['A'])
    expect(await code('/a.ts')).toContain('a-2')
    // The page that was open before that.
    expect(await update('A')).toContain('a-2')
    expect(await update('A')).toBe('')
    expect(await edit('a.ts', source(edited, "template: 'b-2'"))).toEqual(['B'])
  })

  it.each([
    ['a stylesheet is added', source(`${A}, styleUrl: './other.scss'`), ['A'], '.other', 'a-1'],
    ['the styles are removed', source("template: 'a-1'"), ['A'], 'a-1', undefined],
    ['the styles are added', source(A, `${B}, styles: '.n {top: 0}'`), ['B'], '.n', 'b-1'],
    ['the template is replaced by a file', source("templateUrl: './other.html'"), ['A'], 'other-1'],
    ['a file is replaced by the template', source(A, "template: 'b-2'"), ['B'], 'b-2'],
    ['one file is replaced by another', source(A, B, C.replace('b.html', 'other.html')), ['C']],
  ])('updates it when %s', async (_, edited, changed, ...texts) => {
    const { edit, update } = await open()
    expect(await edit('a.ts', edited)).toEqual(changed)
    const updated = await update(changed[0]!)
    expect(updated).not.toBe('')
    for (const text of texts) if (text) expect(updated).toContain(text)
    if (texts.includes(undefined)) expect(updated).not.toContain('styles:')
    // What is not edited is as it was.
    expect(await edit('a.ts', edited)).toEqual([])
    expect(await edit('a.ts', source())).toEqual(changed)
    expect(await update(changed[0]!)).not.toBe('')
  })

  it('knows the files of a component after it', async () => {
    const { code, edit, update } = await open({})
    // A gets files that no component had, B has none any more, and C has another template.
    const edited = source(
      "templateUrl: './other.html', styleUrl: './other.scss'",
      "template: 'b-2'",
      C.replace('b.html', 'other.html'),
    )
    expect(await edit('a.ts', edited)).toEqual(['A', 'B', 'C'])
    for (const className of ['A', 'B', 'C']) expect(await update(className)).not.toBe('')

    expect(await edit('other.html', 'other-2')).toEqual(['A', 'C'])
    expect(await update('A')).toContain('other-2')
    expect(await update('C')).toContain('other-2')
    expect(await edit('other.html', 'other-2')).toEqual([])
    expect(await edit('_partial.scss', '$left: 2px;')).toEqual(['A'])
    expect(await update('A')).toContain('left: 2px')
    expect(await edit('other.scss', '.other { left: 3px }')).toEqual(['A'])
    expect(await update('A')).toContain('left: 3px')

    // Nothing has these any more, and they are no reason to load the page again.
    expect(await edit('b.html', 'b-2')).toEqual([])
    expect(await edit('b.scss', '.b { left: 3px }')).toEqual([])
    expect(await code('/a.ts')).toContain('other-2')
  })

  it('leaves the file to the other components that have it', async () => {
    const { code, edit, update } = await open()
    await code('/d.ts')
    const inline = "template: 'inline'"
    expect(await edit('a.ts', source(A, inline))).toEqual(['B'])
    expect(await update('B')).toContain('inline')
    expect(await edit('b.html', 'b-2')).toEqual(['C', 'd.ts@A'])
    expect(await edit('a.ts', source(A, inline, inline))).toEqual(['C'])
    expect(await update('C')).toContain('inline')
    expect(await edit('b.html', 'b-3')).toEqual(['d.ts@A'])
  })

  it('updates it when a file it was given is created', async () => {
    const { create, edit, messages, update } = await open()
    for (const [url, created, text] of [
      ["templateUrl: './new.html'", 'new.html', 'new-1'],
      ["template: '', styleUrl: './new.css'", 'new.css', '.new-1 { top: 0 }'],
    ] as const) {
      expect(await edit('a.ts', source(url))).toEqual(['A'])
      expect(await update('A')).toBe('')
      expect(messages().at(-1)).toMatchObject({ type: 'error' })
      const told = await create(created, text)
      expect(told).toContain('A')
      expect(told).not.toContain('full-reload')
      expect(await update('A')).toContain('new-1')
    }
  })

  it('updates it when it reads other declarations', async () => {
    const { code, edit, update } = await open()
    const constant = (a: string) => source(a).replace('@Comp', "const T = 'a-2', U = 'a-3';\n@Comp")
    expect(await edit('a.ts', constant(A))).toEqual(['full-reload'])
    await code('/a.ts')
    for (const [value, text] of [
      ['T', 'a-2'],
      ["T + '!'", 'a-2!'],
      ['U', 'a-3'],
    ]) {
      expect(await edit('a.ts', constant(`template: ${value}`))).toEqual(['A'])
      expect(await update('A')).toContain(text)
    }
  })
})
