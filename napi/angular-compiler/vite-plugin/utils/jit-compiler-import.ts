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

const LINE_TERMINATOR = /[\n\r\u2028\u2029]/
/** Whitespace other than a line terminator. */
const INLINE_SPACE = /[^\S\n\r\u2028\u2029]/
/** A token that would continue an expression on the line before it. */
const CONTINUATION = new Set('([`+-*%,.?:=<>&|^!~/')
/** The keywords that would, as whole words: `'a'\nin b` is one expression. */
const CONTINUATION_KEYWORD = /^(?:in|instanceof)(?![\p{ID_Continue}$\\])/u

/**
 * The offset after the whitespace and comments at `from`, and whether they
 * hold a line break. Stops at a `/*` that never ends.
 */
function skipTrivia(code: string, from: number): { end: number; newline: boolean } {
  let i = from
  let newline = false
  while (i < code.length) {
    const char = code[i]
    if (LINE_TERMINATOR.test(char)) {
      newline = true
      i++
    } else if (/\s/.test(char)) {
      i++
    } else if (code.startsWith('//', i)) {
      // It ends at any line terminator, not only \n.
      const end = code.slice(i).search(LINE_TERMINATOR)
      i = end === -1 ? code.length : i + end
    } else if (code.startsWith('/*', i)) {
      const end = code.indexOf('*/', i + 2)
      if (end === -1) break
      if (LINE_TERMINATOR.test(code.slice(i, end))) newline = true
      i = end + 2
    } else {
      break
    }
  }
  return { end: i, newline }
}

/** The offset after the string literal that starts at `from`, or -1. */
function stringEnd(code: string, from: number): number {
  const quote = code[from]
  for (let i = from + 1; i < code.length; i++) {
    const char = code[i]
    if (char === '\\') {
      // An escape, or a line continuation.
      i += code.startsWith('\r\n', i + 1) ? 2 : 1
    } else if (char === quote) {
      return i + 1
    } else if (char === '\n' || char === '\r') {
      return -1
    }
  }
  return -1
}

/**
 * Where the import goes: the offset of the first statement, or the end of
 * the code.
 *
 * - After a shebang, which must stay first.
 * - After the leading comments and the directive prologue, also when a
 *   statement follows them on the same line: file pragmas
 *   (`@jsxImportSource`), which the TS/JSX transform reads only before the
 *   first statement, keep working, and `'use strict'` / `'use client'` stay
 *   directives. A directive without `;` counts only when a line break follows
 *   it and the next code cannot continue it (`'a'\n+ b` and `'a'\nin b` are
 *   one expression).
 */
function firstStatement(code: string): number {
  let i = 0
  if (code.startsWith('#!')) {
    // It ends at any line terminator, as a `//` comment does.
    const end = code.search(LINE_TERMINATOR)
    i = end === -1 ? code.length : end
  }
  for (;;) {
    i = skipTrivia(code, i).end
    const char = code[i]
    if (char !== "'" && char !== '"') return i
    const end = stringEnd(code, i)
    if (end === -1) return i
    const after = skipTrivia(code, end)
    if (code[after.end] === ';') {
      i = after.end + 1
    } else if (
      after.end === code.length ||
      (after.newline &&
        !CONTINUATION.has(code[after.end]) &&
        !CONTINUATION_KEYWORD.test(code.slice(after.end, after.end + 11)))
    ) {
      i = after.end
    } else {
      return i
    }
  }
}

interface SourceMapJson {
  mappings: string
  [key: string]: unknown
}

/** `prependImport` of `JIT_COMPILER_MODULE`. */
export function prependJitCompilerImport(
  code: string,
  map: string | null | undefined,
): { code: string; map: string | null } {
  return prependImport(`import '${JIT_COMPILER_MODULE}';`, code, map)
}

/**
 * `code` with `importLine` before its first statement (see `firstStatement`),
 * and `map` (the map from the transform's input to `code`, as JSON) shifted to
 * match.
 *
 * - A statement at the start of its line: the import takes a line of its own
 *   before it, one empty generated line in the mappings.
 * - A statement after a comment or directive on its line: the import ends
 *   that line, and the statement starts the next one; the segments from its
 *   column on move to the new line.
 *
 * Every other position keeps its mapping: a segment's source fields are
 * relative to the segment before, and the segments keep their order.
 */
export function prependImport(
  importLine: string,
  code: string,
  map: string | null | undefined,
): { code: string; map: string | null } {
  const offset = firstStatement(code)
  let lineStart = offset
  while (lineStart > 0 && INLINE_SPACE.test(code[lineStart - 1])) lineStart--
  let line = 0
  for (let i = code.indexOf('\n'); i !== -1 && i < lineStart; i = code.indexOf('\n', i + 1)) line++
  let newCode: string
  // The column where generated line `line` splits, or -1 for a new line `line`.
  let column = -1
  if (lineStart === 0 || code[lineStart - 1] === '\n') {
    newCode = `${code.slice(0, lineStart)}${importLine}\n${code.slice(lineStart)}`
  } else if (offset === code.length) {
    // A file that ends on its shebang, comment or directive, with no newline.
    newCode = `${code}\n${importLine}\n`
    line++
  } else {
    column = offset - (code.lastIndexOf('\n', offset - 1) + 1)
    newCode = `${code.slice(0, offset)}${importLine}\n${code.slice(offset)}`
  }
  if (!map) return { code: newCode, map: null }
  const json = JSON.parse(map) as SourceMapJson
  const lines = json.mappings.split(';')
  if (column === -1) {
    while (lines.length < line) lines.push('')
    lines.splice(line, 0, '')
  } else {
    while (lines.length <= line) lines.push('')
    lines.splice(line, 1, ...splitSegments(lines[line], column))
  }
  json.mappings = lines.join(';')
  return { code: newCode, map: JSON.stringify(json) }
}

const BASE64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

/** The first VLQ value of `segment` and its length in characters. */
function firstVlq(segment: string): [value: number, length: number] {
  let value = 0
  let shift = 0
  for (let i = 0; i < segment.length; i++) {
    const digit = BASE64.indexOf(segment[i])
    value += (digit & 31) * 2 ** shift
    if (!(digit & 32)) return [value % 2 ? -Math.floor(value / 2) : value / 2, i + 1]
    shift += 5
  }
  return [0, segment.length]
}

/**
 * The segments of one generated line, split at `column`: those before it, and
 * those from it on, with the first one's column made relative to the new line.
 */
function splitSegments(line: string, column: number): [string, string] {
  if (!line) return ['', '']
  const segments = line.split(',')
  let generated = 0
  for (let i = 0; i < segments.length; i++) {
    const [delta, length] = firstVlq(segments[i])
    generated += delta
    if (generated >= column) {
      const moved = [vlq(generated - column) + segments[i].slice(length), ...segments.slice(i + 1)]
      return [segments.slice(0, i).join(','), moved.join(',')]
    }
  }
  return [line, '']
}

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
 *
 * `added`: the texts of one line that the transform put into `code`, by their offset in it, in
 * ascending order.
 */
export function identitySourceMap(
  code: string,
  source: string,
  added: readonly (readonly [at: number, text: string])[] = [],
): string {
  let mappings = ''
  let line = 0
  let column = 0
  let previousColumn = 0
  let previousSourceLine = 0
  let previousSourceColumn = 0
  let lineStart = true
  let inWord = false
  let next = 0
  let nextAt = added[0]?.[0]
  /** How far the texts before it have moved the rest of the line. */
  let moved = 0
  for (let i = 0; i < code.length; i++) {
    const char = code.charCodeAt(i)
    while (i === nextAt) {
      moved += added[next][1].length
      nextAt = added[++next]?.[0]
    }
    if (char === 10) {
      mappings += ';'
      line++
      column = 0
      previousColumn = 0
      moved = 0
      lineStart = true
      inWord = false
      continue
    }
    const word = isWordChar(char)
    if (!word || !inWord) {
      if (!lineStart) mappings += ','
      mappings +=
        vlq(column + moved - previousColumn) +
        'A' +
        vlq(line - previousSourceLine) +
        vlq(column - previousSourceColumn)
      previousColumn = column + moved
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
