import { describe, expect, it } from 'vitest'

import * as binding from '../index.js'

// An unknown value was read as the default.
describe('string options with an unknown value', () => {
  const source = `import { Component } from '@angular/core';
@Component({ selector: 'a-a', template: '' }) export class A {}`

  it('are an error that names the option and its values', () => {
    for (const compile of [binding.transformAngularFileSync, binding.transformAngularFile]) {
      expect(() => compile(source, 'a.ts', { compilationMode: 'library' as 'partial' })).toThrow(
        "Expected one of 'full', 'partial', not 'library', on TransformOptions.compilationMode",
      )
    }
    expect(() =>
      binding.compileForHmrSync('', 'A', 'a.ts', [], { encapsulation: 'none' as 'None' }),
    ).toThrow(
      "Expected one of 'Emulated', 'None', 'ShadowDom', 'ExperimentalIsolatedShadowDom', not 'none', on TransformOptions.encapsulation",
    )
    expect(() =>
      binding.compileTemplate('', 'A', 'a.ts', { changeDetection: 'onPush' as 'OnPush' }),
    ).toThrow(
      "Expected one of 'OnPush', 'Eager', 'Default', not 'onPush', on TransformOptions.changeDetection",
    )
    for (const link of [binding.linkAngularPackageSync, binding.linkAngularPackage]) {
      expect(() =>
        link('', 'a.mjs', { unknownDeclarationVersionHandling: 'warning' as 'warn' }),
      ).toThrow(
        "Expected one of 'ignore', 'warn', 'error', not 'warning', on LinkOptions.unknownDeclarationVersionHandling",
      )
    }
  })

  it('accepts the documented ones, and no value', () => {
    const compile = (compilationMode?: 'full' | 'partial') =>
      binding.transformAngularFileSync(source, 'a.ts', { compilationMode }).code
    expect(compile('partial')).toContain('ɵɵngDeclareComponent')
    for (const code of [compile('full'), compile()]) expect(code).toContain('ɵɵdefineComponent')

    const styles = (encapsulation?: 'Emulated' | 'None' | 'ShadowDom') =>
      binding.compileForHmrSync('', 'A', 'a.ts', ['p { top: 0 }'], { encapsulation }).hmrModule
    expect(styles()).toContain('_ngcontent-%COMP%')
    expect(styles('Emulated')).toContain('_ngcontent-%COMP%')
    expect(styles('None')).not.toContain('_ngcontent')
    expect(styles('ShadowDom')).not.toContain('_ngcontent')
  })
})

// A caller whose file read gave `undefined` sees that in the error.
describe('a source that is not a string', () => {
  it('is an error that names the value', () => {
    const source = undefined as unknown as string
    for (const call of [
      () => binding.transformAngularFileSync(source, 'a.ts'),
      () => binding.transformAngularFile(source, 'a.ts'),
      () => binding.extractComponentUrls(source, 'a.ts'),
      () => binding.linkAngularPackage(source, 'a.mjs'),
      () => binding.optimizeAngularPackage(source, 'a.mjs', {}),
    ]) {
      expect(call).toThrow('Failed to convert JavaScript value `Undefined` into rust type `String`')
    }
  })
})
