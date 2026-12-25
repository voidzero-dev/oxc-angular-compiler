import type { Plugin, PluginOption } from 'vite'
import { describe, expect, it } from 'vitest'

import { transformAngularFile } from '../index.js'
import { angular } from '../vite-plugin/index.js'
import type { PluginOptions } from '../vite-plugin/index.js'

// ngtsc gives this one the category Warning, and `ng build` prints it and goes on.
const MODULE_ID = `
import { NgModule } from '@angular/core';
declare const module: { id: string };
@NgModule({ id: module.id }) export class M {}
`
const MODULE_ID_WARNING =
  "Using 'module.id' for NgModule.id is a common anti-pattern that is ignored by the Angular compiler." +
  ' Find more at https://angular.dev/errors/NG6100'

// Nothing says what an import from a missing file is.
const UNREADABLE = `
import { Component } from '@angular/core';
import { DIRECTIVES } from './missing';
@Component({ selector: 'a-a', template: '', imports: [DIRECTIVES] }) export class A {}
`
const UNREADABLE_WARNING = "Could not read what 'DIRECTIVES' in '@Component.imports' of 'A' is."

/** What the plugin reports for a file, and what it compiles it to. */
async function compile(options: PluginOptions, source: string) {
  const plugin = (angular(options) as PluginOption[]).find(
    (candidate): candidate is Plugin =>
      !!candidate && 'name' in candidate && candidate.name === '@oxc-angular/vite',
  )!
  if (typeof plugin.transform !== 'object') throw new Error('Expected a transform handler')
  const errors: string[] = []
  const warnings: string[] = []
  const context = {
    error: ({ message }: { message: string }) => void errors.push(message),
    warn: ({ message }: { message: string }) => void warnings.push(message),
  }
  const result = await plugin.transform.handler.call(context as any, source, 'a.ts')
  return { code: (result as { code: string }).code, errors, warnings }
}

describe('compile warnings', () => {
  it.each([
    ['full', MODULE_ID, MODULE_ID_WARNING],
    ['partial', MODULE_ID, MODULE_ID_WARNING],
    ['partial', UNREADABLE, UNREADABLE_WARNING],
  ] as const)('are not errors: %s mode', async (compilationMode, source, message) => {
    const result = await transformAngularFile(source, 'a.ts', {
      compilationMode,
      resolveImportedValues: true,
    })
    expect(result.errors).toEqual([])
    expect(result.warnings.map((warning) => [warning.severity, warning.message])).toEqual([
      ['Warning', message],
    ])

    const { code, errors, warnings } = await compile({ compilationMode }, source)
    expect(errors).toEqual([])
    expect(warnings).toEqual([expect.stringContaining(message)])
    expect(code).toContain('ɵfac')
  })

  it('come next to the errors', async () => {
    const source = `${MODULE_ID}@NgModule({ imports: [1] }) export class N {}`
    const result = await transformAngularFile(source, 'a.ts')
    expect(result.warnings.map((warning) => warning.message)).toEqual([MODULE_ID_WARNING])
    expect(result.errors).toHaveLength(1)
    expect(result.errors[0].severity).toBe('Error')
  })
})
