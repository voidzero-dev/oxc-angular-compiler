import { execFileSync } from 'node:child_process'
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { runInNewContext } from 'node:vm'

import { createBuilder, type InlineConfig, normalizePath } from 'vite'
import { afterAll, describe, it, expect, onTestFinished } from 'vitest'
/**
 * Tests for SSR manifest generation.
 *
 * These tests verify that the Vite plugin correctly generates the Angular SSR
 * manifests required by AngularNodeAppEngine. Without these manifests, SSR fails with:
 *   "Angular app engine manifest is not set."
 *
 * See: https://github.com/voidzero-dev/oxc-angular-compiler/issues/60
 */

// Import the SSR manifest plugin directly
import {
  ssrManifestPlugin,
  generateAppManifestCode,
  generateAppEngineManifestCode,
  ngcmOffset,
  type SsrManifestPluginOptions,
} from '../vite-plugin/angular-ssr-manifest-plugin.js'
import {
  ASSETS_KEEP_MEDIA,
  cssForLinkMedia,
  findNonce,
  PLANS_KEEP_MEDIA,
  rebaseCssUrls,
  stylesheetLinks,
} from '../vite-plugin/critical-css.js'

const manifestQuery = '?oxc-angular-ssr-manifest'

/** A fake `@angular/ssr` that records its manifests and calls as `name`. */
const fakeSsr = (name: string) => `
  export const state = {}
  const record = (event) => (globalThis.events ??= []).push(event)
  record('${name}')
  export function ɵsetAngularAppManifest(manifest) { state.app = manifest; record('app manifest') }
  export function ɵsetAngularAppEngineManifest(manifest) { state.engine = manifest; record('engine manifest') }
  export function ɵgetOrCreateAngularServerApp() {}
  export function ɵdestroyAngularServerApp() {}
  export function ɵextractRoutesAndCreateRouteTree() {}
`

/** `files` for a fake `@angular/ssr` package in `dir` (`node_modules` by default). */
const fakeSsrPackage = (name: string, dir = 'node_modules') => ({
  [`${dir}/@angular/ssr/package.json`]:
    '{ "name": "@angular/ssr", "type": "module", "exports": "./index.mjs" }',
  [`${dir}/@angular/ssr/index.mjs`]: fakeSsr(name),
})

/**
 * Writes `node_modules/@angular/ssr/package.json` in `root` with `dependencies`.
 * `compiler` is the code of a `beasties/compiler` next to it, or the dir of a
 * real beasties package to link there. Without beasties in the `dependencies`,
 * it has a copy, as before 22.2.
 */
function writeSsrPackage(
  root: string,
  dependencies: Record<string, string>,
  compiler?: string | { link: string },
) {
  const ssr = join(root, 'node_modules/@angular/ssr')
  mkdirSync(ssr, { recursive: true })
  writeFileSync(
    join(ssr, 'package.json'),
    JSON.stringify({
      name: '@angular/ssr',
      type: 'module',
      dependencies,
      exports: { './package.json': { default: './package.json' }, '.': './index.mjs' },
    }),
  )
  if (!dependencies.beasties) {
    mkdirSync(join(ssr, 'third_party/beasties'), { recursive: true })
    writeFileSync(join(ssr, 'third_party/beasties/index.js'), FAKE_BEASTIES)
  }
  if (compiler === undefined) return
  const beasties = join(ssr, 'node_modules/beasties')
  mkdirSync(dirname(beasties), { recursive: true })
  if (typeof compiler !== 'string') {
    symlinkSync(compiler.link, beasties, 'junction')
    return
  }
  mkdirSync(beasties)
  writeFileSync(
    join(beasties, 'package.json'),
    '{ "name": "beasties", "type": "module", "exports": { ".": "./index.mjs", "./compiler": "./compiler.mjs" } }',
  )
  writeFileSync(join(beasties, 'index.mjs'), FAKE_BEASTIES)
  writeFileSync(join(beasties, 'compiler.mjs'), compiler)
}

/** A beasties that finds all CSS critical, except `.unused{}`. */
const FAKE_BEASTIES = `
  export default class {
    async process(html) { return html.replaceAll('.unused{}', '') }
  }
`

/** A beasties compiler whose plan of a sheet is `['plan', href, css]`. */
const FAKE_COMPILER = `
  export const compileSheet = (css, { href }) => ({ css, href })
  export const encodePlan = (sheet) => ['plan', sheet.href, sheet.css]
`

/**
 * The real beasties package that the playground's @angular/build depends on,
 * the same version as @angular/ssr 22.3's, if installed.
 */
const REAL_BEASTIES = (() => {
  try {
    const playground = fileURLToPath(new URL('../../playground/package.json', import.meta.url))
    const build = createRequire(playground).resolve('@angular/build/package.json')
    return dirname(dirname(createRequire(build).resolve('beasties/compiler')))
  } catch {
    return undefined
  }
})()

/** Runs manifest code with a stub `@angular/ssr` and returns its app manifest. */
function readApp(code: string, globals: Record<string, unknown> = {}): any {
  let app: any
  runInNewContext(code.replace(/import[^;]*? from '@angular\/ssr';/g, ''), {
    ...globals,
    __oxc_setAppManifest: (manifest: unknown) => (app = manifest),
    __oxc_setEngineManifest: () => {},
  })
  return app
}

/**
 * Runs manifest code with a stub `@angular/ssr` and reads the two page assets
 * of its app manifest, like AngularServerApp does.
 */
async function readPages(code: string) {
  const app = readApp(code)
  const read = async (name: string) => {
    const asset = app.assets[name]
    return { size: asset.size, hash: asset.hash, text: await asset.text() }
  }
  return {
    names: Object.keys(app.assets),
    csr: await read('index.csr.html'),
    server: await read('index.server.html'),
  }
}

/**
 * Builds the SSR entry `input` of a temp project made of `files`, runs the
 * output with Node, and returns the JSON it prints.
 */
async function buildAndRun(
  files: Record<string, string>,
  options: { input: string; ssrEntry: string; config?: (root: string) => InlineConfig },
): Promise<unknown> {
  const root = mkdtempSync(join(tmpdir(), 'oxc-angular-ssr-order-'))
  onTestFinished(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }))
  for (const [file, code] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), code)
  }
  const config = options.config?.(root) ?? {}
  const builder = await createBuilder({
    configFile: false,
    root,
    logLevel: 'silent',
    plugins: [ssrManifestPlugin({ ssrEntry: options.ssrEntry })],
    ...config,
    environments: {
      ssr: {
        ...config.environments?.ssr,
        build: {
          ...config.environments?.ssr?.build,
          rolldownOptions: {
            ...config.environments?.ssr?.build?.rolldownOptions,
            input: join(root, options.input),
            output: { entryFileNames: 'server.mjs' },
          },
        },
      },
    },
  })
  await builder.build(builder.environments.ssr)
  const output = execFileSync(process.execPath, [join(root, 'dist/server.mjs')], {
    encoding: 'utf8',
  })
  return JSON.parse(output)
}

describe('SSR Manifest Generation (Issue #60)', () => {
  describe('generateAppManifestCode', () => {
    it('should generate valid app manifest code with bootstrap import', () => {
      const code = generateAppManifestCode({
        ssrEntryImport: './src/main.server',
        baseHref: '/',
        indexHtmlContent: '<html><body><app-root></app-root></body></html>',
      })

      expect(code).toContain('ɵsetAngularAppManifest')
      expect(code).toContain('./src/main.server')
      expect(code).toContain('bootstrap')
      expect(code).toContain('inlineCriticalCss')
      expect(code).toContain("'index.csr.html': __oxc_indexCsrHtml,")
      expect(code).toContain("'index.server.html': __oxc_indexHtml,")
      // One copy of the page, for both assets.
      expect(code.split('<html><body><app-root></app-root></body></html>')).toHaveLength(2)
    })

    it('adds ngcm to the <body> of index.csr.html only, like the Angular CLI', async () => {
      // @angular/build src/utils/index-file/ngcm-attribute.ts: `ngcm=""` after
      // the attributes of the body start tag, unless it has one already.
      const cases: [string, string][] = [
        [
          '<html><body><app-root></app-root></body></html>',
          '<html><body ngcm=""><app-root></app-root></body></html>',
        ],
        [
          '<html><body class="a>b" data-x=1 hidden><app-root></app-root></body></html>',
          '<html><body class="a>b" data-x=1 hidden ngcm=""><app-root></app-root></body></html>',
        ],
        [
          "<HTML><BODY CLASS='x' >ü`${x}`\\</BODY></HTML>",
          '<HTML><BODY CLASS=\'x\' ngcm="" >ü`${x}`\\</BODY></HTML>',
        ],
        ['<html><body/></html>', '<html><body ngcm=""/></html>'],
        // Only a real body tag, the first one.
        ['<bodyx></bodyx><body\n>a<body>', '<bodyx></bodyx><body ngcm=""\n>a<body>'],
        // `ngcm` as a value is not the attribute.
        ['<body class="ngcm" title=ngcm>', '<body class="ngcm" title=ngcm ngcm="">'],
        // CRLF reads as LF in the embedded page.
        ['<html>\r\n<body\r\nclass=a>\r</html>', '<html>\n<body\nclass=a ngcm="">\n</html>'],
        // Not a `<body` in a comment or in the text of a script, style or title.
        [
          '<head><script>window.t = "<body>";</script><title><body></title></head><body>',
          '<head><script>window.t = "<body>";</script><title><body></title></head><body ngcm="">',
        ],
        [
          '<!-- <body> --><STYLE>/* <body x> */</style ><SCRIPT type=module>`<body>`</SCRIPT><body>',
          '<!-- <body> --><STYLE>/* <body x> */</style ><SCRIPT type=module>`<body>`</SCRIPT><body ngcm="">',
        ],
        // `<scripts>` is no script element.
        ['<scripts><body></scripts>', '<scripts><body ngcm=""></scripts>'],
        // Not a `<body` in an attribute value of an earlier tag.
        [
          '<link rel="stylesheet" href="/t.css" onload="window.b = \'<body>\'"><body class=a>',
          '<link rel="stylesheet" href="/t.css" onload="window.b = \'<body>\'"><body class=a ngcm="">',
        ],
        [
          "<meta content='<body x>'><a title=<body>><body>",
          '<meta content=\'<body x>\'><a title=<body>><body ngcm="">',
        ],
        // Short comments, a doctype and a processing instruction.
        [
          '<!DOCTYPE html><!--><!---><?x <body>?><body>',
          '<!DOCTYPE html><!--><!---><?x <body>?><body ngcm="">',
        ],
        // `<!--<script>` in a script: its `</script>` is text, not the end tag.
        [
          '<script>window.t = "<!--<script></script><body>-->";</script><body>',
          '<script>window.t = "<!--<script></script><body>-->";</script><body ngcm="">',
        ],
        [
          '<script><!--<script>--></script><body>',
          '<script><!--<script>--></script><body ngcm="">',
        ],
        // Text ends at the end tag of its element only, here with a `/`.
        ['<title></titlex><body></title><body>', '<title></titlex><body></title><body ngcm="">'],
        ['<textarea></TEXTAREA/><body>', '<textarea></TEXTAREA/><body ngcm="">'],
        // CDATA is a section in SVG or MathML, a comment up to `>` elsewhere.
        [
          '<svg><![CDATA[a>b<body>]]></svg><body>',
          '<svg><![CDATA[a>b<body>]]></svg><body ngcm="">',
        ],
        ['<p><![CDATA[a>b<body>]]><body>', '<p><![CDATA[a>b<body ngcm="">]]><body>'],
        // A style is text in HTML, also in an integration point, not in SVG.
        ['<svg><style><body></style>', '<svg><style><body ngcm=""></style>'],
        [
          '<math><annotation-xml encoding="text/html"><style><body></style></annotation-xml></math><body>',
          '<math><annotation-xml encoding="text/html"><style><body></style></annotation-xml></math><body ngcm="">',
        ],
        // An attribute after `a=` would be its value, so ngcm goes first.
        ['<body a=>', '<body ngcm="" a=>'],
      ]
      // A body with ngcm already, no body tag, or one cut off at the end.
      const unchanged = [
        '<html><body class="x" NGCM><app-root></app-root></body></html>',
        '<html><body/ngcm></html>',
        '<html><app-root></app-root></html>',
        '<html><bodyx></bodyx></html>',
        '<html><body class="x',
        // Only in an unclosed comment or script, which runs to the end.
        '<!-- <body>',
        '<script>"<body>"',
        '<svg><![CDATA[<body>',
        // Plaintext runs to the end.
        '<plaintext><body>',
        '',
      ]
      for (const [page, csr] of [
        ...cases,
        ...unchanged.map((page): [string, string] => [page, page]),
      ]) {
        const pages = await readPages(
          generateAppManifestCode({
            ssrEntryImport: './main.server',
            baseHref: '/',
            indexHtmlContent: page,
          }),
        )
        const text = page.replace(/\r\n?/g, '\n')
        // Like the Angular CLI, `size` is the UTF-8 byte length of what text() returns.
        expect(pages, page).toEqual({
          names: ['index.csr.html', 'index.server.html'],
          csr: { size: Buffer.byteLength(csr, 'utf-8'), hash: '', text: csr },
          server: { size: Buffer.byteLength(text, 'utf-8'), hash: '', text },
        })
        expect(ngcmOffset(page) < 0, page).toBe(csr === text)
      }
    })

    it('should escape template literal characters in HTML', () => {
      const code = generateAppManifestCode({
        ssrEntryImport: './src/main.server',
        baseHref: '/',
        indexHtmlContent: '<html><body>${unsafe}`backtick`\\backslash</body></html>',
      })

      // Template literal chars should be escaped
      expect(code).toContain('\\${unsafe}')
      expect(code).toContain('\\`backtick\\`')
      expect(code).toContain('\\\\backslash')
      // The dollar sign should be escaped to prevent template literal injection
      expect(code).not.toMatch(/[^\\]\$\{unsafe\}/)
    })

    it('should use custom baseHref', () => {
      const code = generateAppManifestCode({
        ssrEntryImport: './src/main.server',
        baseHref: '/my-app/',
        indexHtmlContent: '<html></html>',
      })

      expect(code).toContain("baseHref: '/my-app/'")
    })

    it('escapes quotes and backslashes in the bootstrap path and the base href', async () => {
      const ssrEntryImport = "./it's/main\\'x.server"
      const imported: string[] = []
      const code = generateAppManifestCode({
        ssrEntryImport,
        baseHref: "/o'app/",
        indexHtmlContent: '',
      }).replace('import(', 'load(')
      const app = readApp(code, {
        load: async (path: string) => {
          imported.push(path)
          return { default: 'bootstrap' }
        },
      })
      expect(app.baseHref).toBe("/o'app/")
      expect(await app.bootstrap()).toBe('bootstrap')
      expect(imported).toEqual([ssrEntryImport])
    })

    it('adds the event dispatch contract to index.server.html, like the Angular CLI', async () => {
      // @angular/build src/utils/index-file/add-event-dispatch-contract.ts emits the
      // script after the <body> start tag, then nonce.ts gives it the page's nonce.
      const contract = 'window.a=`${1}\\`;"</p>"\n'
      const script = (nonce = '') =>
        `<script type="text/javascript" id="ng-event-dispatch-contract"${nonce}>${contract}</script>`
      const cases: [string, string][] = [
        [
          '<html><body><app-root></app-root></body></html>',
          `<html><body>${script()}<app-root></app-root></body></html>`,
        ],
        [
          '<!-- <body> --><html>\r\n<BODY class="a>b" data-x=1\r\nhidden >\r<app-root></app-root>',
          `<!-- <body> --><html>\n<BODY class="a>b" data-x=1\nhidden >${script()}\n<app-root></app-root>`,
        ],
        ['<body ngcm><app-root></app-root>', `<body ngcm>${script()}<app-root></app-root>`],
        ['<body a=>x', `<body a=>${script()}x`],
        ['<body/>x', `<body/>${script()}x`],
        [
          '<body><app-root ngCspNonce="a&quot;&amp;1"></app-root>',
          `<body>${script(' nonce="a&quot;&amp;1"')}<app-root ngCspNonce="a&quot;&amp;1"></app-root>`,
        ],
        [
          '<body><app-root ngCspNonce="{{ nonce }}"></app-root>',
          `<body>${script(' nonce="{{ nonce }}"')}<app-root ngCspNonce="{{ nonce }}"></app-root>`,
        ],
        // No <body> start tag: the CLI adds nothing.
        ['<html><app-root></app-root></html>', '<html><app-root></app-root></html>'],
        ['<html><body class="x', '<html><body class="x'],
        ['', ''],
      ]
      for (const [page, server] of cases) {
        const manifest = { ssrEntryImport: './main.server', baseHref: '/', indexHtmlContent: page }
        const pages = await readPages(
          generateAppManifestCode({ ...manifest, eventDispatchContract: contract }),
        )
        expect(pages.server, page).toEqual({
          size: Buffer.byteLength(server, 'utf-8'),
          hash: '',
          text: server,
        })
        // index.csr.html has no server-rendered page to replay events on.
        expect(pages.csr, page).toEqual((await readPages(generateAppManifestCode(manifest))).csr)
      }
    })
  })

  describe('generateAppEngineManifestCode', () => {
    it('should generate valid app engine manifest code', () => {
      const code = generateAppEngineManifestCode({
        basePath: '/',
      })

      expect(code).toContain('ɵsetAngularAppEngineManifest')
      expect(code).toContain("basePath: '/'")
      expect(code).toContain('supportedLocales')
      expect(code).toContain('entryPoints')
      expect(code).toContain('allowedHosts')
    })

    it('should strip trailing slash from basePath (except root)', () => {
      const code = generateAppEngineManifestCode({
        basePath: '/my-app/',
      })

      expect(code).toContain("basePath: '/my-app'")
    })

    it('escapes quotes and backslashes in the basePath', () => {
      let engine: any
      const code = generateAppEngineManifestCode({ basePath: "/o'a\\pp/" })
      runInNewContext(code.replace(/import[^;]*? from '@angular\/ssr';/g, ''), {
        __oxc_setEngineManifest: (manifest: unknown) => (engine = manifest),
        __oxc_getOrCreateAngularServerApp: undefined,
      })
      expect(engine.basePath).toBe("/o'a\\pp")
    })

    it('should keep root basePath as-is', () => {
      const code = generateAppEngineManifestCode({
        basePath: '/',
      })

      expect(code).toContain("basePath: '/'")
    })

    it('should include ɵgetOrCreateAngularServerApp in entry points', () => {
      const code = generateAppEngineManifestCode({
        basePath: '/',
      })

      expect(code).toContain('ɵgetOrCreateAngularServerApp')
      expect(code).toContain('ɵdestroyAngularServerApp')
      expect(code).toContain('ɵextractRoutesAndCreateRouteTree')
    })
  })

  describe('ssrManifestPlugin', () => {
    it('should create a plugin with correct name', () => {
      const plugin = ssrManifestPlugin({})
      expect(plugin.name).toBe('@oxc-angular/vite-ssr-manifest')
    })

    it('should apply to builds and the dev server, but not to Vitest', () => {
      // `ng serve` renders with src/server.ts too, which needs the manifests.
      const apply = (command: 'build' | 'serve', ...names: string[]) =>
        (ssrManifestPlugin({}).apply as Function)(
          { plugins: names.map((name) => ({ name })) },
          { command, mode: 'test' },
        )
      expect(apply('build')).toBe(true)
      expect(apply('build', 'vitest')).toBe(true)
      expect(apply('serve')).toBe(true)
      expect(apply('serve', 'vitest')).toBe(false)
    })

    it('should inject the manifests only in server environments', () => {
      // One config can build the client and the server environments
      // (`vite build --app`); `vite build --ssr` builds the `ssr` one.
      const plugin = ssrManifestPlugin({})
      ;(plugin.configResolved as Function)({ root: '/app', base: '/' })
      const transform = (consumer: 'client' | 'server') =>
        (plugin.transform as any).handler.call(
          { environment: { config: { consumer } } },
          'const engine = new AngularNodeAppEngine();',
          '/app/src/server.ts',
        )

      expect(transform('client')).toBeUndefined()
      expect(transform('server')?.code).toContain(`import "./server.ts${manifestQuery}";`)
    })

    it('evaluates entry imports, registers both manifests, then constructs the engine', async () => {
      const events = await buildAndRun(
        {
          'compiler.mjs': "(globalThis.events ??= []).push('compiler')",
          'ssr.mjs': fakeSsr('ssr'),
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import './compiler.mjs'
            class AngularNodeAppEngine { constructor() { globalThis.events.push('engine') } }
            new AngularNodeAppEngine()
            export function view() { return <h1 /> }
            console.log(JSON.stringify(globalThis.events))
          `,
        },
        {
          input: 'server.js',
          ssrEntry: 'main.server.ts',
          config: (root) => ({
            resolve: { alias: { '@angular/ssr': join(root, 'ssr.mjs') } },
            environments: {
              ssr: {
                build: {
                  rolldownOptions: {
                    // JSX in a .js entry: appending the import must keep the entry's module type.
                    moduleTypes: { '.js': 'jsx' },
                    transform: { jsx: { runtime: 'classic' } },
                  },
                },
              },
            },
          }),
        },
      )
      expect(events).toEqual(['compiler', 'ssr', 'app manifest', 'engine manifest', 'engine'])
    })

    // The imports of `polyfills.server.mjs`, which each file of the CLI's server
    // loads first (`createServerPolyfillBundleOptions` of @angular/build).
    describe('the polyfills of the server', () => {
      const push = (name: string) => `(globalThis.events ??= []).push('${name}')`
      const zoneJs = {
        'node_modules/zone.js/package.json':
          '{ "name": "zone.js", "exports": { ".": "./zone.mjs", "./node": "./node.mjs", "./package.json": "./package.json" } }',
        'node_modules/zone.js/zone.mjs': push('zone.js'),
        'node_modules/zone.js/node.mjs': push('zone.js/node'),
      }
      const files = {
        ...fakeSsrPackage('ssr'),
        'node_modules/@angular/platform-server/package.json':
          '{ "name": "@angular/platform-server", "type": "module", "exports": { "./init": "./init.mjs" } }',
        'node_modules/@angular/platform-server/init.mjs': push('DOM types'),
        'package.json': '{ "type": "module" }',
        'first.ts': push('first import'),
        'main.server.ts': 'export default () => {}',
        'server.ts': `#!/usr/bin/env node
          import './first'
          class AngularAppEngine {}
          new AngularAppEngine()
          console.log(JSON.stringify(globalThis.events))
        `,
      }
      it.each<
        [string, string[], { files?: object; zoneless?: boolean; platform?: 'neutral' | 'node' }]
      >([
        ['zone.js, when it is installed', ['zone.js/node', 'DOM types'], { files: zoneJs }],
        [
          'zone.js of other runtimes',
          ['zone.js', 'DOM types'],
          { files: zoneJs, platform: 'neutral' },
        ],
        ['no zone.js of a zoneless app', ['DOM types'], { files: zoneJs, zoneless: true }],
        ['no zone.js that is missing', ['DOM types'], {}],
        ['no zone.js that is missing, but asked for', ['DOM types'], { zoneless: false }],
      ])(
        'come before all other code: %s',
        async (_, first, { files: more, zoneless, platform }) => {
          const events = await buildAndRun(
            { ...files, ...more },
            {
              input: 'server.ts',
              ssrEntry: 'main.server.ts',
              config: () => ({
                plugins: [ssrManifestPlugin({ ssrEntry: 'main.server.ts', zoneless })],
                environments: { ssr: { build: { rolldownOptions: { platform } } } },
              }),
            },
          )
          // A package that Node.js loads comes before the code of the bundle.
          const rest = ['ssr', 'first import', 'app manifest', 'engine manifest']
          expect(events).toEqual([...first, ...rest])
        },
      )

      it('come before the code of a server with the `CommonEngine`, which has no manifests', async () => {
        const server = files['server.ts'].replaceAll('AngularAppEngine', 'CommonEngine')
        const events = await buildAndRun(
          { ...files, ...zoneJs, 'server.ts': server },
          { input: 'server.ts', ssrEntry: 'main.server.ts' },
        )
        expect(events).toEqual(['zone.js/node', 'DOM types', 'first import'])
      })

      it('take a line of their own in the source map', () => {
        const plugin = ssrManifestPlugin({})
        ;(plugin.configResolved as Function)({ root: '/app', base: '/' })
        const { code, map } = (plugin.transform as any).handler.call(
          { environment: { config: { consumer: 'server' } } },
          'new CommonEngine()',
          '/app/src/server.ts',
        )
        expect(code).toBe('import "./server.ts?oxc-angular-ssr-polyfills";\nnew CommonEngine()')
        expect(JSON.parse(map).mappings).toMatch(/^;AAAA/)
      })
    })

    it('bundles the manifests when every bare import is external', async () => {
      const events = await buildAndRun(
        {
          ...fakeSsrPackage('ssr'),
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import '@angular/ssr'
            class AngularNodeAppEngine { constructor() { globalThis.events.push('engine') } }
            new AngularNodeAppEngine()
            console.log(JSON.stringify(globalThis.events))
          `,
        },
        {
          input: 'server.js',
          ssrEntry: 'main.server.ts',
          config: () => ({
            environments: {
              ssr: {
                build: {
                  // Like server configs that keep every package external: neither
                  // relative, absolute (POSIX or Windows), nor a plugin's \0 id.
                  rolldownOptions: { external: (id) => !/^([./]|[a-zA-Z]:[\\/]|\0)/.test(id) },
                },
              },
            },
          }),
        },
      )
      expect(events).toEqual(['ssr', 'app manifest', 'engine manifest', 'engine'])
    })

    it('keeps the manifests in a package without side effects', async () => {
      const events = await buildAndRun(
        {
          ...fakeSsrPackage('ssr'),
          'package.json': '{ "type": "module", "sideEffects": false }',
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import '@angular/ssr'
            class AngularNodeAppEngine { constructor() { globalThis.events.push('engine') } }
            new AngularNodeAppEngine()
            console.log(JSON.stringify(globalThis.events))
          `,
        },
        { input: 'server.js', ssrEntry: 'main.server.ts' },
      )
      expect(events).toEqual(['ssr', 'app manifest', 'engine manifest', 'engine'])
    })

    it("resolves Angular and the bootstrap from the entry's directory", async () => {
      // The root has another @angular/ssr and main.server.ts than src/.
      const result = await buildAndRun(
        {
          ...fakeSsrPackage('root ssr'),
          ...fakeSsrPackage('src ssr', 'src/node_modules'),
          'main.server.ts': "export default () => 'root bootstrap'",
          'src/main.server.ts': "export default () => 'src bootstrap'",
          'src/server.js': `
            import { state } from '@angular/ssr'
            class AngularNodeAppEngine {}
            const bootstrap = await state.app.bootstrap()
            console.log(JSON.stringify({ events: globalThis.events, bootstrap: bootstrap() }))
          `,
        },
        {
          input: 'src/server.js',
          ssrEntry: 'src/main.server.ts',
          config: () => ({ ssr: { noExternal: true } }),
        },
      )
      expect(result).toEqual({
        events: ['src ssr', 'app manifest', 'engine manifest'],
        bootstrap: 'src bootstrap',
      })
    })

    it('serves the page as index.csr.html and index.server.html, like the Angular CLI', async () => {
      // AngularServerApp reads index.csr.html for RenderMode.Client routes and
      // for serveClientSidePage (the fallback of a rejected Host header).
      const page = '<html><body><mp-root></mp-root>ü`${x}`\\</body></html>'
      const result = await buildAndRun(
        {
          ...fakeSsrPackage('ssr'),
          'index.html': page,
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import { state } from '@angular/ssr'
            class AngularNodeAppEngine {}
            const read = async (name) => {
              const asset = state.app.assets[name]
              return asset && { size: asset.size, hash: asset.hash, text: await asset.text() }
            }
            console.log(JSON.stringify({
              names: Object.keys(state.app.assets),
              csr: await read('index.csr.html'),
              server: await read('index.server.html'),
            }))
          `,
        },
        { input: 'server.js', ssrEntry: 'main.server.ts' },
      )
      const size = Buffer.byteLength(page, 'utf-8')
      expect(result).toEqual({
        names: ['index.csr.html', 'index.server.html'],
        csr: { size: size + 8, hash: '', text: page.replace('<body>', '<body ngcm="">') },
        server: { size, hash: '', text: page },
      })
    })

    it('serves the manifests as Maps to @angular/ssr 19.0.0-19.0.2, as objects to later versions', async () => {
      // 19.0.0-19.0.2 read `assets` and `entryPoints` as Maps (ServerAssets:
      // `assets.get(path)`, `assets.has(path)`; AngularAppEngine:
      // `entryPoints.size === 1`, `entryPoints.get(locale)`). 19.0.3+ read them
      // as objects (`assets[path]`, `Object.keys(entryPoints).length`,
      // `entryPoints[locale]`) and `Object.keys(supportedLocales)`.
      const page = '<html><body><app-root></app-root></body></html>'
      const result = await buildAndRun(
        {
          ...fakeSsrPackage('ssr'),
          'index.html': page,
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import { state } from '@angular/ssr'
            class AngularNodeAppEngine {}
            const { assets } = state.app
            const { entryPoints, supportedLocales } = state.engine
            console.log(JSON.stringify({
              map: {
                server: await assets.get('index.server.html').text(),
                csr: await assets.get('index.csr.html').text(),
                has: [assets.has('index.server.html'), assets.has('a/index.html')],
                entryPoints: entryPoints.size,
                entry: Object.keys(await entryPoints.get('')()),
              },
              object: {
                server: await assets['index.server.html'].text(),
                csr: await assets['index.csr.html'].text(),
                has: [!!assets['index.server.html'], !!assets['a/index.html']],
                assets: Object.keys(assets),
                entryPoints: Object.keys(entryPoints).length,
                entry: Object.keys(await entryPoints['']()),
                locales: Object.keys(supportedLocales),
              },
            }))
          `,
        },
        { input: 'server.js', ssrEntry: 'main.server.ts' },
      )
      const csr = page.replace('<body>', '<body ngcm="">')
      const entry = [
        'ɵgetOrCreateAngularServerApp',
        'ɵdestroyAngularServerApp',
        'ɵextractRoutesAndCreateRouteTree',
      ]
      expect(result).toEqual({
        map: { server: page, csr, has: [true, false], entryPoints: 1, entry },
        object: {
          server: page,
          csr,
          has: [true, false],
          assets: ['index.csr.html', 'index.server.html'],
          entryPoints: 1,
          entry,
          locales: [''],
        },
      })
    })

    it('keeps the text of the watch placeholders in the page and in user code', async () => {
      // The placeholders of `vite build --app --watch`, as text in a normal build.
      const tokens =
        '__oxc_angular_index_html__ __oxc_angular_index_html_size__ __oxc_angular_index_html_csr__'
      const page = `<html><body><p>${tokens}</p></body></html>`
      const result = await buildAndRun(
        {
          ...fakeSsrPackage('ssr'),
          'index.html': page,
          'main.server.ts': 'export default () => {}',
          'server.js': `
            import { state } from '@angular/ssr'
            class AngularNodeAppEngine {}
            console.log(JSON.stringify({
              csr: await state.app.assets['index.csr.html'].text(),
              server: await state.app.assets['index.server.html'].text(),
              user: ${JSON.stringify(tokens)},
            }))
          `,
        },
        { input: 'server.js', ssrEntry: 'main.server.ts' },
      )
      expect(result).toEqual({
        csr: page.replace('<body>', '<body ngcm="">'),
        server: page,
        user: tokens,
      })
      // The embedded page holds no placeholder text: `\x5f` reads as `_`.
      const code = generateAppManifestCode({
        ssrEntryImport: './main.server',
        baseHref: '/',
        indexHtmlContent: `\\${page}`,
      })
      expect(code).not.toContain('__oxc_angular_index_html')
      expect((await readPages(code)).server.text).toBe(`\\${page}`)
    })

    it('should not inject the manifests twice', async () => {
      // A server environment can bundle another one's output (Nitro).
      const plugin = ssrManifestPlugin({})
      ;(plugin.configResolved as Function)({ root: '/app', base: '/' })
      const transform = (code: string) =>
        (plugin.transform as any).handler.call(
          { environment: { config: { consumer: 'server' } } },
          code,
          '/app/.nitro/vite/services/ssr/index.mjs',
        )

      const ctx = { environment: { config: { consumer: 'server' } }, warn: () => {} }
      const entry = '/app/src/server.ts'
      const { id } = (plugin.resolveId as any).handler.call(
        ctx,
        `./server.ts${manifestQuery}`,
        entry,
      )
      const bundled =
        (await (plugin.load as any).handler.call(ctx, id)) + 'new AngularNodeAppEngine();'
      expect(transform(bundled)).toBeUndefined()

      // Nor into code that already imports them.
      const once = transform('const engine = new AngularNodeAppEngine();').code
      expect(transform(once)).toBeUndefined()
    })

    it('should do nothing outside Vite (plain rolldown has no environment)', async () => {
      const plugin = ssrManifestPlugin({})
      ;(plugin.configResolved as Function)({ root: '/app', base: '/' })
      await (plugin.buildStart as any).handler.call({})
      expect(
        (plugin.transform as any).handler.call(
          {},
          'const engine = new AngularNodeAppEngine();',
          '/app/src/server.ts',
        ),
      ).toBeUndefined()
    })
  })

  describe('index.server.html (#696)', () => {
    const SOURCE =
      '<html><body><app-root></app-root><script type="module" src="/src/main.ts"></script></body></html>'
    const BUILT =
      '<html><head><script type="module" crossorigin src="/assets/index-abc.js"></script></head><body><app-root></app-root></body></html>'

    const roots: string[] = []
    // The dirs of the watched files of watch mode, in the temp dir.
    const stamps: string[] = []
    afterAll(() =>
      [...roots, ...stamps].forEach((path) =>
        rmSync(path, { recursive: true, force: true, maxRetries: 5 }),
      ),
    )

    // The event dispatch contract of the @angular/core in tempRoot.
    const CONTRACT = 'contract(`${1}`)\n'
    /** index.server.html of `html`: the contract is after its `<body>`. */
    const served = (html: string) =>
      html.replace(
        '<body>',
        () =>
          `<body><script type="text/javascript" id="ng-event-dispatch-contract">${CONTRACT}</script>`,
      )

    /**
     * A root with the source index.html, an @angular/ssr before 22.2 (no
     * beasties), an @angular/core with an event dispatch contract and, when
     * given, a built `dist/client/index.html`.
     */
    function tempRoot(built?: string): string {
      const root = mkdtempSync(join(tmpdir(), 'oxc-angular-ssr-manifest-'))
      roots.push(root)
      writeFileSync(join(root, 'index.html'), SOURCE)
      writeSsrPackage(root, {})
      const core = join(root, 'node_modules/@angular/core')
      mkdirSync(core)
      writeFileSync(join(core, 'package.json'), '{ "name": "@angular/core" }')
      writeFileSync(join(core, 'event-dispatch-contract.min.js'), CONTRACT)
      if (built) {
        mkdirSync(join(root, 'dist/client'), { recursive: true })
        writeFileSync(join(root, 'dist/client/index.html'), built)
      }
      return root
    }

    const ENGINE = 'const engine = new AngularNodeAppEngine();'
    const page = (source: string) => ({
      'index.html': { type: 'asset', fileName: 'index.html', source },
    })

    /**
     * One plugin shared by a `client` and an `ssr` environment, listed in
     * `order`. `watch` is true for all environments or names the ones that watch.
     */
    function app(
      root: string,
      {
        builder,
        watch,
        order = ['client', 'ssr'],
        options = {},
        base = '/',
        input,
      }: {
        builder?: boolean
        watch?: boolean | string[]
        order?: string[]
        options?: SsrManifestPluginOptions
        base?: string
        /** The input of the client. */
        input?: string | string[] | Record<string, string>
      } = {},
    ) {
      const plugin = ssrManifestPlugin(options) as any
      plugin.configResolved({ root, base })
      const client = { build: { outDir: 'dist/client', rolldownOptions: { input } } }
      const environments = Object.fromEntries(
        order.map((name) => [name, name === 'client' ? client : {}]),
      )
      const warnings: string[] = []
      const watched: string[] = []
      const watches = (name: string) =>
        watch === true || (Array.isArray(watch) && watch.includes(name))
      const context = (name: string, consumer = name === 'ssr' ? 'server' : 'client') => ({
        environment: {
          name,
          config: {
            consumer,
            root,
            build: { watch: watches(name) ? {} : null },
            environments,
          },
          getTopLevelConfig: () => ({ builder: builder ? {} : undefined }),
        },
        meta: { watchMode: watches(name) },
        warn: (message: string) => warnings.push(message),
        addWatchFile: (file: string) => {
          watched.push(file)
          // The plugin removes its dir only on a normal process exit.
          stamps.push(dirname(file))
        },
      })
      return {
        plugin,
        warnings,
        watched,
        clientStart: () => plugin.buildStart.handler.call(context('client')),
        /** The generateBundle of the `client` environment, or of another one (`name`). */
        clientBundle: (bundle: Record<string, unknown>, name = 'client') =>
          plugin.generateBundle.handler.call(context(name), {}, bundle),
        clientEnd: (error?: Error) => plugin.buildEnd.call(context('client'), error),
        serverEnd: (error?: Error) => plugin.buildEnd.call(context('ssr'), error),
        serverBundle: () => plugin.generateBundle.handler.call(context('ssr'), {}, {}),
        clientRenderError: () => plugin.renderError.call(context('client'), new Error('client')),
        /** The server's buildStart, then a transform of each module. */
        async server(...modules: string[]): Promise<(string | undefined)[]> {
          await plugin.buildStart.handler.call(context('ssr'))
          const ctx = context('ssr')
          const codes: (string | undefined)[] = []
          for (const [i, code] of modules.entries()) {
            const id = join(root, `src/server${i}.ts`)
            const result = plugin.transform.handler.call(ctx, code, id)
            if (!result) {
              codes.push(undefined)
              continue
            }
            const [, specifier] = result.code.match(/import "(.+)";\n$/)
            const manifest = plugin.resolveId.handler.call(ctx, specifier, id)
            codes.push(await plugin.load.handler.call(ctx, manifest.id))
          }
          return codes
        },
        /** The server's renderChunk of a chunk with `code`. */
        async render(code: string): Promise<string | undefined> {
          return (await plugin.renderChunk.handler.call(context('ssr'), code))?.code
        },
      }
    }

    /** Whether `promise` settles within a short time. */
    async function settles(promise: Promise<unknown>): Promise<boolean> {
      let done = false
      promise.then(
        () => (done = true),
        () => (done = true),
      )
      await new Promise((r) => setTimeout(r, 50))
      return done
    }

    /** Runs the client's generateBundle (when given a bundle), then the server build. */
    async function serverBuild(
      root: string,
      {
        bundle,
        builder,
        order,
      }: { bundle?: Record<string, unknown>; builder?: boolean; order?: string[] } = {},
    ) {
      const build = app(root, { builder, order })
      if (bundle) await build.clientBundle(bundle)
      const [code] = await build.server(ENGINE)
      return { code: code!, warnings: build.warnings }
    }

    it('shares one plugin instance across environments', () => {
      expect(ssrManifestPlugin({}).sharedDuringBuild).toBe(true)
    })

    it('embeds the index.html the client built in the same run', async () => {
      for (const source of [BUILT, new TextEncoder().encode(BUILT)]) {
        const { code, warnings } = await serverBuild(tempRoot(), {
          bundle: { 'index.html': { type: 'asset', fileName: 'index.html', source } },
          builder: true,
        })
        expect(code).toContain('/assets/index-abc.js')
        expect(code).not.toContain('/src/main.ts')
        expect(warnings).toEqual([])
      }
    })

    it('ignores an index.html in a server bundle', async () => {
      const plugin = ssrManifestPlugin({}) as any
      plugin.configResolved({ root: '/app', base: '/' })
      plugin.generateBundle.handler.call(
        { environment: { config: { consumer: 'server' } } },
        {},
        { 'index.html': { type: 'asset', fileName: 'index.html', source: BUILT } },
      )
      const { code } = await serverBuild(tempRoot())
      expect(code).toContain('/src/main.ts')
    })

    it("reads the client outDir's index.html from an earlier run", async () => {
      const { code, warnings } = await serverBuild(tempRoot(BUILT))
      expect(code).toContain('/assets/index-abc.js')
      expect(warnings).toEqual([])
    })

    it('warns that the page may be stale when the server builds first with --app', async () => {
      const root = tempRoot(BUILT)
      const { code, warnings } = await serverBuild(root, {
        builder: true,
        order: ['ssr', 'client'],
      })
      expect(code).toContain('/assets/index-abc.js')
      expect(warnings).toHaveLength(1)
      expect(warnings[0]).toContain('may be stale')
      expect(warnings[0]).toContain(join(root, 'dist/client/index.html'))
      expect(warnings[0]).toContain('List `client` first')
    })

    it('falls back to the source index.html with a warning', async () => {
      const root = tempRoot()
      const { code, warnings } = await serverBuild(root)
      expect(code).toContain('/src/main.ts')
      expect(warnings).toHaveLength(1)
      expect(warnings[0]).toContain(join(root, 'dist/client/index.html'))
      expect(warnings[0]).toContain('vite build --app')

      // With --app, the client was not built first.
      const ssrFirst = await serverBuild(tempRoot(), { builder: true, order: ['ssr', 'client'] })
      expect(ssrFirst.code).toContain('/src/main.ts')
      expect(ssrFirst.warnings).toHaveLength(1)
      expect(ssrFirst.warnings[0]).toContain('List `client` first')

      // The client is listed first but built no index.html.
      const clientFirst = await serverBuild(tempRoot(), { builder: true })
      expect(clientFirst.code).toContain('/src/main.ts')
      expect(clientFirst.warnings).toHaveLength(1)
      expect(clientFirst.warnings[0]).not.toContain('List `client` first')
    })

    it('warns only when a manifest embeds the page, once per build', async () => {
      const build = app(tempRoot())
      expect(await build.server('export function render() {}')).toEqual([undefined])
      expect(build.warnings).toEqual([])

      const codes = await build.server('export function render() {}', ENGINE, ENGINE)
      expect(codes[0]).toBeUndefined()
      expect(codes[1]).toContain('/src/main.ts')
      expect(codes[2]).toContain('/src/main.ts')
      expect(build.warnings).toHaveLength(1)
      expect(build.warnings[0]).toContain('built client index.html not found')

      await build.server(ENGINE)
      expect(build.warnings).toHaveLength(2)
    })

    describe('vite build --app --watch (#705)', () => {
      // The Angular CLI builds index.server.html from the browser index.html of
      // the same build (@angular/build execute-post-bundle.js), so each server
      // round must embed the page of the same client round.
      const NEXT = BUILT.replace('index-abc', 'index-def')
      const filled = (html: string) => 'Promise.resolve(`' + html + '`)'
      const watchApp = (root = tempRoot()) => app(root, { builder: true, watch: true })

      /** Runs the plugin's buildApp, then `builder.build` of the client, which returns a watcher. */
      async function startClientWatcher(build: ReturnType<typeof app>) {
        const listeners: ((event: { code: string }) => void)[] = []
        const watcher = {
          on: (_: string, listener: (event: { code: string }) => void) => listeners.push(listener),
        }
        const builder = { environments: { client: { isBuilt: false } }, build: async () => watcher }
        await build.plugin.buildApp.handler.call({}, builder)
        // The plugin wraps `build`, which takes the environment.
        await (builder.build as (environment: { name: string }) => Promise<unknown>)({
          name: 'client',
        })
        return (code: string) => listeners.forEach((listener) => listener({ code }))
      }

      it('fills in the page of the same client round', async () => {
        const build = watchApp()

        // Round 1: the server renders while the client round runs.
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        // Placeholders with a random part of this plugin instance.
        expect(code).toMatch(/size: __oxc_angular_index_html_size_[0-9a-f]{16}__,/)
        expect(code).toMatch(
          /text: \(\) => Promise\.resolve\(__oxc_angular_index_html_[0-9a-f]{16}__\),/,
        )
        expect(code).toMatch(
          /const __oxc_indexCsrHtml = __oxc_pageWith\(__oxc_angular_index_html_csr_[0-9a-f]{16}__\);/,
        )
        expect(code).not.toContain('/src/main.ts')
        const first = build.render(code!)
        build.clientEnd()
        expect(await settles(first)).toBe(false)
        await build.clientBundle(page(BUILT))
        const out = await first
        expect(out).toContain('size: 130,')
        expect(out).toContain(filled(BUILT))
        expect(out).not.toContain('__oxc_angular')
        // One copy of the page, for both assets; index.csr.html adds ngcm.
        expect(out!.split(BUILT)).toHaveLength(2)
        expect(out).toContain(
          `__oxc_pageWith([[${BUILT.indexOf('<body>') + 5}, " ngcm=\\"\\"", 8]]);`,
        )
        expect(await readPages(out!)).toEqual({
          names: ['index.csr.html', 'index.server.html'],
          csr: { size: 138, hash: '', text: BUILT.replace('<body>', '<body ngcm="">') },
          server: { size: Buffer.byteLength(served(BUILT)), hash: '', text: served(BUILT) },
        })
        // The server waited for this page, so the client does not rebuild it.
        expect(build.watched).toHaveLength(1)
        expect(readFileSync(build.watched[0], 'utf-8')).toBe('')

        // Round 2: a server-only change takes the latest page at once.
        const [serverOnly] = await build.server(ENGINE)
        expect(await build.render(serverOnly!)).toContain(filled(BUILT))

        // Round 3: a shared change waits for the new page.
        await build.clientStart()
        const [shared] = await build.server(ENGINE)
        const third = build.render(shared!)
        expect(await settles(third)).toBe(false)
        await build.clientBundle(page(NEXT))
        expect(await third).toContain(filled(NEXT))
        expect(build.warnings).toEqual([])
      })

      it('fills in the files of the lazy routes, and rebuilds the server when they change', async () => {
        const build = watchApp()
        await startClientWatcher(build)
        const lazy = (root: string, name: string) => ({
          [`assets/${name}.js`]: {
            type: 'chunk',
            fileName: `assets/${name}.js`,
            isEntry: false,
            isDynamicEntry: true,
            facadeModuleId: join(root, 'src/lazy.ts'),
            imports: ['external'],
          },
        })
        const [root] = roots.slice(-1)
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const rendered = build.render(code!)
        await build.clientBundle({ ...page(BUILT), ...lazy(root, 'lazy-1') })
        const { entryPointToBrowserMapping } = readApp((await rendered)!)
        expect(JSON.parse(JSON.stringify(entryPointToBrowserMapping))).toEqual({
          'src/lazy.ts': ['/assets/lazy-1.js'],
        })
        const [stamp] = build.watched
        await build.clientStart()
        await build.clientBundle({ ...page(BUILT), ...lazy(root, 'lazy-1') })
        expect(readFileSync(stamp, 'utf-8')).toBe('')
        await build.clientStart()
        await build.clientBundle({ ...page(BUILT), ...lazy(root, 'lazy-2') })
        expect(readFileSync(stamp, 'utf-8')).not.toBe('')
      })

      it('waits for the first client round once the client watcher exists', async () => {
        for (const how of ['build', 'isBuilt']) {
          const build = watchApp()
          if (how === 'build') {
            await startClientWatcher(build)
          } else {
            await build.plugin.buildApp.handler.call(
              {},
              { environments: { client: { isBuilt: true } }, build: async () => ({}) },
            )
          }
          const [code] = await build.server(ENGINE)
          const rendered = build.render(code!)
          expect(await settles(rendered)).toBe(false)
          await build.clientStart()
          await build.clientBundle(page(NEXT))
          expect(await rendered).toContain(filled(NEXT))
          expect(build.warnings).toEqual([])
        }
      })

      it('does not wait without a client watcher', async () => {
        // A custom buildApp that builds only the server.
        const root = tempRoot()
        const build = watchApp(root)
        const [code] = await build.server(ENGINE)
        expect(await build.render(code!)).toContain('/src/main.ts')
        expect(build.warnings).toEqual([
          `built client index.html not found at ${join(root, 'dist/client/index.html')}; ` +
            `embedding the source ${join(root, 'index.html')}, so server- and client-rendered pages will load the source entry.`,
        ])

        const built = tempRoot(BUILT)
        const earlier = watchApp(built)
        const [again] = await earlier.server(ENGINE)
        expect(await earlier.render(again!)).toContain(filled(BUILT))
        expect(earlier.warnings).toEqual([
          `${join(built, 'dist/client/index.html')} comes from an earlier client build and may be stale.`,
        ])
      })

      it('does not block the server when a client round fails', async () => {
        // An error in another plugin's generateBundle shows only as the watcher's ERROR event.
        for (const how of ['buildEnd', 'renderError', 'ERROR event']) {
          const build = watchApp()
          const emit = await startClientWatcher(build)
          await build.clientStart()
          await build.clientBundle(page(BUILT))

          await build.clientStart()
          const [code] = await build.server(ENGINE)
          const rendered = build.render(code!)
          expect(await settles(rendered)).toBe(false)
          if (how === 'buildEnd') build.clientEnd(new Error('client'))
          else if (how === 'renderError') build.clientRenderError()
          else emit('ERROR')
          expect(await rendered).toContain(filled(BUILT))
          expect(build.warnings).toEqual([
            'the client build failed, so the embedded index.html (served as index.server.html and ' +
              'index.csr.html) comes from the previous client build and may be stale.',
          ])
        }
      })

      it('rebuilds the server through a watched file when the client page changes', async () => {
        // Rolldown never watches a path that is missing when the build ends, so
        // the client's index.html in a fresh outDir would never rebuild it.
        const build = watchApp()
        await startClientWatcher(build)

        // Round 1 of a fresh outDir: the client fails, so the server embeds the source page.
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        expect(build.watched).toHaveLength(1)
        const [stamp] = build.watched
        expect(readFileSync(stamp, 'utf-8')).toBe('')
        // A new private dir, so no other user can plant a link there or make it read-only.
        expect(basename(dirname(stamp))).toMatch(/^oxc-angular-ssr-.{6}$/)
        // Windows has no mode bits: a new dir reads as 0o777 there.
        if (process.platform !== 'win32') expect(statSync(dirname(stamp)).mode & 0o777).toBe(0o700)
        const rendered = build.render(code!)
        build.clientEnd(new Error('client'))
        expect(await rendered).toContain('/src/main.ts')

        // A client-only fix: the server embedded another page, so the client writes the file.
        await build.clientStart()
        await build.clientBundle(page(BUILT))
        expect(readFileSync(stamp, 'utf-8')).not.toBe('')

        // The rebuilt server takes the page, and the same page again writes nothing.
        writeFileSync(stamp, 'seen')
        const [again] = await build.server(ENGINE)
        expect(build.watched).toEqual([stamp, stamp])
        expect(await build.render(again!)).toContain(filled(BUILT))
        await build.clientStart()
        await build.clientBundle(page(BUILT))
        expect(readFileSync(stamp, 'utf-8')).toBe('seen')

        // Outside watch mode nothing is watched.
        const once = app(tempRoot(), { builder: true })
        await once.server(ENGINE)
        expect(once.watched).toEqual([])
      })

      it('does not rebuild a server whose build takes the new page by itself', async () => {
        const build = watchApp()
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const [stamp] = build.watched
        const rendered = build.render(code!)
        await build.clientBundle(page(BUILT))
        expect(await rendered).toContain(filled(BUILT))
        await build.serverBundle()

        // A shared change, with a server slower than the client: the client
        // round ends while the server is still before its renderChunk.
        await build.clientStart()
        const [slow] = await build.server(ENGINE)
        await build.clientBundle(page(NEXT))
        expect(readFileSync(stamp, 'utf-8')).toBe('')
        expect(await build.render(slow!)).toContain(filled(NEXT))
        await build.serverBundle()

        // A server build that fails takes no page, so the next client change rebuilds it.
        await build.server(ENGINE)
        build.serverEnd(new Error('server'))
        await build.clientStart()
        await build.clientBundle(page(BUILT))
        expect(readFileSync(stamp, 'utf-8')).not.toBe('')
        expect(build.warnings).toEqual([])
      })

      it('warns once when it cannot make the watched file', async () => {
        const root = tempRoot()
        const missing = join(root, 'missing')
        // os.tmpdir() reads TMPDIR on POSIX, TEMP or TMP on Windows.
        const names = ['TMPDIR', 'TEMP', 'TMP'] as const
        const saved = names.map((name) => process.env[name])
        // Only the plugin's temp dir is missing: the root is made before.
        for (const name of names) process.env[name] = missing
        try {
          const build = watchApp(root)
          await build.server(ENGINE)
          await build.server(ENGINE)
          expect(build.watched).toEqual([])
          expect(build.warnings).toHaveLength(1)
          expect(build.warnings[0]).toContain(
            `could not make a file in ${missing}, so client-only changes do not rebuild the server: `,
          )
        } finally {
          for (const [i, name] of names.entries()) {
            if (saved[i] === undefined) delete process.env[name]
            else process.env[name] = saved[i]
          }
        }
      })

      it('takes the page only from the environment named client', async () => {
        const build = watchApp()
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const rendered = build.render(code!)
        // Another client environment (a worker or a second browser build).
        await build.clientBundle(page(NEXT), 'legacy')
        expect(await settles(rendered)).toBe(false)
        await build.clientBundle(page(BUILT))
        expect(await rendered).toContain(filled(BUILT))
      })

      it('takes the page of a client that does not watch', async () => {
        // Only `environments.ssr.build.watch` is set: the client builds once, first.
        const build = app(tempRoot(), { builder: true, watch: ['ssr'] })
        await build.clientStart()
        await build.clientBundle(page(BUILT))
        const [code] = await build.server(ENGINE)
        expect(await build.render(code!)).toContain(filled(BUILT))
        expect(build.warnings).toEqual([])
      })

      it('fills in one line with the same text as outside watch mode', async () => {
        const PAGE = '<html>\r\n<body>`${x}\\</body>\r</html>\n'
        const build = watchApp()
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const rendered = build.render(code!)
        await build.clientBundle(page(PAGE))
        const out = (await rendered)!

        const literal = (c: string) =>
          c.slice(c.indexOf('Promise.resolve(') + 'Promise.resolve('.length, c.indexOf('),\n};'))
        expect(literal(out)).toBe('`<html>\\n<body>\\`\\${x}\\\\</body>\\n</html>\\n`')
        const outside = generateAppManifestCode({
          ssrEntryImport: './main.server',
          baseHref: '/',
          indexHtmlContent: PAGE,
          eventDispatchContract: CONTRACT,
        })
        expect(runInNewContext(literal(out))).toBe(runInNewContext(literal(outside)))
        // The text has LF where the page has CRLF or CR, so its size is 35, not 36.
        expect(Buffer.byteLength(PAGE)).toBe(36)
        expect(out).toContain('size: 35,')
        expect(outside).toContain('size: 35,')
        expect(await readPages(out)).toEqual(await readPages(outside))
        expect((await readPages(out)).server.size).toBe(
          Buffer.byteLength((await readPages(out)).server.text),
        )
        expect((await readPages(out)).csr.size).toBe(
          Buffer.byteLength((await readPages(out)).csr.text),
        )
        expect((await readPages(out)).csr.text).toBe(
          '<html>\n<body ngcm="">`${x}\\</body>\n</html>\n',
        )
      })

      it('fills in only its own placeholders, not their text in the page or user code', async () => {
        const tokens =
          '__oxc_angular_index_html__ __oxc_angular_index_html_size__ __oxc_angular_index_html_csr__'
        const PAGE = `<html><body><p>${tokens}</p></body></html>`
        const build = watchApp()
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const user = `\nconst user = ${JSON.stringify(tokens)};\n`
        const rendered = build.render(code! + user)
        await build.clientBundle(page(PAGE))
        const out = (await rendered)!
        expect(out.endsWith(user)).toBe(true)
        // The page reads the same, but its code holds no placeholder text (`\x5f` is `_`).
        expect(out.slice(0, -user.length)).not.toContain('__oxc_angular_index_html')
        expect(out).toContain('\\x5f_oxc_angular_index_html__ \\x5f_oxc_angular_index_html_size__')
        expect(await readPages(out)).toEqual({
          names: ['index.csr.html', 'index.server.html'],
          csr: {
            size: Buffer.byteLength(PAGE) + 8,
            hash: '',
            text: PAGE.replace('<body>', '<body ngcm="">'),
          },
          server: { size: Buffer.byteLength(served(PAGE)), hash: '', text: served(PAGE) },
        })

        // A server build that is not `--app --watch` emits no placeholders, so it fills in none.
        const once = app(tempRoot(), { builder: true })
        expect(await once.render(`const s = ${JSON.stringify(tokens)};`)).toBeUndefined()
      })

      it('warns that the minimal page has no app scripts', async () => {
        const root = tempRoot()
        rmSync(join(root, 'index.html'))
        const build = watchApp(root)
        const [code] = await build.server(ENGINE)
        const out = (await build.render(code!))!
        expect(out).toContain('<app-root></app-root>')
        expect(build.warnings).toEqual([
          `no index.html found at ${join(root, 'dist/client/index.html')} or ${join(root, 'index.html')}; ` +
            'embedding a minimal page with no app scripts, so server-rendered pages do not hydrate ' +
            'and client-rendered pages stay blank.',
        ])
        expect((await readPages(out)).csr.text).toContain('<body ngcm="">')
      })
    })

    it('embeds the page of this round without a warning outside watch mode', async () => {
      const build = app(tempRoot(), { builder: true })
      await build.clientStart()
      build.clientBundle(page(BUILT))
      const [code] = await build.server(ENGINE)
      expect(code).toContain('/assets/index-abc.js')
      expect(code).not.toContain('__oxc_angular')
      expect(build.warnings).toEqual([])
    })

    it('adds the event dispatch contract of the @angular/core that the entry imports', async () => {
      const core = (root: string, dir: string, contract: string) => {
        const path = join(root, dir, 'node_modules/@angular/core')
        mkdirSync(path, { recursive: true })
        writeFileSync(join(path, 'package.json'), '{}')
        writeFileSync(join(path, 'event-dispatch-contract.min.js'), contract)
      }
      const contractOf = async (code: string | undefined) =>
        /id="ng-event-dispatch-contract">(.*?)<\/script>/s.exec(
          (await readPages(code!)).server.text,
        )?.[1]

      const root = tempRoot(BUILT)
      expect(await contractOf((await serverBuild(root)).code)).toBe(CONTRACT)
      core(root, 'src', 'nearer()')
      expect(await contractOf((await serverBuild(root)).code)).toBe('nearer()')

      // An entry in another package than the app: from main.server.ts.
      const apart = tempRoot(BUILT)
      rmSync(join(apart, 'node_modules/@angular/core'), { recursive: true, maxRetries: 5 })
      core(apart, 'app', 'app()')
      const build = app(apart, { options: { ssrEntry: 'app/src/main.server.ts' } })
      expect(await contractOf((await build.server(ENGINE))[0])).toBe('app()')
      expect(build.warnings).toEqual([])

      // Not found: a warning for each entry, once.
      rmSync(join(apart, 'app'), { recursive: true, maxRetries: 5 })
      for (const watch of [false, true]) {
        const none = app(apart, { builder: true, watch })
        await none.clientStart()
        await none.clientBundle(page(BUILT))
        for (let round = 0; round < 2; round++) {
          const [code] = await none.server(ENGINE)
          expect(await contractOf(watch ? await none.render(code!) : code)).toBeUndefined()
        }
        expect(none.warnings).toEqual([
          `could not read @angular/core/event-dispatch-contract.min.js from ${normalizePath(join(apart, 'src/server0.ts'))} ` +
            '(Error: @angular/core not found), so rendered pages do not replay the events before ' +
            'hydration, and `@defer` blocks with `hydrate on interaction` or `hydrate on hover` ' +
            'do not hydrate.',
        ])
      }
    })

    describe('a page that is not index.html in the root', () => {
      const htmlAsset = (fileName: string, source = BUILT) => ({
        [fileName]: { type: 'asset', fileName, source },
      })
      const chunk = { 'index.js': { type: 'chunk', fileName: 'index.js' } }

      it('is taken from the client bundle when it is the only one', async () => {
        for (const watch of [false, true]) {
          const build = app(tempRoot(), { builder: true, watch })
          await build.clientStart()
          await build.clientBundle({ ...chunk, ...htmlAsset('src/index.oxc.html') })
          const [code] = await build.server(ENGINE)
          expect(watch ? await build.render(code!) : code).toContain('/assets/index-abc.js')
          expect(build.warnings).toEqual([])
        }
      })

      it('is the HTML input of the client among other files', async () => {
        for (const value of [
          'src/app.html',
          ['src/app.html', 'src/main.ts'],
          { app: 'src/app.html' },
          '/src/app.html',
        ]) {
          const root = tempRoot()
          mkdirSync(join(root, 'src'))
          writeFileSync(join(root, 'src/app.html'), SOURCE)
          const build = app(root, { builder: true, input: value })
          await build.clientStart()
          await build.clientBundle({
            ...chunk,
            ...htmlAsset('stats.html', 'stats'),
            ...htmlAsset('src/app.html'),
          })
          const [code] = await build.server(ENGINE)
          expect(code).toContain('/assets/index-abc.js')
          expect(build.warnings).toEqual([])
        }
      })

      it('is the HTML input with the name index.html', async () => {
        for (const watch of [false, true]) {
          const build = app(tempRoot(), {
            builder: true,
            watch,
            input: ['src/silent.html', 'src/index.html'],
          })
          await build.clientStart()
          await build.clientBundle({
            ...chunk,
            ...htmlAsset('src/silent.html', 'silent'),
            ...htmlAsset('src/index.html'),
          })
          const [code] = await build.server(ENGINE)
          expect(watch ? await build.render(code!) : code).toContain('/assets/index-abc.js')
          expect(build.warnings).toEqual([])
        }
      })

      it('is found in the client outDir of an earlier run, and in the source', async () => {
        const root = tempRoot()
        mkdirSync(join(root, 'dist/client/src'), { recursive: true })
        // With `base: './'`, relative to the page.
        const built = BUILT.replace(
          '<head>',
          '<head><link rel="stylesheet" href="../assets/index.css">',
        )
        writeFileSync(join(root, 'dist/client/src/app.html'), built)
        mkdirSync(join(root, 'dist/client/assets'))
        writeFileSync(join(root, 'dist/client/assets/index.css'), '.a{}')
        const [code] = await app(root, { input: 'src/app.html', base: './' }).server(ENGINE)
        expect(code).toContain('/assets/index-abc.js')
        expect(await readApp(code!).assets['index.css'].text()).toBe('.a{}')

        rmSync(join(root, 'dist'), { recursive: true, maxRetries: 5 })
        mkdirSync(join(root, 'src'))
        writeFileSync(join(root, 'src/app.html'), SOURCE.replace('main.ts', 'other.ts'))
        const build = app(root, { input: join(root, 'src/app.html') })
        const [source] = await build.server(ENGINE)
        expect(source).toContain('/src/other.ts')
        expect(build.warnings).toEqual([
          expect.stringContaining(`embedding the source ${join(root, 'src/app.html')}`),
        ])
      })

      it('is named by the warning when there are more', async () => {
        const root = tempRoot()
        rmSync(join(root, 'index.html'))
        const hint =
          'The client has the pages a.html, b/c.html: name only the one of the app index.html.'
        const build = app(root, { builder: true })
        await build.clientStart()
        await build.clientBundle({ ...htmlAsset('a.html'), ...htmlAsset('b/c.html') })
        await build.server(ENGINE)
        expect(build.warnings).toEqual([expect.stringContaining(hint)])

        const apart = app(root, { input: ['a.html', 'b/c.html'] })
        await apart.server(ENGINE)
        expect(apart.warnings).toEqual([expect.stringContaining(hint)])
      })
    })

    it('falls back to a minimal page without any index.html', async () => {
      const root = tempRoot()
      rmSync(join(root, 'index.html'))
      const { code, warnings } = await serverBuild(root)
      expect(code).toContain('<app-root></app-root>')
      expect(warnings).toEqual([
        `no index.html found at ${join(root, 'dist/client/index.html')} or ${join(root, 'index.html')}; ` +
          'embedding a minimal page with no app scripts, so server-rendered pages do not hydrate ' +
          'and client-rendered pages stay blank. Build the client first (`vite build --app`), ' +
          'add an index.html, or set `environments.client.build.outDir`.',
      ])

      // With --app and the server first, the advice is to list the client first.
      const root2 = tempRoot()
      rmSync(join(root2, 'index.html'))
      const ssrFirst = await serverBuild(root2, { builder: true, order: ['ssr', 'client'] })
      expect(ssrFirst.warnings).toHaveLength(1)
      expect(ssrFirst.warnings[0]).toMatch(/client-rendered pages stay blank\. List `client` first/)
    })

    describe('critical CSS', () => {
      // A page whose CSS file is linked as Vite links it, and the CSS the
      // client bundle has for it: a font next to it (base './'), a backslash
      // escape, and URLs that must stay.
      const CSS_PAGE =
        '<html><head><link rel="stylesheet" crossorigin href="./assets/index-abc.css"></head>' +
        '<body><app-root></app-root></body></html>'
      const CSS =
        '@font-face{src:url(./font-X.woff2)}.hero{background:url("../img/a.png?v=1#h")}' +
        '.icon:before{content:"\\f101"}.d{background:url(data:image/png;base64,AA)}' +
        '.e{background:url(/abs.png)}.f{background:url(https://cdn.test/f.png)}.g{fill:url(#grad)}'
      const REBASED =
        '@font-face{src:url(assets/font-X.woff2)}.hero{background:url("img/a.png?v=1#h")}' +
        '.icon:before{content:"\\f101"}.d{background:url(data:image/png;base64,AA)}' +
        '.e{background:url(/abs.png)}.f{background:url(https://cdn.test/f.png)}.g{fill:url(#grad)}'
      const cssAsset = (fileName: string, source: string | Uint8Array) => ({
        [fileName]: { type: 'asset', fileName, source },
      })
      /** A root with an @angular/ssr of 22.2+ (with beasties) and a compiler, unless null. */
      const newRoot = (compiler: string | { link: string } | null = FAKE_COMPILER) => {
        const root = tempRoot()
        writeSsrPackage(root, { beasties: '0.5.5' }, compiler ?? undefined)
        return root
      }
      /** The app manifest of a server built after a client bundle, outside watch mode. */
      async function manifest(
        root: string,
        bundle: Record<string, unknown>,
        options: SsrManifestPluginOptions = {},
      ) {
        const build = app(root, { builder: true, options })
        await build.clientStart()
        await build.clientBundle(bundle)
        const [code] = await build.server(ENGINE)
        return { app: readApp(code!), code: code!, warnings: build.warnings }
      }

      it('lists the CSS files by bare name for @angular/ssr before 22.2', async () => {
        const { app, code, warnings } = await manifest(tempRoot(), {
          ...page(CSS_PAGE),
          ...cssAsset('assets/index-abc.css', new TextEncoder().encode(CSS)),
        })
        expect(warnings).toEqual([])
        expect(app.inlineCriticalCss).toBe(true)
        expect(app).not.toHaveProperty('criticalCssPlans')
        expect(app).not.toHaveProperty('nonce')
        // The runtime reads `getServerAsset(path.split('/').pop())`: as an
        // object (19.0.3+) and as a Map (19.0.0-19.0.2).
        expect(Object.keys(app.assets)).toEqual([
          'index.csr.html',
          'index.server.html',
          'index-abc.css',
        ])
        expect(await app.assets['index-abc.css'].text()).toBe(REBASED)
        expect(await app.assets.get('index-abc.css').text()).toBe(REBASED)
        expect(app.assets.has('assets/index-abc.css')).toBe(false)
        expect(app.assets['index-abc.css']).toMatchObject({
          size: Buffer.byteLength(REBASED),
          hash: '',
        })
        // The CSS is in the code as a JSON string, once here and once for index.csr.html.
        expect(code.split('content:\\"\\\\f101\\"')).toHaveLength(3)
      })

      it('gives @angular/ssr 22.2+ the plans of its own beasties, and the nonce', async () => {
        const NONCE_PAGE = CSS_PAGE.replace('<app-root>', '<app-root ngCspNonce="r4nd0m">')
        const { app, warnings } = await manifest(newRoot(), {
          ...page(NONCE_PAGE),
          ...cssAsset('assets/index-abc.css', CSS),
          ...cssAsset('assets/lazy-def.css', '.lazy{color:red}'),
        })
        expect(warnings).toEqual([])
        // Like the CLI: `href` is the file's path, and its url()s are left to the compiler.
        expect(app.criticalCssPlans).toEqual([
          ['plan', 'assets/index-abc.css', CSS],
          ['plan', 'assets/lazy-def.css', '.lazy{color:red}'],
        ])
        expect(app.nonce).toBe('r4nd0m')
        expect(app.inlineCriticalCss).toBe(true)
        expect(Object.keys(app.assets)).toEqual(['index.csr.html', 'index.server.html'])

        // No nonce in the page, none in the manifest; no CSS, no plans.
        const plain = await manifest(newRoot(), page(CSS_PAGE))
        expect(plain.app).not.toHaveProperty('nonce')
        expect(plain.app).not.toHaveProperty('criticalCssPlans')
      })

      it('finds the beasties of an @angular/ssr that pnpm installed', async () => {
        // pnpm links a package, and has its dependencies next to where it is.
        const root = newRoot()
        const link = join(root, 'node_modules/@angular/ssr')
        const store = join(root, 'node_modules/.pnpm/@angular+ssr@22.2.0/node_modules')
        mkdirSync(join(store, '@angular'), { recursive: true })
        renameSync(join(link, 'node_modules/beasties'), join(store, 'beasties'))
        renameSync(link, join(store, '@angular/ssr'))
        symlinkSync(join(store, '@angular/ssr'), link, 'junction')
        const { app, warnings } = await manifest(root, {
          ...page(CSS_PAGE),
          ...cssAsset('assets/index-abc.css', CSS),
        })
        expect(warnings).toEqual([])
        expect(app.criticalCssPlans).toEqual([['plan', 'assets/index-abc.css', CSS]])
      })

      it.skipIf(!REAL_BEASTIES)('compiles plans with the real beasties', async () => {
        const { app } = await manifest(newRoot({ link: REAL_BEASTIES! }), {
          ...page(CSS_PAGE),
          ...cssAsset('assets/index-abc.css', CSS),
        })
        const [plan] = app.criticalCssPlans
        expect(plan[1]).toBe('assets/index-abc.css')
        // The 22.2+ compiler rebases url()s against `href` itself.
        expect(JSON.stringify(plan)).toContain('url(assets/font-X.woff2)')
        expect(JSON.stringify(plan)).toContain('url(\\"img/a.png?v=1#h\\")')
      })

      it('warns once and inlines nothing when the beasties of @angular/ssr 22.2+ is missing', async () => {
        const root = newRoot(null)
        const build = app(root, { builder: true })
        await build.clientStart()
        await build.clientBundle({ ...page(CSS_PAGE), ...cssAsset('assets/index-abc.css', CSS) })
        const [first, second] = await build.server(ENGINE, ENGINE)
        for (const code of [first, second]) {
          const manifest = readApp(code!)
          expect(manifest.inlineCriticalCss).toBe(false)
          expect(manifest).not.toHaveProperty('criticalCssPlans')
          expect(Object.keys(manifest.assets)).toEqual(['index.csr.html', 'index.server.html'])
        }
        await build.server(ENGINE)
        expect(build.warnings).toHaveLength(1)
        expect(build.warnings[0]).toContain(
          `could not load beasties/compiler next to ${join(realpathSync(root), 'node_modules/@angular/ssr/package.json')} (Error: beasties not found)`,
        )
        expect(build.warnings[0]).toContain('rendered pages get no critical CSS')
      })

      it('lists the CSS files with a warning when @angular/ssr is not found at build time', async () => {
        const root = tempRoot()
        rmSync(join(root, 'node_modules/@angular/ssr'), { recursive: true, maxRetries: 5 })
        const build = app(root, { builder: true })
        await build.clientStart()
        await build.clientBundle({ ...page(CSS_PAGE), ...cssAsset('assets/index-abc.css', CSS) })
        const [code] = await build.server(ENGINE, ENGINE)
        await build.server(ENGINE)
        const manifest = readApp(code!)
        expect(manifest.inlineCriticalCss).toBe(true)
        expect(await manifest.assets['index-abc.css'].text()).toBe(REBASED)
        expect(build.warnings).toHaveLength(1)
        expect(build.warnings[0]).toMatch(/^could not read @angular\/ssr\/package\.json from /)
      })

      describe('of index.csr.html', () => {
        const SCRIPT =
          "document.querySelectorAll('link[data-beasties-media]').forEach(function(l){" +
          "l.media=l.getAttribute('data-beasties-media');l.removeAttribute('data-beasties-media')})"
        const LINK = '<link rel="stylesheet" crossorigin href="./assets/index-abc.css">'
        /** What a link of the page becomes. */
        const inlined = (link: string, css: string, media = 'all', nonce = '') =>
          `<style${nonce}>${css}</style>` +
          `${link.replace('<link', `<link media="print" data-beasties-media="${media}"`)}` +
          `<noscript>${link}</noscript>`
        const csr = ({ assets }: any): Promise<string> => assets['index.csr.html'].text()

        it('is inlined by the build, as in the CLI', async () => {
          const bundle = {
            ...page(CSS_PAGE),
            // Only what beasties finds critical.
            ...cssAsset('assets/index-abc.css', `${CSS}.unused{}`),
            ...cssAsset('assets/lazy.css', '.lazy{}'),
          }
          const html = CSS_PAGE.replace(LINK, () => inlined(LINK, REBASED))
            .replace('<body', '<body ngcm=""')
            .replace('</body>', `<script>${SCRIPT}</script></body>`)
          for (const root of [tempRoot(), newRoot()]) {
            const { app, warnings } = await manifest(root, bundle)
            expect(await csr(app)).toBe(html)
            expect(app.assets['index.csr.html'].size).toBe(Buffer.byteLength(html))
            expect(await app.assets['index.server.html'].text()).toBe(served(CSS_PAGE))
            expect(warnings).toEqual([])

            const off = await manifest(root, bundle, { inlineCriticalCss: false })
            expect(await csr(off.app)).toBe(CSS_PAGE.replace('<body', '<body ngcm=""'))
          }
        })

        it('has the nonce of the page, and the media of the links', async () => {
          const all = '<link rel="stylesheet" href="/assets/print.css">'
          const wide = '<link media="(width &gt;= 1px)" href="/assets/print.css" rel="stylesheet">'
          // These stay as they are.
          const others =
            // The page does not wait for these.
            '<link rel="stylesheet" href="/assets/print.css" media=" PRINT ">' +
            `<link rel="stylesheet" href="/assets/print.css" media="print" onload="this.media='all'">` +
            '<link rel="stylesheet" href="/assets/print.css" onload="loaded()">' +
            '<link rel="stylesheet" href="/assets/print.css" disabled>' +
            '<link rel="stylesheet" href="https://other.test/assets/print.css">' +
            '<link rel="stylesheet" href="/assets/missing.css">' +
            '<link rel="stylesheet" href="/assets/print.css" data-beasties-skip>' +
            '<!-- <link rel="stylesheet" href="/assets/print.css"> -->'
          const { app } = await manifest(newRoot(), {
            ...page(
              `<head>${all}\r\n${wide}${others}</head><body ngcm><app-root ngCspNonce='a"&amp;b'>`,
            ),
            ...cssAsset('assets/print.css', 'a{content:"</style><style>"}'),
          })
          const nonce = ' nonce="a&quot;&amp;b"'
          const css = 'a{content:"<\\/style><\\style>"}'
          expect(await csr(app)).toBe(
            `<head>${inlined(all, css, 'all', nonce)}\n` +
              `${inlined(wide, `@media (width >= 1px){${css}}`, '(width >= 1px)', nonce)}${others}</head>` +
              `<body ngcm><app-root ngCspNonce='a"&amp;b'><script${nonce}>${SCRIPT}</script>`,
          )
        })

        it('is not in the page of a later build of the server', async () => {
          const css = `${CSS}a{content:"<style></style>"}`
          const first = await manifest(newRoot(), {
            ...page(CSS_PAGE),
            ...cssAsset('assets/index-abc.css', css),
          })
          const root = tempRoot(await csr(first.app))
          mkdirSync(join(root, 'dist/client/assets'))
          writeFileSync(join(root, 'dist/client/assets/index-abc.css'), css)
          for (const file of ['index.html', 'index.csr.html']) {
            const [code] = await app(root).server(ENGINE)
            const later = readApp(code!)
            expect(await later.assets['index.server.html'].text()).toBe(served(CSS_PAGE))
            expect(await csr(later)).toBe(await csr(first.app))
            if (file === 'index.html') {
              renameSync(
                join(root, 'dist/client/index.html'),
                join(root, 'dist/client/index.csr.html'),
              )
            }
          }
        })

        it('follows the client in watch mode', async () => {
          const build = app(newRoot(), { builder: true, watch: true })
          await build.clientStart()
          const [code] = await build.server(ENGINE)
          await build.clientBundle({
            ...page(CSS_PAGE),
            ...cssAsset('assets/index-abc.css', '.a{}'),
          })
          expect(await csr(readApp((await build.render(code!))!))).toContain(inlined(LINK, '.a{}'))
          await build.clientStart()
          await build.server(ENGINE)
          await build.clientBundle({
            ...page(CSS_PAGE),
            ...cssAsset('assets/index-abc.css', '.b{}'),
          })
          expect(await csr(readApp((await build.render(code!))!))).toContain(inlined(LINK, '.b{}'))
        })

        it('is left out with a warning when beasties cannot be loaded', async () => {
          const root = tempRoot()
          rmSync(join(root, 'node_modules/@angular/ssr/third_party'), {
            recursive: true,
            maxRetries: 5,
          })
          const { app, warnings } = await manifest(root, {
            ...page(CSS_PAGE),
            ...cssAsset('assets/index-abc.css', CSS),
          })
          expect(await csr(app)).toBe(CSS_PAGE.replace('<body', '<body ngcm=""'))
          expect(await app.assets['index-abc.css'].text()).toBe(REBASED)
          expect(warnings).toEqual([
            expect.stringMatching(/^could not inline the critical CSS of index\.csr\.html: Error/),
          ])
        })

        it.skipIf(!REAL_BEASTIES)('is what the real beasties finds in the page', async () => {
          const screen = '<link rel="stylesheet" href="./assets/screen.css" media="screen">'
          const { app, warnings } = await manifest(newRoot({ link: REAL_BEASTIES! }), {
            ...page(CSS_PAGE.replace('</head>', `${screen}</head>`)),
            ...cssAsset(
              'assets/index-abc.css',
              ':root{--a:1}.unused{color:red}app-root{background:url(a.png)}app-root .b{top:0}',
            ),
            ...cssAsset('assets/screen.css', '.unused{top:0}'),
          })
          expect(await csr(app)).toContain(
            inlined(LINK, ':root{--a:1}app-root{background:url(assets/a.png)}') +
              inlined(screen, '', 'screen'),
          )
          expect(warnings).toEqual([])
        })
      })

      it('turns inlining off with inlineCriticalCss: false', async () => {
        // Without @angular/ssr too: nothing is resolved, so nothing warns.
        const noSsr = tempRoot()
        rmSync(join(noSsr, 'node_modules/@angular/ssr'), { recursive: true, maxRetries: 5 })
        for (const root of [tempRoot(), newRoot(), noSsr]) {
          const { app, warnings } = await manifest(
            root,
            {
              ...page(CSS_PAGE.replace('<app-root>', '<app-root ngCspNonce="n">')),
              ...cssAsset('assets/index-abc.css', CSS),
            },
            { inlineCriticalCss: false },
          )
          expect(warnings).toEqual([])
          expect(app.inlineCriticalCss).toBe(false)
          expect(app).not.toHaveProperty('criticalCssPlans')
          expect(app).not.toHaveProperty('nonce')
          expect(Object.keys(app.assets)).toEqual(['index.csr.html', 'index.server.html'])
        }
      })

      it('warns when two CSS files have the same name before 22.2', async () => {
        const { app, warnings } = await manifest(tempRoot(), {
          ...page(CSS_PAGE),
          ...cssAsset('assets/a.css', '.one{}'),
          ...cssAsset('other/a.css', '.two{}'),
        })
        expect(await app.assets['a.css'].text()).toBe('.one{}')
        expect(warnings).toEqual([
          'other/a.css and assets/a.css have the same file name, and @angular/ssr before 22.2 ' +
            'reads critical CSS by file name, so pages that link other/a.css inline assets/a.css.',
        ])
      })

      it('keeps CSS text that looks like a placeholder or a template literal', async () => {
        const text = '.x:before{content:"__oxc_angular_index_html_ `${a}` \\\\"}'
        for (const root of [tempRoot(), newRoot()]) {
          const { app, code } = await manifest(root, {
            ...page(CSS_PAGE),
            ...cssAsset('assets/index-abc.css', text),
          })
          expect(code).not.toContain('__oxc_angular_index_html_ ')
          if (app.criticalCssPlans) expect(app.criticalCssPlans[0][2]).toBe(text)
          else expect(await app.assets['index-abc.css'].text()).toBe(text)
        }
      })

      it('reads only the CSS files that the built page links when the client built earlier', async () => {
        for (const [base, href] of [
          ['./', './assets/index-abc.css'],
          ['/', '/assets/index-abc.css'],
          ['/app/', '/app/assets/index-abc.css?v=1'],
          ['https://cdn.test/app/', 'https://cdn.test/app/assets/index-abc.css'],
        ]) {
          const built =
            `<html><head><link rel="stylesheet" href="${href}">` +
            '<link rel="stylesheet" href="https://fonts.test/a.css">' +
            '<link rel="preload" href="./assets/preload.css">' +
            '<!-- <link rel="stylesheet" href="./assets/old.css"> --></head>' +
            '<body><app-root></app-root></body></html>'
          const root = tempRoot(built)
          mkdirSync(join(root, 'dist/client/assets'))
          writeFileSync(join(root, 'dist/client/assets/index-abc.css'), CSS)
          // A stale file of an earlier build (`emptyOutDir: false`).
          writeFileSync(join(root, 'dist/client/assets/old.css'), '.old{}')
          writeFileSync(join(root, 'dist/client/assets/preload.css'), '.preload{}')
          const build = app(root, { base })
          const [code] = await build.server(ENGINE)
          const manifest = readApp(code!)
          expect(Object.keys(manifest.assets)).toEqual([
            'index.csr.html',
            'index.server.html',
            'index-abc.css',
          ])
          expect(await manifest.assets['index-abc.css'].text()).toBe(REBASED)
          expect(build.warnings).toEqual([])
        }
      })

      it('fills in the CSS of each watch round, whose file count may change', async () => {
        for (const [root, plans] of [
          [tempRoot(), false],
          [newRoot(), true],
        ] as const) {
          const build = app(root, { builder: true, watch: true })
          await build.clientStart()
          const [code] = await build.server(ENGINE)
          expect(code).toMatch(/\.\.\.__oxc_angular_index_html_css_fields_[0-9a-f]{16}__,/)
          expect(code).toMatch(/\.\.\.__oxc_angular_index_html_css_assets_[0-9a-f]{16}__,/)
          const first = build.render(code!)
          await build.clientBundle({ ...page(CSS_PAGE), ...cssAsset('assets/index-abc.css', CSS) })
          const one = readApp((await first)!)

          await build.clientStart()
          const [again] = await build.server(ENGINE)
          const second = build.render(again!)
          const NONCE_PAGE = CSS_PAGE.replace('<app-root>', '<app-root ngCspNonce="n2">')
          await build.clientBundle({
            ...page(NONCE_PAGE),
            ...cssAsset('assets/index-abc.css', CSS),
            ...cssAsset('assets/lazy-def.css', '.lazy{}'),
          })
          const out = (await second)!
          expect(out).not.toContain('__oxc_angular')
          const two = readApp(out)
          if (plans) {
            expect(one.criticalCssPlans).toHaveLength(1)
            expect(one).not.toHaveProperty('nonce')
            expect(two.criticalCssPlans.map((plan: string[]) => plan[1])).toEqual([
              'assets/index-abc.css',
              'assets/lazy-def.css',
            ])
            expect(two.nonce).toBe('n2')
          } else {
            expect(Object.keys(one.assets)).toEqual([
              'index.csr.html',
              'index.server.html',
              'index-abc.css',
            ])
            expect(Object.keys(two.assets)).toEqual([
              'index.csr.html',
              'index.server.html',
              'index-abc.css',
              'lazy-def.css',
            ])
            expect(await two.assets.get('lazy-def.css').text()).toBe('.lazy{}')
          }
          expect(build.warnings).toEqual([])
        }
      })

      it('rebuilds a watched server when only the CSS changes', async () => {
        const build = app(tempRoot(), { builder: true, watch: true })
        await startWatch(build)
        await build.clientStart()
        const [code] = await build.server(ENGINE)
        const rendered = build.render(code!)
        await build.clientBundle({ ...page(CSS_PAGE), ...cssAsset('assets/index-abc.css', CSS) })
        await rendered
        const [stamp] = build.watched
        expect(readFileSync(stamp, 'utf-8')).toBe('')
        // The same page (a CSS file name without a hash), another CSS text.
        await build.clientStart()
        await build.clientBundle({ ...page(CSS_PAGE), ...cssAsset('assets/index-abc.css', '.b{}') })
        expect(readFileSync(stamp, 'utf-8')).not.toBe('')
      })

      it("finds the nonce as the Angular CLI's findNonce does", () => {
        // @angular/build src/utils/index-file/nonce.ts: the first start tag whose
        // first attribute matching /ngCspNonce/i has a value, as parse5 tokenizes
        // the page (checked against @angular/build 22.3.1 with these cases).
        const cases: [string, string | undefined][] = [
          ['<html><body><app-root ngCspNonce="abc"></app-root></body></html>', 'abc'],
          ['<app-root NGCSPNONCE="abc">', 'abc'],
          ['<x data-ngCspNonce="d">', 'd'],
          ['<!-- <a ngCspNonce="c"> --><b ngCspNonce="b">', 'b'],
          [`<script>"<a ngCspNonce='s'>"</script><b ngCspNonce="b">`, 'b'],
          ['<title><a ngCspNonce="t"></title><b ngCspNonce="b">', 'b'],
          ['<style>a{} <a ngCspNonce="t"></style><b ngCspNonce="b">', 'b'],
          ['<svg><style><a ngCspNonce="svg"></style></svg>', 'svg'],
          [`<a title='ngCspNonce="v"'><b ngCspNonce=x>`, 'x'],
          ['<a ngCspNonce><b ngCspNonce="b">', 'b'],
          ['<a ngcspnonce="" data-ngcspnonce="z"><b ngCspNonce="b">', 'b'],
          ['<a ngCspNonce="" ngCspNonce="dup"><b ngCspNonce="b">', 'b'],
          ['<a ngCspNonce="a&amp;b&#43;&#x2F;">', 'a&b+/'],
          ['</a ngCspNonce="e"><b ngCspNonce="b">', 'b'],
          ['<script><!--<script></script><a ngCspNonce="esc"></script><b ngCspNonce=b>', 'b'],
          ['<a ngCspNonce="unterminated', undefined],
          ['no nonce here', undefined],
        ]
        for (const [html, nonce] of cases) expect(findNonce(html), html).toBe(nonce)
      })

      it('finds the stylesheets the page links', () => {
        expect(
          stylesheetLinks(
            '<link rel="Preload StyleSheet" href="a.css"><link rel=stylesheet href=b.css?x&amp;y media=print>' +
              '<link rel="preload" href="c.css"><link rel="stylesheet">' +
              '<link rel="stylesheet" href="f.css" media="(width &gt;= 1px)">' +
              '<!-- <link rel="stylesheet" href="d.css"> --><script>"<link rel=stylesheet href=e.css>"</script>',
          ),
        ).toEqual([
          { href: 'a.css', media: undefined },
          { href: 'b.css?x&y', media: 'print' },
          // As written, as @angular/ssr reads it.
          { href: 'f.css', media: '(width &gt;= 1px)' },
        ])
      })

      describe('stylesheets linked with media', () => {
        // print.css only for print, wide.css for two media, both.css also for
        // all media, lazy.css not linked (CSS of a lazy chunk).
        const MEDIA_PAGE =
          '<html><head><link rel="stylesheet" media="print" href="./assets/print.css">' +
          '<link rel="stylesheet" media="screen and (min-width: 1px)" href="./assets/wide.css">' +
          "<link rel=stylesheet media='print' href=assets/wide.css?v=2>" +
          '<link rel="stylesheet" media="print" href="./assets/both.css">' +
          '<link rel="stylesheet" media=" ALL " href="./assets/both.css">' +
          '</head><body><main>x</main><app-root></app-root></body></html>'
        const MEDIA_BUNDLE = {
          ...page(MEDIA_PAGE),
          ...cssAsset('assets/print.css', 'main{display:none}'),
          ...cssAsset('assets/wide.css', '\uFEFFmain{color:red}'),
          ...cssAsset('assets/both.css', 'main{color:blue}'),
          ...cssAsset('assets/lazy.css', '.lazy{}'),
        }
        const WRAPPED = {
          'assets/print.css': '@media print{main{display:none}}',
          'assets/wide.css': '@media screen and (min-width: 1px), print{main{color:red}}',
          'assets/both.css': 'main{color:blue}',
          'assets/lazy.css': '.lazy{}',
        }

        it('puts the CSS of a file linked only with media in @media', async () => {
          const plans = await manifest(newRoot(), MEDIA_BUNDLE)
          expect(plans.warnings).toEqual([])
          expect(plans.app.criticalCssPlans).toEqual(
            Object.entries(WRAPPED).map(([href, css]) => ['plan', href, css]),
          )

          const assets = await manifest(tempRoot(), MEDIA_BUNDLE)
          expect(assets.warnings).toEqual([])
          for (const [fileName, css] of Object.entries(WRAPPED)) {
            expect(await assets.app.assets[basename(fileName)].text()).toBe(css)
          }
        })

        it('reads the media of the links of the built page when the client built earlier', async () => {
          const root = tempRoot(MEDIA_PAGE)
          writeSsrPackage(root, { beasties: '0.5.5' }, FAKE_COMPILER)
          mkdirSync(join(root, 'dist/client/assets'))
          for (const [fileName, { source }] of Object.entries(MEDIA_BUNDLE)) {
            if (fileName.endsWith('.css'))
              writeFileSync(join(root, 'dist/client', fileName), source)
          }
          const build = app(root)
          const [code] = await build.server(ENGINE)
          expect(build.warnings).toEqual([])
          // Only the linked files.
          expect(readApp(code!).criticalCssPlans).toEqual(
            Object.entries(WRAPPED)
              .filter(([href]) => href !== 'assets/lazy.css')
              .map(([href, css]) => ['plan', href, css]),
          )
        })

        it('gives no critical CSS for a link whose media the runtime would load as all', async () => {
          // 22.2+ keeps `(prefers-color-scheme: dark)`, not a range; before 22.2 neither.
          const bundle = {
            ...page(
              '<html><head><link rel="stylesheet" media="(prefers-color-scheme: dark)" href="/assets/dark.css">' +
                '<link rel="stylesheet" media="(width >= 600px)" href="/assets/range.css">' +
                '<link rel="stylesheet" media="print" href="/assets/open.css"></head>' +
                '<body><main>x</main></body></html>',
            ),
            ...cssAsset('assets/dark.css', 'main{color:white}'),
            ...cssAsset('assets/range.css', 'main{display:none}'),
            ...cssAsset('assets/open.css', 'main{content:"}'),
          }
          const plans = await manifest(newRoot(), bundle)
          // No plan: the runtime leaves the link as it is.
          expect(plans.app.criticalCssPlans).toEqual([
            ['plan', 'assets/dark.css', '@media (prefers-color-scheme: dark){main{color:white}}'],
          ])
          expect(plans.warnings).toEqual([
            'assets/range.css gets no critical CSS: the page links it with media="(width >= 600px)", ' +
              'which @angular/ssr would load as "all" once it defers the link. @angular/ssr logs ' +
              '"Unable to locate stylesheet" for it on each render.',
            'assets/open.css gets no critical CSS: the page links it with media="print", and its ' +
              'blocks, strings or comments do not close, so it cannot be put in @media. @angular/ssr ' +
              'logs "Unable to locate stylesheet" for it on each render.',
          ])

          const assets = await manifest(tempRoot(), bundle)
          // An empty asset: the runtime leaves the link as it is, and logs nothing.
          for (const name of ['dark.css', 'range.css', 'open.css']) {
            expect(await assets.app.assets[name].text()).toBe('')
          }
          expect(assets.warnings).toHaveLength(3)
          expect(assets.warnings[0]).toBe(
            'assets/dark.css gets no critical CSS: the page links it with media="(prefers-color-scheme: dark)", ' +
              'which @angular/ssr would load as "all" once it defers the link.',
          )
        })

        it('wraps CSS in @media only when every block, string and comment closes', () => {
          const wrap = (css: string) => cssForLinkMedia(css, ['print'], PLANS_KEEP_MEDIA)
          for (const css of [
            'a{b:url(x.png)}',
            'a{content:"}\\""}b{content:\'{\'}',
            '/* } */a{}',
            'a\\}{}',
            '@import url(x.css);@layer a, b;',
            '',
          ]) {
            expect(wrap(css), css).toEqual({ css: `@media print{${css}}` })
          }
          for (const css of [
            'a{}}b{}',
            'a{',
            'a{b:f(}',
            '/* a{}',
            'a{content:"}',
            'a{content:"\n"}',
            'a[b{}',
          ]) {
            expect(wrap(css).reason, css).toContain('do not close')
          }
          expect(cssForLinkMedia('a{', undefined, PLANS_KEEP_MEDIA)).toEqual({ css: 'a{' })
        })

        it('keeps the media that each @angular/ssr keeps on the link it defers', () => {
          // Checked against the beasties of @angular/ssr 21.2.33 (validateMediaQuery)
          // and 0.5.5's isSafeMediaValue: [media, before 22.2, 22.2+].
          const cases: [string, boolean, boolean][] = [
            ['print', true, true],
            ['not print', true, true],
            [' print , screen and (max-width: 600px)', true, true],
            ['screen and (min-width:1px)', true, true],
            ['(min-width: 768px) and (max-width: 1024px)', true, true],
            ['not all and (monochrome)', true, true],
            ['(min-resolution: 1.5dppx)', true, true],
            ['(min-aspect-ratio: 16/9)', true, false],
            ['(prefers-color-scheme: dark)', false, true],
            ['screen and (hover: hover)', false, true],
            ['only screen', false, true],
            ['Print', false, true],
            ['screen and (MIN-WIDTH: 1px)', false, true],
            ['(width >= 600px)', false, false],
            ['(width &gt;= 600px)', false, false],
            ["x');alert(1);('", false, false],
            ['print{}', false, false],
          ]
          for (const [media, before, plans] of cases) {
            expect([media, ASSETS_KEEP_MEDIA.test(media), PLANS_KEEP_MEDIA.test(media)]).toEqual([
              media,
              before,
              plans,
            ])
          }
        })

        it.skipIf(!REAL_BEASTIES)(
          'inlines only for the media of the link with the real beasties',
          async () => {
            const { app } = await manifest(newRoot({ link: REAL_BEASTIES! }), MEDIA_BUNDLE)
            const { createProcessor } = await import(
              pathToFileURL(join(REAL_BEASTIES!, 'dist/runtime.mjs')).href
            )
            const warnings: string[] = []
            const html = createProcessor(app.criticalCssPlans, {
              preload: 'media-script',
              logger: { warn: (message: string) => warnings.push(message) },
            }).process(MEDIA_PAGE.replace('<app-root></app-root>', ''))
            const [, style] = html.match(/<style>(.*?)<\/style>/)!
            // The runtime inlines a sheet once per link.
            const wide = '@media screen and (min-width: 1px), print{main{color:red}}'
            expect(style).toBe(
              `@media print{main{display:none}}${wide}${wide}main{color:blue}main{color:blue}`,
            )
            expect(html).toContain(
              'media="print" href="./assets/wide.css" data-beasties-media="screen and (min-width: 1px)"',
            )
            expect(warnings).toEqual([])
          },
        )
      })

      it('rebases relative url()s as the compiler of @angular/ssr 22.2+ does', () => {
        expect(rebaseCssUrls(CSS, 'assets/index-abc.css')).toBe(REBASED)
        expect(rebaseCssUrls("a{b:URL('x.png')}", 'a/b/c.css')).toBe("a{b:url('a/b/x.png')}")
        // Spaces around a quoted URL are allowed in CSS; the quotes stay quotes.
        expect(rebaseCssUrls("a{b:url( 'x.png' )}", 'a/b/c.css')).toBe("a{b:url('a/b/x.png')}")
        expect(rebaseCssUrls('a{b:url(\n  "x y.png"\t)}', 'a/c.css')).toBe('a{b:url("a/x y.png")}')
        expect(rebaseCssUrls('a{b:url( x.png )}', 'a/c.css')).toBe('a{b:url(a/x.png)}')
        // Only url() functions: not in a string, a comment or at the end of a longer name.
        const untouched =
          ".e::before{content:\"url(icon.svg)\"}.f::after{content:'a\\' url(x)'}" +
          '/* url(x.png) */.g{--my-url(x):1}[data-u="url(y)"]{b:myurl(z)}'
        expect(rebaseCssUrls(untouched, 'assets/m.css')).toBe(untouched)
        expect(rebaseCssUrls('.e{content:"url(x)";background:url(y.png)}', 'assets/m.css')).toBe(
          '.e{content:"url(x)";background:url(assets/y.png)}',
        )
        // An unclosed comment or string runs on; a string also ends at a newline.
        expect(rebaseCssUrls('a{b:"x\nc:url(y.png)}/* url(z)', 'a/m.css')).toBe(
          'a{b:"x\nc:url(a/y.png)}/* url(z)',
        )
        expect(rebaseCssUrls('a{b:url(x.png)}', 'index.css')).toBe('a{b:url(x.png)}')
        expect(rebaseCssUrls('a{b:url(  )}', 'assets/i.css')).toBe('a{b:url(  )}')
      })

      /** Runs the plugin's buildApp and starts the client watcher. */
      async function startWatch(build: ReturnType<typeof app>) {
        const builder = {
          environments: { client: { isBuilt: false } },
          build: async () => ({ on: () => {} }),
        }
        await build.plugin.buildApp.handler.call({}, builder)
        await (builder.build as (environment: { name: string }) => Promise<unknown>)({
          name: 'client',
        })
      }
    })
  })
})
