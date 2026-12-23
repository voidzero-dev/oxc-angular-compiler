import { describe, it, expect } from 'vitest'

import {
  compileComponentHmrUpdate,
  compileComponentHmrUpdateSync,
  compileTemplate,
  linkAngularPackage,
  linkAngularPackageSync,
  transformAngularFile,
  transformAngularFileSync,
} from '../index.js'

// Deep templates and expressions used to overflow the calling thread's stack and
// kill the process. A call now compiles a deep one again on a thread with a large
// stack, and a template or expression nested deeper than the compiler's limit
// (2000 levels; ngc overflows below 1000) is reported with the error ngc reports
// when its stack overflows.

const RANGE_ERROR = 'RangeError: Maximum call stack size exceeded'

const source = `import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut { a: any; b: any }`

const resources = (template: string) => ({ templates: { './cut.html': template }, styles: {} })

const repeat = (s: string, n: number) => s.repeat(n)

/** Compiles (as deep as ngc compiles, and more). */
const compiles = {
  // The binding that killed the process.
  chain: `<p [title]="${Array(500).fill('a.b').join(' + ')}"></p>`,
  parens: `<p [title]="${repeat('(', 1500)}a${repeat(')', 1500)}"></p>`,
  elements: `${repeat('<div>', 1500)}x${repeat('</div>', 1500)}`,
  branches: `@if (a) {x}${repeat(' @else if (b) {x}', 1500)}`,
  conditionals: `<p [title]="${repeat('a ? ', 900)}b${repeat(' : c', 900)}"></p>`,
  powers: `<p [title]="${Array(1500).fill('a').join(' ** ')}"></p>`,
}

/** Too deep: reported. */
const tooDeep = {
  chain: `<p [title]="${Array(5_000).fill('a.b').join(' + ')}"></p>`,
  parens: `<p [title]="${repeat('(', 5_000)}a${repeat(')', 5_000)}"></p>`,
  elements: `${repeat('<div>', 5_000)}x${repeat('</div>', 5_000)}`,
  icus: `${repeat('{a, select, x {', 5_000)}y${repeat('}}', 5_000)}`,
  branches: `@if (a) {x}${repeat(' @else if (b) {x}', 5_000)}`,
  conditionals: `<p [title]="${repeat('a ? b : ', 300_000)}c"></p>`,
  nestedConditionals: `<p [title]="${repeat('a ? ', 50_000)}b${repeat(' : c', 50_000)}"></p>`,
  powers: `<p [title]="${Array(300_000).fill('a').join(' ** ')}"></p>`,
}

describe('deeply nested templates', () => {
  for (const [name, template] of Object.entries(compiles)) {
    it(`compiles ${name}`, async () => {
      const sync = transformAngularFileSync(source, '/x/cut.ts', {}, resources(template))
      expect(sync.errors).toEqual([])
      expect(sync.code).toContain('ɵɵdefineComponent')
      const async = await transformAngularFile(source, '/x/cut.ts', {}, resources(template))
      expect(async.code).toBe(sync.code)
    }, 60_000)
  }

  for (const [name, template] of Object.entries(tooDeep)) {
    it(`reports too deep ${name} from every entry point`, async () => {
      const messages = (r: { errors: { message: string }[] }) => r.errors.map((e) => e.message)
      expect(
        messages(transformAngularFileSync(source, '/x/cut.ts', {}, resources(template))),
      ).toEqual([RANGE_ERROR])
      expect(
        messages(await transformAngularFile(source, '/x/cut.ts', {}, resources(template))),
      ).toEqual([RANGE_ERROR])
      expect(messages(await compileTemplate(template, 'Cut', '/x/cut.ts', {}))).toEqual([
        RANGE_ERROR,
      ])
      expect(
        messages(
          compileComponentHmrUpdateSync(source, '/x/cut.ts', 'Cut', {}, resources(template)),
        ),
      ).toEqual([RANGE_ERROR])
      expect(
        messages(
          await compileComponentHmrUpdate(source, '/x/cut.ts', 'Cut', {}, resources(template)),
        ),
      ).toEqual([RANGE_ERROR])

      const partial = `import * as i0 from '@angular/core';
export class Cut {}
Cut.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: '14.0.0', version: '22.3.0', ngImport: i0, type: Cut, selector: 'x-cut', template: ${JSON.stringify(template)}, isInline: true });`
      for (const linked of [
        linkAngularPackageSync(partial, '/x/cut.mjs', {}),
        await linkAngularPackage(partial, '/x/cut.mjs', {}),
      ]) {
        expect(linked.errors).toHaveLength(1)
        expect(linked.errors[0].message).toContain(RANGE_ERROR)
      }
      // The slowest takes 23 s with a debug build of the compiler, and a
      // multiple of that on a busy machine.
    }, 300_000)
  }

  // ngc 22.3.0 reports these errors, and nothing else: it stops at them, before the
  // step that overflows on the deep part.
  const unexpectedSpan = expect.stringMatching(/^Unexpected closing tag "span"\. It may happen/)
  const deepTemplatesWithErrors = {
    beforeElements: [`<p></span></p>${repeat('<div>', 2_100)}x${repeat('</div>', 2_100)}`, 4],
    beforeBlocks: [`<p></span></p>${repeat('@if (a) {', 2_100)}x${repeat('}', 2_100)}`, 4],
    inside: [`${repeat('<div>', 2_100)}</span>x${repeat('</div>', 2_100)}`, 10_501],
    after: [`${repeat('<div>', 2_100)}x${repeat('</div>', 2_100)}<p></span></p>`, 23_105],
  } as const
  for (const [name, [template, column]] of Object.entries(deepTemplatesWithErrors)) {
    it(`reports the errors of a deep template: ${name}`, async () => {
      for (const result of [
        transformAngularFileSync(source, '/x/cut.ts', {}, resources(template)),
        await transformAngularFile(source, '/x/cut.ts', {}, resources(template)),
      ]) {
        expect(result.errors.map((e) => e.message)).toEqual([unexpectedSpan])
        expect(result.errors[0].codeframe).toContain(`cut.html:1:${column}`)
      }
    }, 60_000)
  }

  it('reports the errors in a @switch with too many cases', () => {
    const cases = Array.from({ length: 2_100 }, (_, i) => `@case (${i + 1}) {x}`).join('')
    // ngc: `cut.html:1:25`.
    const template = `@switch (a) {@case (0) {{{ a b }}}${cases}}`
    const result = transformAngularFileSync(source, '/x/cut.ts', {}, resources(template))
    expect(result.errors.map((e) => e.message)).toEqual([
      "Parser Error: Unexpected token 'b' at column 4 in [ a b ] in /x/cut.html@0:24",
    ])
    expect(result.errors[0].codeframe).toContain('cut.html:1:25')
  }, 60_000)
})
