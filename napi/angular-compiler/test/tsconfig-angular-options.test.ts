/**
 * `readAngularCompilerOptions` reads a tsconfig's `angularCompilerOptions`
 * across its `extends` chain the way ngtsc's `readConfiguration` does. Each
 * case is also checked against `readConfiguration` from
 * `@angular/compiler-cli` itself.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { afterAll, describe, expect, it } from 'vitest'

import { angularOptionErrors } from '../vite-plugin/utils/angular-options.js'
import { readAngularCompilerOptions, stripJsonc } from '../vite-plugin/utils/tsconfig.js'

const roots: string[] = []
afterAll(() =>
  roots.forEach((root) => rmSync(root, { recursive: true, force: true, maxRetries: 5 })),
)

/** A temp dir holding `files` (path -> contents; objects are written as JSON). */
function tempRoot(files: Record<string, string | object>): string {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'oxc-angular-tsconfig-')))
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

/**
 * What ngtsc reads for `option` from `tsconfig`, which it must accept: a
 * config ngtsc reports errors for fails the build whatever the value.
 */
async function ngtscOption(tsconfig: string, option: string): Promise<unknown> {
  const { readConfiguration } = await import('@angular/compiler-cli')
  const { options, errors } = readConfiguration(tsconfig)
  // TS18002: the test configs list no files.
  const messages = errors
    .filter((error) => error.code !== 18002)
    .map((error) =>
      typeof error.messageText === 'string' ? error.messageText : error.messageText.messageText,
    )
  expect(messages, `ngtsc accepts ${tsconfig}`).toEqual([])
  return (options as Record<string, unknown>)[option]
}

/** Our value of `option`, checked against ngtsc's. */
async function option(tsconfig: string, option = 'strictInjectionParameters') {
  const ours = readAngularCompilerOptions(tsconfig)?.[option]
  expect(ours, `ngtsc reads ${option} from ${tsconfig} the same way`).toEqual(
    await ngtscOption(tsconfig, option),
  )
  return ours
}

const sip = (value: boolean) => ({ angularCompilerOptions: { strictInjectionParameters: value } })

describe('readAngularCompilerOptions', () => {
  it('reads the options of a tsconfig without extends', async () => {
    const root = tempRoot({ 'tsconfig.json': { files: [], ...sip(true) } })
    expect(await option(join(root, 'tsconfig.json'))).toBe(true)
  })

  it('inherits the options of the config it extends', async () => {
    const root = tempRoot({
      'tsconfig.json': { files: [], ...sip(true) },
      'tsconfig.app.json': { extends: './tsconfig.json', files: [] },
    })
    expect(await option(join(root, 'tsconfig.app.json'))).toBe(true)
  })

  it('lets a config override what it extends, key by key', async () => {
    const root = tempRoot({
      'tsconfig.json': {
        files: [],
        angularCompilerOptions: { strictInjectionParameters: true, strictTemplates: true },
      },
      'tsconfig.app.json': { extends: './tsconfig.json', files: [], ...sip(false) },
    })
    const tsconfig = join(root, 'tsconfig.app.json')
    expect(await option(tsconfig)).toBe(false)
    expect(await option(tsconfig, 'strictTemplates')).toBe(true)
  })

  it('follows a chain of extends', async () => {
    const root = tempRoot({
      'configs/base.json': { files: [], ...sip(true) },
      'configs/mid.json': { extends: './base.json', files: [] },
      'tsconfig.json': { extends: './configs/mid', files: [] },
    })
    expect(await option(join(root, 'tsconfig.json'))).toBe(true)
  })

  it('lets a later config in an extends array override an earlier one', async () => {
    const root = tempRoot({
      'a.json': { files: [], ...sip(true) },
      'b.json': { files: [], ...sip(false) },
      'ab.json': { extends: ['./a.json', './b.json'], files: [] },
      'ba.json': { extends: ['./b.json', './a.json'], files: [] },
    })
    expect(await option(join(root, 'ab.json'))).toBe(false)
    expect(await option(join(root, 'ba.json'))).toBe(true)
  })

  it('reads JSON with comments and trailing commas', async () => {
    const root = tempRoot({
      'tsconfig.base.json': `{
        // The CLI's base config.
        "files": [],
        /* "strictInjectionParameters": false, */
        "angularCompilerOptions": {
          "strictInjectionParameters": true, // as ng new
          "i18nNote": "a // in a string, /* too */",
        },
      }`,
      'tsconfig.json': `﻿{ "extends": "./tsconfig.base.json", "files": [], }`,
    })
    const tsconfig = join(root, 'tsconfig.json')
    expect(await option(tsconfig)).toBe(true)
    expect(await option(tsconfig, 'i18nNote')).toBe('a // in a string, /* too */')
  })

  it('reads what TypeScript accepts but JSON.parse rejects', async () => {
    const root = tempRoot({
      // A tab inside a string, an escaped single quote and a hex number:
      // TypeScript's config parser (which ngtsc uses) reads them, JSON.parse
      // does not.
      'a.json': '{ "files": [], "angularCompilerOptions": { "strictInjectionParameters": true } }',
      'b.json':
        '{ "files": [], "compilerOptions": { "baseUrl": "./src\t" }, ' +
        '"angularCompilerOptions": { "strictInjectionParameters": false, "x": "a\\\'b", "n": 0x1 } }',
      'tsconfig.json': '{ "files": [], "extends": ["./a.json", "./b.json"] }',
    })
    const tsconfig = join(root, 'tsconfig.json')
    expect(await option(tsconfig)).toBe(false)
    expect(await option(tsconfig, 'x')).toBe("a'b")
    expect(await option(tsconfig, 'n')).toBe(1)
  })

  it('returns undefined for a missing or unparsable tsconfig', () => {
    const root = tempRoot({ 'broken.json': '{ "angularCompilerOptions": ' })
    expect(readAngularCompilerOptions(join(root, 'missing.json'))).toBeUndefined()
    expect(readAngularCompilerOptions(join(root, 'broken.json'))).toBeUndefined()
  })

  it('skips a base that is missing or unparsable', () => {
    // ngtsc skips them too, but reports errors and fails the build.
    const root = tempRoot({
      'broken.json': '{ "angularCompilerOptions": ',
      'tsconfig.json': {
        extends: ['./missing.json', './broken.json'],
        files: [],
        angularCompilerOptions: { strictTemplates: true },
      },
    })
    expect(readAngularCompilerOptions(join(root, 'tsconfig.json'))).toEqual({
      strictTemplates: true,
    })
  })

  it('does not loop on a config that extends itself', () => {
    const root = tempRoot({
      'a.json': { extends: './b.json', files: [], ...sip(true) },
      'b.json': { extends: './a.json', files: [] },
    })
    expect(readAngularCompilerOptions(join(root, 'a.json'))).toEqual({
      strictInjectionParameters: true,
    })
  })

  it('resolves a config from a package', async () => {
    const root = tempRoot({
      'node_modules/@org/tsconfig/package.json': { name: '@org/tsconfig' },
      'node_modules/@org/tsconfig/angular.json': sip(true),
      'with-ext.json': { extends: '@org/tsconfig/angular.json', files: [] },
      'without-ext.json': { extends: '@org/tsconfig/angular', files: [] },
      // From a `node_modules` above the config's directory.
      'apps/web/tsconfig.json': { extends: '@org/tsconfig/angular', files: [] },
    })
    for (const name of ['with-ext.json', 'without-ext.json', 'apps/web/tsconfig.json']) {
      expect(await option(join(root, name))).toBe(true)
    }
  })

  it("does not read a package's exports, like ngtsc", async () => {
    const root = tempRoot({
      'node_modules/exported/package.json': {
        name: 'exported',
        exports: { './base': './configs/base.json', './root': './root.json' },
      },
      'node_modules/exported/configs/base.json': sip(true),
      'node_modules/exported/root.json': sip(false),
      'mapped.json': { extends: 'exported/base', files: [] },
      'literal.json': { extends: 'exported/root', files: [] },
    })
    expect(await option(join(root, 'mapped.json'))).toBeUndefined()
    // The file at that path, whatever `exports` maps it to.
    expect(await option(join(root, 'literal.json'))).toBe(false)
  })

  it('does not resolve a bare package name through package.json, like ngtsc', async () => {
    // tsc reads the package's `tsconfig` field (or `tsconfig.json`) here;
    // ngtsc does not, and finds no angularCompilerOptions.
    const root = tempRoot({
      'node_modules/field/package.json': { name: 'field', tsconfig: 'base.json' },
      'node_modules/field/base.json': sip(true),
      'node_modules/plain/package.json': { name: 'plain' },
      'node_modules/plain/tsconfig.json': sip(true),
      'field.json': { extends: 'field', files: [] },
      'plain.json': { extends: 'plain', files: [] },
    })
    expect(await option(join(root, 'field.json'))).toBeUndefined()
    expect(await option(join(root, 'plain.json'))).toBeUndefined()
  })

  it('takes a .js module over a .json file of the same name, like ngtsc', async () => {
    // ngtsc resolves `mypkg/sub` as a module and finds sub.js, which it
    // cannot parse, so it skips the base.
    const root = tempRoot({
      'node_modules/mypkg/package.json': { name: 'mypkg' },
      'node_modules/mypkg/sub.js': 'module.exports = {}',
      'node_modules/mypkg/sub.json': sip(true),
      'tsconfig.json': { extends: 'mypkg/sub', files: [] },
    })
    expect(await option(join(root, 'tsconfig.json'))).toBeUndefined()
  })

  it("resolves a base's own extends the way TypeScript does", async () => {
    // ngtsc reuses TypeScript's resolution of each base's `extends`, which
    // reads `exports`, the package.json `tsconfig` field and
    // `<pkg>/tsconfig.json`.
    const root = tempRoot({
      'node_modules/@org/cfg/package.json': {
        name: '@org/cfg',
        exports: {
          './strict': './configs/strict.json',
          './loose/*': { import: './esm/*.json', require: './configs/loose-*.json' },
        },
      },
      'node_modules/@org/cfg/configs/strict.json': sip(true),
      'node_modules/@org/cfg/configs/loose-app.json': sip(false),
      'node_modules/field/package.json': { name: 'field', tsconfig: './base.json' },
      'node_modules/field/base.json': sip(true),
      'node_modules/plain/package.json': { name: 'plain' },
      'node_modules/plain/tsconfig.json': sip(true),
      'bases/exports.json': { extends: '@org/cfg/strict' },
      'bases/pattern.json': { extends: '@org/cfg/loose/app' },
      'bases/field.json': { extends: 'field' },
      'bases/plain.json': { extends: 'plain' },
      'exports.json': { extends: './bases/exports.json', files: [] },
      'pattern.json': { extends: './bases/pattern', files: [] },
      'field.json': { extends: './bases/field.json', files: [] },
      'plain.json': { extends: './bases/plain.json', files: [] },
      // Deeper: TypeScript resolves every base it reaches.
      'deep.json': { extends: './bases/deep.json', files: [] },
      'bases/deep.json': { extends: 'field' },
    })
    expect(await option(join(root, 'exports.json'))).toBe(true)
    expect(await option(join(root, 'pattern.json'))).toBe(false)
    expect(await option(join(root, 'field.json'))).toBe(true)
    expect(await option(join(root, 'plain.json'))).toBe(true)
    expect(await option(join(root, 'deep.json'))).toBe(true)
  })

  it('resolves the bases of a package config the way TypeScript does', async () => {
    // The tsconfig's own `extends` goes through ngtsc's resolver (no
    // `exports`), the package config's through TypeScript's.
    const root = tempRoot({
      'node_modules/@org/cfg/package.json': { name: '@org/cfg' },
      'node_modules/@org/cfg/strict.json': { extends: '@org/base/strict' },
      'node_modules/@org/base/package.json': {
        name: '@org/base',
        exports: { './strict': './configs/strict.json' },
      },
      'node_modules/@org/base/configs/strict.json': sip(true),
      'tsconfig.json': { extends: '@org/cfg/strict.json', files: [] },
    })
    expect(await option(join(root, 'tsconfig.json'))).toBe(true)
  })

  it('reads the tsconfig.json of a directory', async () => {
    const root = tempRoot({ 'tsconfig.json': { files: [], ...sip(false) } })
    expect(await option(root)).toBe(false)
  })

  it('loads TypeScript only for a tsconfig that needs its parser', () => {
    // Loading it takes some 200 ms, at every start.
    const calls = '__oxcTypescriptReads'
    const root = tempRoot({
      'node_modules/typescript/package.json': { name: 'typescript', main: './index.js' },
      'tsconfig.json': { extends: './base.json', files: [] },
    })
    writeFileSync(
      join(root, 'node_modules/typescript/index.js'),
      `globalThis.${calls} = []
exports.parseConfigFileTextToJson = (file) => {
  globalThis.${calls}.push(file)
  return { config: { angularCompilerOptions: { strictInjectionParameters: false } } }
}`,
    )
    const base = join(root, 'base.json')
    const read = () =>
      readAngularCompilerOptions(join(root, 'tsconfig.json'))?.strictInjectionParameters
    const loaded = () => (globalThis as Record<string, unknown>)[calls]

    writeFileSync(
      base,
      '\uFEFF// A comment\n{ "angularCompilerOptions": { "strictInjectionParameters": true, }, }',
    )
    expect(read()).toBe(true)
    expect(loaded()).toBeUndefined()

    // `JSON.parse` takes no tab in a string.
    writeFileSync(base, '{ "display": "a\tb" }')
    expect(read()).toBe(false)
    expect(loaded()).toContain(base)
    delete (globalThis as Record<string, unknown>)[calls]
  })
})

describe('stripJsonc', () => {
  it('keeps strings, escapes and commas between values', () => {
    const text = '{"a": "x\\"//y", "b": [1, 2,], /* c */ "c": {"d": 1,},}'
    expect(JSON.parse(stripJsonc(text))).toEqual({ a: 'x"//y', b: [1, 2], c: { d: 1 } })
  })

  it.each(['{,}', '{"a": [,]}', '{"a": 1,,}', '{"a": 1} /* open'])(
    'keeps what TypeScript reports: %s',
    (text) => {
      expect(() => JSON.parse(stripJsonc(text)) as unknown).toThrow()
    },
  )
})

/** ngtsc's own errors for `options`, as `angularOptionErrors` writes them. */
async function ngtscOptionErrors(options: Record<string, unknown>) {
  const { createCompilerHost, NgtscProgram } = await import('@angular/compiler-cli')
  const compilerOptions = { ...options, noLib: true, types: [], experimentalDecorators: true }
  const host = createCompilerHost({ options: compilerOptions })
  const program = new NgtscProgram([], compilerOptions, host)
  const errors = program.getNgOptionDiagnostics().map(({ code, messageText }) => ({
    code: `NG${String(-code).replace(/^99/, '')}`,
    message: messageText as string,
  }))
  try {
    program.getNgSemanticDiagnostics()
  } catch (error) {
    return [...errors, { message: (error as Error).message }]
  }
  return errors
}

describe('angularOptionErrors', () => {
  it.each([
    [{}, []],
    [{ strictTemplates: false }, []],
    [{ extendedDiagnostics: {} }, []],
    [{ extendedDiagnostics: { checks: {} }, strictTemplates: false }, ['NG4003']],
    [{ extendedDiagnostics: { defaultCategory: 'nope' } }, ['NG4004']],
    [
      { extendedDiagnostics: { defaultCategory: 'suppress', checks: { nope: 'error' } } },
      ['NG4005'],
    ],
    [{ extendedDiagnostics: { checks: { invalidBananaInBox: 'off' } } }, ['NG4004']],
    [
      { extendedDiagnostics: { checks: { a: 'b' }, defaultCategory: 'c' }, strictTemplates: false },
      ['NG4003', 'NG4004', 'NG4005', 'NG4004'],
    ],
    [{ supportJitMode: false }, []],
    [{ supportJitMode: false, forbidOrphanComponents: true }, [undefined]],
    [{ supportJitMode: false, supportTestBed: false, compilationMode: 'partial' }, [undefined]],
    [{ supportJitMode: false, compilationMode: 'partial' }, [undefined]],
  ])('reports what ngtsc does: %j', async (options, codes) => {
    const errors = angularOptionErrors(options)
    expect(errors.map(({ code }) => code)).toEqual(codes)
    expect(errors).toEqual(await ngtscOptionErrors(options))
  })

  it('knows the checks and options of older Angular versions', () => {
    const check = (name: string, major: number, minor: number) =>
      angularOptionErrors(
        { extendedDiagnostics: { checks: { [name]: 'error' } } },
        { major, minor, patch: 0 },
      ).map(({ code }) => code)
    expect(check('uninvokedFunctionInTextInterpolation', 20, 1)).toEqual(['NG4005'])
    expect(check('uninvokedFunctionInTextInterpolation', 20, 2)).toEqual([])
    expect(check('invalidBananaInBox', 19, 0)).toEqual([])
    expect(check('nope', 22, 3)).toEqual(['NG4005'])
    // Maybe a check of that version.
    expect(check('nope', 22, 4)).toEqual([])

    const options = { fullTemplateTypeCheck: false, strictTemplates: true }
    expect(angularOptionErrors(options, { major: 21, minor: 2, patch: 0 })).toMatchObject([
      { code: 'NG4002' },
    ])
    expect(angularOptionErrors(options)).toEqual([])
  })
})
