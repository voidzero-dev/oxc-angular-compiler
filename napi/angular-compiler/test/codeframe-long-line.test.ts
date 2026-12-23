/**
 * A code frame does not repeat all of a very long line: it shows the part around the error.
 */
import { describe, expect, it } from 'vitest'

import { transformAngularFileSync } from '../index.js'

const component = (template: string) =>
  `import { Component } from '@angular/core'\n@Component({ selector: 'x', template: \`${template}\` })\nexport class X {}\n`

describe('the code frame of a long line', () => {
  it('has the part around the label', () => {
    const source = component(`${'<b>€</b>'.repeat(200)}<i [c]="d +"></i>${'<b></b>'.repeat(200)}`)
    const [error] = transformAngularFileSync(source, '/x/cut.ts', {}).errors
    // The position is the one in the file, in UTF-16 units.
    const column = source.split('\n')[1].indexOf('d +') + 1
    expect(error.helpMessage).toBe(`/x/cut.ts:2:${column}`)
    const lines = error.codeframe!.split('\n').slice(3)
    expect(lines[0]).toBe(`   ,-[/x/cut.ts:2:${column}]`)
    expect(lines[1]).toBe(" 1 | import { Component } from '@angular/core'")
    expect(lines[2]).toMatch(/^ 2 \| ….*<i \[c\]="d \+"><\/i>.*…$/)
    expect(lines[2].length).toBeLessThan(500)
    expect(lines[3].trim()).toMatch(/^: +\^\^\^$/)
    expect(lines[3].indexOf('^')).toBe(lines[2].indexOf('d +'))
    expect(lines[4]).toBe(' 3 | export class X {}')
    // The offsets are the ones in the file, in bytes.
    const [label] = error.labels
    expect(Buffer.from(source).subarray(label.start, label.end).toString()).toBe('d +')
  })

  it('takes about as much space for each of many errors', () => {
    const size = (n: number) => {
      const source = component('<b [c]="d +"></b>'.repeat(n))
      const { errors } = transformAngularFileSync(source, '/x/cut.ts', {})
      expect(errors).toHaveLength(n)
      return Math.max(...errors.map((error) => error.codeframe!.length))
    }
    // The column has up to two digits more.
    expect(size(1000)).toBeLessThanOrEqual(size(200) + 4)
  })
})
