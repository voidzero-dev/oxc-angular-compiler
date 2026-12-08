/**
 * JIT mode loads `@angular/compiler` before any app code, as the Angular CLI
 * does for `aot: false` (it puts the compiler first in the polyfills).
 *
 * Every app module starts with an import of `JIT_COMPILER_MODULE`, which loads
 * the compiler. ESM runs a module's imports in source order, so the compiler
 * runs before the other imports of the entry and of any module the transform
 * sees first: a partial declaration (`ɵɵngDeclare*`, a library that is not
 * linked) calls the compiler when its module runs.
 */

export const JIT_COMPILER_MODULE = 'virtual:@oxc-angular/jit-compiler'
export const RESOLVED_JIT_COMPILER_MODULE = `\0${JIT_COMPILER_MODULE}`

const IMPORT_LINE = `import '${JIT_COMPILER_MODULE}';`

/** A whole line holding one directive (`'use strict'`, `"use client";`). */
const DIRECTIVE_LINE = /^[ \t]*(?:'[^'\\\r\n]*'|"[^"\\\r\n]*")[ \t]*(;?)[ \t]*\r?$/
/** A blank line, or one holding only a `//` or a one-line `/* *\/` comment. */
const BLANK_OR_COMMENT_LINE = /^[ \t]*(?:\/\/.*|\/\*.*?\*\/[ \t]*)?\r?$/
/** A line that opens a `/*` comment that goes on to the next line. */
const COMMENT_START_LINE = /^[ \t]*\/\*(?:(?!\*\/).)*$/
/** A line that would continue an expression on the line before it. */
const CONTINUATION_LINE = /^[ \t]*(?:[([`+\-*%,.?:=<>&|^!~]|\/(?![/*]))/

/**
 * Where the import goes: the line index and the offset of its start.
 *
 * - After a shebang, which must stay the first line.
 * - After the leading comments and directive prologue, when each takes whole
 *   lines: file pragmas (`@jsxImportSource`), which the TS/JSX transform reads
 *   only before the first statement, keep working, and `'use strict'` /
 *   `'use client'` stay directives. A directive without `;` counts only when
 *   the next line cannot continue it. A line where code follows a comment
 *   ends the scan, so the import never lands inside a comment; anything after
 *   that point stays after the import (a directive there becomes a statement
 *   without effect, as modules are always strict).
 */
function insertionPoint(code: string): { line: number; offset: number } {
  const lineEnd = (from: number) => {
    const newline = code.indexOf('\n', from)
    return newline === -1 ? code.length : newline + 1
  }
  let line = 0
  let offset = 0
  if (code.startsWith('#!')) {
    line = 1
    offset = lineEnd(0)
  }
  let inComment = false
  for (let start = offset, index = line; start < code.length; index++) {
    const end = lineEnd(start)
    const text = code.slice(start, end).replace(/\n$/, '')
    if (inComment) {
      const close = text.indexOf('*/')
      if (close !== -1) {
        // Code after the comment's end: the import goes before the comment.
        if (!BLANK_OR_COMMENT_LINE.test(text.slice(close + 2))) break
        inComment = false
        line = index + 1
        offset = end
      }
      start = end
      continue
    }
    const directive = DIRECTIVE_LINE.exec(text)
    if (directive) {
      if (!directive[1]) {
        // `'a'\n+ b` is one expression, not a directive.
        let next = end
        while (
          next < code.length &&
          BLANK_OR_COMMENT_LINE.test(code.slice(next, lineEnd(next)).replace(/\n$/, ''))
        ) {
          next = lineEnd(next)
        }
        if (CONTINUATION_LINE.test(code.slice(next, lineEnd(next)))) break
      }
    } else if (COMMENT_START_LINE.test(text)) {
      inComment = true
      start = end
      continue
    } else if (!BLANK_OR_COMMENT_LINE.test(text)) {
      break
    }
    line = index + 1
    offset = end
    start = end
  }
  return { line, offset }
}

interface SourceMapJson {
  mappings: string
  [key: string]: unknown
}

/**
 * `code` with the import of `JIT_COMPILER_MODULE` on a line of its own, and
 * `map` (the map from the transform's input to `code`, as JSON) shifted for
 * that line: one empty generated line in its mappings. Every other position
 * keeps its mapping (a mapping's source fields are relative to the one
 * before, so an empty line changes none of them).
 */
export function prependJitCompilerImport(
  code: string,
  map: string | null | undefined,
): { code: string; map: string | null } {
  const { line, offset } = insertionPoint(code)
  // A file that ends on its shebang or directive line, with no newline.
  const before = offset === code.length && code.length > 0 && !code.endsWith('\n') ? '\n' : ''
  const newCode = `${code.slice(0, offset)}${before}${IMPORT_LINE}\n${code.slice(offset)}`
  if (!map) return { code: newCode, map: null }
  const json = JSON.parse(map) as SourceMapJson
  const lines = json.mappings.split(';')
  while (lines.length < line) lines.push('')
  lines.splice(line, 0, '')
  json.mappings = lines.join(';')
  return { code: newCode, map: JSON.stringify(json) }
}

const BASE64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

function vlq(value: number): string {
  let rest = value < 0 ? (-value << 1) | 1 : value << 1
  let out = ''
  do {
    let digit = rest & 31
    rest >>>= 5
    if (rest > 0) digit |= 32
    out += BASE64[digit]
  } while (rest > 0)
  return out
}

function isWordChar(char: number): boolean {
  return (
    (char >= 48 && char <= 57) || // 0-9
    (char >= 65 && char <= 90) || // A-Z
    (char >= 97 && char <= 122) || // a-z
    char === 95 // _
  )
}

/**
 * The map of a transform that leaves `code` as it is, as JSON: what Vite's
 * `getCombinedSourcemap()` gives when no plugin changed the code yet
 * (MagicString's `hires: 'boundary'`: a segment at each word start and each
 * other character).
 *
 * `getCombinedSourcemap()` itself cannot be returned: it maps to the original
 * file, while a transform's map must map to the code the transform got.
 * Vite and Rolldown combine it with the maps of the plugins before, which
 * then count twice.
 */
export function identitySourceMap(code: string, source: string): string {
  let mappings = ''
  let line = 0
  let column = 0
  let previousColumn = 0
  let previousSourceLine = 0
  let previousSourceColumn = 0
  let lineStart = true
  let inWord = false
  for (let i = 0; i < code.length; i++) {
    const char = code.charCodeAt(i)
    if (char === 10) {
      mappings += ';'
      line++
      column = 0
      previousColumn = 0
      lineStart = true
      inWord = false
      continue
    }
    const word = isWordChar(char)
    if (!word || !inWord) {
      if (!lineStart) mappings += ','
      mappings +=
        vlq(column - previousColumn) +
        'A' +
        vlq(line - previousSourceLine) +
        vlq(column - previousSourceColumn)
      previousColumn = column
      previousSourceLine = line
      previousSourceColumn = column
      lineStart = false
    }
    inWord = word
    column++
  }
  return JSON.stringify({
    version: 3,
    sources: [source],
    sourcesContent: [code],
    names: [],
    mappings,
  })
}
