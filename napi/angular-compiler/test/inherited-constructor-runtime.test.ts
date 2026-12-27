/**
 * `useDefineForClassFields: false` and a class that inherits its constructor,
 * with the real `@angular/core` and `@angular/compiler`.
 *
 * The lowered fields need a constructor. Angular's runtime compiler knows one
 * that only passes its arguments on by the text `tsc` writes
 * (`constructor() { super(...arguments);`), and takes the dependencies of the
 * base class then. For any other text the base class gets `undefined`.
 */
import '@angular/compiler'
import { mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

import * as core from '@angular/core'
import { transformWithOxc } from 'vite'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

import { transformAngularFileSync, type TransformOptions } from '../index.js'

const TMP = join(fileURLToPath(new URL('.', import.meta.url)), '.inherited-constructor-runtime-tmp')
let nextFile = 0

beforeAll(() => mkdirSync(TMP, { recursive: true }))
afterAll(() => rmSync(TMP, { recursive: true, force: true, maxRetries: 5 }))

const SOURCE = `
  import { Directive, Injectable } from '@angular/core';
  @Injectable() export class Http { name = 'http'; }
  @Injectable() export class Base { constructor(readonly http: Http) {} }
  @Injectable() export class Users extends Base { users = [this.http?.name]; }
  @Directive({ selector: '[d]' }) export class BaseDir { constructor(readonly http: Http) {} }
  export class Middle extends BaseDir { names = [this.http?.name]; }
  @Directive({ selector: '[e]' }) export class Dir extends Middle { more = [this.http?.name]; }
`

/** Compiles `source`, strips its types as Vite does, and loads it. */
async function load(source: string, options: TransformOptions): Promise<Record<string, any>> {
  const result = transformAngularFileSync(source, '/x/a.ts', {
    useDefineForClassFields: false,
    importHelpers: false,
    ...options,
  })
  expect(result.errors).toEqual([])
  const { code } = await transformWithOxc(result.code, '/x/a.ts', {
    tsconfig: false,
    typescript: { removeClassFieldsWithoutInitializer: true },
    assumptions: { setPublicClassFields: true },
  })
  const file = join(TMP, `module-${nextFile++}.mjs`)
  writeFileSync(file, code)
  return import(/* @vite-ignore */ pathToFileURL(file).href)
}

describe('an inherited constructor with useDefineForClassFields: false', () => {
  it('gets the dependencies of the base class in JIT mode', async () => {
    const m = await load(SOURCE, { jit: true })
    const injector = core.Injector.create({ providers: [m.Http, m.Users, m.Dir] })
    expect(injector.get(m.Users)).toMatchObject({ users: ['http'] })
    expect(injector.get(m.Dir)).toMatchObject({ names: ['http'], more: ['http'] })
  })

  it('gets them for a class with jit: true in AOT output', async () => {
    const source = SOURCE.replace("{ selector: '[e]' }", "{ selector: '[e]', jit: true }")
    const m = await load(source, {})
    expect(source).toContain('jit: true')
    const injector = core.Injector.create({ providers: [m.Http, m.Users, m.Dir] })
    expect(injector.get(m.Dir)).toMatchObject({ names: ['http'], more: ['http'] })
  })

  it('gets them for an AOT class that is compiled again, as by TestBed.overrideDirective', async () => {
    const m = await load(SOURCE, {})
    core.ɵcompileDirective(m.Dir, { selector: '[f]' })
    expect(m.Dir.ɵdir.selectors).toEqual([['', 'f', '']])
    const injector = core.Injector.create({ providers: [m.Http] })
    const dir = core.runInInjectionContext(injector, () => m.Dir.ɵfac())
    expect(dir).toMatchObject({ names: ['http'], more: ['http'] })
  })

  // Another package's dependency injection reads `design:paramtypes` through the prototypes: a list
  // of the derived class would hide the one of the base class. TypeScript writes none.
  it.each([
    ['a file without Angular classes', ''],
    ['an AOT file', `@Injectable() export class Other {}`],
  ])('gives a class of another package no metadata in %s', async (_, angular) => {
    const compilerOptions = {
      target: 'ES2022',
      useDefineForClassFields: false,
      experimentalDecorators: true,
      emitDecoratorMetadata: true,
    }
    const tsconfigPath = join(TMP, 'tsconfig.json')
    writeFileSync(tsconfigPath, JSON.stringify({ compilerOptions }))
    const source = `
      import { Injectable } from '@angular/core';
      import { Service } from 'di';
      import { Http } from './http';
      ${angular}
      @Service() export class Base { constructor(readonly http: Http) {} }
      @Service() export class Users extends Base { users = [this.http?.name]; }
    `
    const file = join(TMP, 'a.ts')
    const result = transformAngularFileSync(source, file, {
      tsconfigPath,
      resolveImportedValues: true,
    })
    expect(result.errors).toEqual([])
    const { code } = await transformWithOxc(result.code, file, {
      tsconfig: false,
      decorator: { legacy: true, emitDecoratorMetadata: true },
      typescript: { removeClassFieldsWithoutInitializer: true },
      assumptions: { setPublicClassFields: true },
    })
    expect(code).toContain('super(')
    expect(code.match(/design:paramtypes.*/g)).toEqual([
      expect.stringMatching(/^design:paramtypes", \[.*Http/),
    ])
  })
})
