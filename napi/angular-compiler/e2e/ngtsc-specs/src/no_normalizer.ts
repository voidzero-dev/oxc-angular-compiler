/**
 * Replaces upstream's `ngp_emit_normalizer.ts`, whose rules hide differences in behaviour (imports,
 * parentheses, names) next to differences in formatting. The driver prints Oxc's output with
 * TypeScript's printer instead, so there is nothing left to normalise.
 */
const unchanged = (code: string): string => code

export {
  unchanged as canonicalizeStringQuotes,
  unchanged as normalizeNgpEmitForComparison,
  unchanged as normalizeNgpOutputFile,
  unchanged as normalizeNgpSourceMapSegment,
}
