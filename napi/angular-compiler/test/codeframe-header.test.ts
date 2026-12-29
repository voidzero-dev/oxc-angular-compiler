import { describe, it, expect } from 'vitest'

import {
  compileTemplate,
  linkAngularPackageSync,
  transformAngularFile,
  transformAngularFileSync,
  transformForBrowser,
  transformForBrowserSync,
} from '../index.js'

// The code frame header `,-[file:L:C]` gives the same line and column as
// `helpMessage` and as ngc / tsc print them: the column counts UTF-16 units
// (not UTF-8 bytes), and U+2028 / U+2029 end a line. The expected values come
// from Angular 22.3.0 ngc and TypeScript 6.0.3.

/** Every header line of a code frame, trimmed. */
const headers = (codeframe: string | null | undefined) =>
  (codeframe ?? '')
    .split('\n')
    .filter((line) => /^\s*,-\[/.test(line))
    .map((line) => line.trim())

const componentFile = (template: string) =>
  "import { Component } from '@angular/core';\n// 😀😀\n" +
  `@Component({ selector: 'x-cut', template: \`${template}\` })\n` +
  'export class Cut { value = 1 }'

describe('code frame header position', () => {
  it('counts UTF-16 units before an inline template error (ngc: cut.ts(3,53))', async () => {
    const source = componentFile('😀😀<div>{{ a + }}</div>')
    for (const result of [
      transformAngularFileSync(source, '/x/cut.ts', {}),
      await transformAngularFile(source, '/x/cut.ts', {}),
    ]) {
      expect(result.errors).toHaveLength(1)
      const [error] = result.errors
      expect(error.helpMessage).toBe('/x/cut.ts:3:53')
      expect(headers(error.codeframe)).toEqual([',-[/x/cut.ts:3:53]'])
      // The snippet itself is not changed.
      expect(error.codeframe).toContain('😀😀<div>{{ a + }}</div>')
    }
  })

  it('counts UTF-16 units before an HTML error in an inline template (ngc: cut.ts(3,53))', () => {
    const [error] = transformAngularFileSync(
      componentFile('😀😀<div></span>'),
      '/x/cut.ts',
      {},
    ).errors
    expect(error.helpMessage).toBe('/x/cut.ts:3:53')
    expect(headers(error.codeframe)).toEqual([',-[/x/cut.ts:3:53]'])
  })

  it('ends a line at U+2028 before an inline template error (ngc: cut.ts(4,6))', () => {
    const result = transformAngularFileSync(
      componentFile('a\u2028b <i>{{ ) }}</i>'),
      '/x/cut.ts',
      {},
    )
    expect(result.errors).toHaveLength(1)
    const [error] = result.errors
    expect(error.helpMessage).toBe('/x/cut.ts:4:6')
    expect(headers(error.codeframe)).toEqual([',-[/x/cut.ts:4:6]'])
  })

  it('keeps an ASCII header as it was', () => {
    const [error] = transformAngularFileSync(
      componentFile('ab<div>{{ a + }}</div>'),
      '/x/cut.ts',
      {},
    ).errors
    expect(error.helpMessage).toBe('/x/cut.ts:3:51')
    expect(headers(error.codeframe)).toEqual([',-[/x/cut.ts:3:51]'])
  })

  it('compileTemplate counts UTF-16 units and U+2028 lines in the template', async () => {
    const emoji = await compileTemplate('😀😀<div>{{ a + }}</div>', 'Cut', '/x/cut.html', {})
    expect(emoji.errors).toHaveLength(1)
    expect(emoji.errors[0].helpMessage).toBe('/x/cut.html:1:10')
    expect(headers(emoji.errors[0].codeframe)).toEqual([',-[/x/cut.html:1:10]'])

    const ls = await compileTemplate('a\u2028b <i>{{ ) }}</i>', 'Cut', '/x/cut.html', {})
    expect(ls.errors).toHaveLength(1)
    expect(ls.errors[0].helpMessage).toBe('/x/cut.html:2:6')
    expect(headers(ls.errors[0].codeframe)).toEqual([',-[/x/cut.html:2:6]'])
  })

  it('transformForBrowser counts UTF-16 units (tsc: a.ts(1,25))', async () => {
    const source = "const s = '😀😀'; let = ;\n"
    for (const result of [
      transformForBrowserSync(source, '/x/a.ts'),
      await transformForBrowser(source, '/x/a.ts'),
    ]) {
      expect(result.errors).toHaveLength(1)
      expect(headers(result.errors[0].codeframe)).toEqual([',-[/x/a.ts:1:25]'])
      expect(result.errors[0].labels[0].start).toBe(24)
    }
  })

  it('fixes the header once when two labels sit on one line (tsc: a.ts(1,40))', () => {
    // The renderer prints 1:44 (bytes). A replace per label would turn it into
    // 1:40 for the primary label, then match 1:40 again for "Opened here"
    // (whose byte column is 40) and turn it into 1:36.
    const source = "'😀😀'; xxxxxxxxxxxxxxxxxxxxxxxxx;f(ab ;\n"
    const [error] = transformForBrowserSync(source, '/x/a.ts').errors
    expect(error.labels.map((label) => label.message)).toEqual([
      '`,` or `)` expected',
      'Opened here',
    ])
    expect(headers(error.codeframe)).toEqual([',-[/x/a.ts:1:40]'])
  })

  it('fixes every header of a frame with more than one context (tsc: a.ts(8,16))', () => {
    // The last line has emoji before the end of the file (no trailing newline),
    // so the second header is wrong (8:20) unless it is rewritten too.
    const source = "const s = '😀😀'; if (x) { const q = '😀';\n\n\n\n\n\n\nlet y = '😀😀';"
    const [error] = transformForBrowserSync(source, '/x/a.ts').errors
    expect(error.message).toBe('Expected `}` but found `EOF`')
    // 1:26 is the `{` ("Opened here"), 8:16 is the end of the file.
    expect(headers(error.codeframe)).toEqual([',-[/x/a.ts:1:26]', ',-[/x/a.ts:8:16]'])
  })

  it('does not count the BOM of a .ts file, like helpMessage (ngc: x.ts(1,86))', () => {
    const body =
      "import { Component } from '@angular/core'; " +
      "@Component({ selector: 'x', template: '<p>{{ a + }}</p>' }) export class X {}"
    for (const source of [body, '\uFEFF' + body]) {
      const [error] = transformAngularFileSync(source, '/x/x.ts', {}).errors
      expect(error.helpMessage).toBe('/x/x.ts:1:86')
      expect(headers(error.codeframe)).toEqual([',-[/x/x.ts:1:86]'])
    }
  })

  it('keeps a Windows path with `:` in the header (tsc: a.ts(1,25))', () => {
    const [error] = transformForBrowserSync("const s = '😀😀'; let = ;\n", 'C:\\x\\a.ts').errors
    expect(headers(error.codeframe)).toEqual([',-[C:\\x\\a.ts:1:25]'])
  })
})

describe('label offsets', () => {
  // Of one, two, three and four UTF-8 bytes; the last is two UTF-16 units.
  for (const before of ['', 'a', 'é', '漢\u2028', '😀é😀', '\ud800']) {
    it(`index the source string after ${JSON.stringify(before)}`, async () => {
      const source =
        `\uFEFFimport { Component, Pipe } from '@angular/core';\n// ${before}\n` +
        `@Component({ selector: '${before}', template: 1 })\nexport class A {}\n` +
        `/* ${before} */ @Pipe({ name: 'é😀', pure: 2 }) export class P {}\n`
      for (const { errors } of [
        transformAngularFileSync(source, '/x/a.ts', {}),
        await transformAngularFile(source, '/x/a.ts', {}),
      ]) {
        const labelled = errors.map(({ labels }) =>
          labels.map(({ start, end }) => source.slice(start, end)),
        )
        expect(labelled).toEqual([['1'], ['2']])
      }
    })
  }

  it('index the source of a linked package and a template', async () => {
    const linked =
      "/* é😀 */ import * as i0 from '@angular/core';\ni0.ɵɵngDeclareComponent({ a: 1 });"
    const [linkError] = linkAngularPackageSync(linked, '/x/a.mjs').errors
    const { start, end } = linkError.labels[0]
    expect(linked.slice(start, end)).toBe('{ a: 1 }')

    const template = 'é😀<b (x)="a +"></b>'
    const [templateError] = (await compileTemplate(template, 'Cut', '/x/cut.html', {})).errors
    const [label] = templateError.labels
    expect(template.slice(label.start, label.end)).toBe('a +')
  })
})
