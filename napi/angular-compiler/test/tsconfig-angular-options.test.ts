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

import { readAngularCompilerOptions, stripJsonc } from '../vite-plugin/utils/tsconfig.js'

const roots: string[] = []
afterAll(() => roots.forEach((root) => rmSync(root, { recursive: true, force: true })))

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

/** What ngtsc reads for `option` from `tsconfig`. */
async function ngtscOption(tsconfig: string, option: string): Promise<unknown> {
  const { readConfiguration } = await import('@angular/compiler-cli')
  return (readConfiguration(tsconfig).options as Record<string, unknown>)[option]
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

  it('returns undefined for a missing or unparsable tsconfig', () => {
    const root = tempRoot({ 'broken.json': '{ "angularCompilerOptions": ' })
    expect(readAngularCompilerOptions(join(root, 'missing.json'))).toBeUndefined()
    expect(readAngularCompilerOptions(join(root, 'broken.json'))).toBeUndefined()
  })

  it('skips a base that is missing or unparsable, as ngtsc does', async () => {
    const root = tempRoot({
      'broken.json': '{ "angularCompilerOptions": ',
      'tsconfig.json': {
        extends: ['./missing.json', './broken.json'],
        files: [],
        angularCompilerOptions: { strictTemplates: true },
      },
    })
    const tsconfig = join(root, 'tsconfig.json')
    expect(readAngularCompilerOptions(tsconfig)).toEqual({ strictTemplates: true })
    expect(await option(tsconfig, 'strictTemplates')).toBe(true)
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
      'node_modules/main/package.json': { name: 'main', main: 'configs/base.json' },
      'node_modules/main/configs/base.json': sip(true),
      'with-ext.json': { extends: '@org/tsconfig/angular.json', files: [] },
      'without-ext.json': { extends: '@org/tsconfig/angular', files: [] },
      'main.json': { extends: 'main', files: [] },
      // From a `node_modules` above the config's directory.
      'apps/web/tsconfig.json': { extends: '@org/tsconfig/angular', files: [] },
    })
    for (const name of [
      'with-ext.json',
      'without-ext.json',
      'main.json',
      'apps/web/tsconfig.json',
    ]) {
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

  it('reads the tsconfig.json of a directory', async () => {
    const root = tempRoot({ 'tsconfig.json': { files: [], ...sip(false) } })
    expect(await option(root)).toBe(false)
  })
})

describe('stripJsonc', () => {
  it('keeps strings, escapes and commas between values', () => {
    const text = '{"a": "x\\"//y", "b": [1, 2,], /* c */ "c": {"d": 1,},}'
    expect(JSON.parse(stripJsonc(text))).toEqual({ a: 'x"//y', b: [1, 2], c: { d: 1 } })
  })
})
