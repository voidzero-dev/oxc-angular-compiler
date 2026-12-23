/**
 * Replaces upstream's `ngp_emit_normalizer.ts`, whose rules hide differences in behaviour (imports,
 * parentheses, names) next to differences in formatting. The driver prints Oxc's output with
 * TypeScript's printer instead, so there is nothing to normalise.
 *
 * Only `compliance/full-masked` has something: the documented differences of
 * `e2e/compare/fixtures/known-differences.ts` that most components and NgModules have. Without
 * them, that suite shows the other differences of the same specs.
 */
declare global {
  /** Set by `full_masked_spec.ts` while its specs run. */
  var masksDocumentedDifferences: boolean | undefined
}

const unchanged = (code: string): string => code

const STRING = /"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\[\s\S]|[^`\\])*`/y

/** Where the expression at `start` ends: before the `,` or the bracket that follows it. */
function endOfExpression(code: string, start: number): number {
  let depth = 0
  for (let i = start; i < code.length; i++) {
    const char = code[i]
    STRING.lastIndex = i
    const string = STRING.exec(code)
    if (string !== null) i += string[0].length - 1
    else if ('([{'.includes(char)) depth++
    else if (')]}'.includes(char) && depth-- === 0) return i
    else if (char === ',' && depth === 0) return i
  }
  throw new Error(`No end of the expression in ${code.slice(start, start + 100)}`)
}

/** COMPONENT_DEPS and SELF_DEPENDENCY: a component's `dependencies`. */
function removeDependencies(code: string): string {
  const property = /(?<=[{,…]\s*)dependencies: /g
  let masked = ''
  let last = 0
  for (const { index, 0: name } of code.matchAll(property)) {
    const end = endOfExpression(code, index + name.length)
    const before = code.slice(last, index)
    const isLast = code[end] !== ','
    masked += isLast ? before.replace(/,\s*$/, '') : before
    last = isLast ? end : end + 1
  }
  return masked + code.slice(last)
}

const WRAPPED_SCOPE =
  /\((?:function\s*\(\)|\(\)\s*=>)\s*\{\s*(?:\(typeof ngJitMode === "undefined" \|\| ngJitMode\)\s*&&\s*)?(i0\.ɵɵsetNgModuleScope\([\s\S]*?\);)\s*\}\)\(\);/g

/** NG_MODULE_SCOPE: the function with the `ngJitMode` guard. The call itself stays. */
const unwrapNgModuleScope = (code: string): string => code.replace(WRAPPED_SCOPE, '$1')

export const normalizeNgpEmitForComparison = (code: string): string =>
  unwrapNgModuleScope(removeDependencies(code))

export {
  unchanged as canonicalizeStringQuotes,
  unchanged as normalizeNgpOutputFile,
  unchanged as normalizeNgpSourceMapSegment,
}
