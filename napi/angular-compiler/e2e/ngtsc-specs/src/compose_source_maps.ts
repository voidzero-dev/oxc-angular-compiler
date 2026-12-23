import { decode, encode, type SourceMapSegment } from '@jridgewell/sourcemap-codec'

export interface RawSourceMap {
  version: number
  file?: string
  sourceRoot?: string
  sources: string[]
  sourcesContent?: (string | null)[]
  names: string[]
  mappings: string
}

/**
 * Chains TypeScript's source map (JavaScript to Oxc's output) with Oxc's (its output to the
 * input), like a bundler does.
 *
 * @param sources For each of Oxc's sources, its path in the result.
 */
export function composeSourceMaps(
  outer: RawSourceMap,
  inner: RawSourceMap,
  sources: string[],
): RawSourceMap {
  const innerLines = decode(inner.mappings)
  const mappings = decode(outer.mappings).map((line) => {
    const composed: SourceMapSegment[] = []
    let previous: SourceMapSegment | undefined
    for (const segment of line) {
      if (segment.length === 1) continue
      // The last segment of Oxc's map at or before the position.
      let match: SourceMapSegment | undefined
      for (const candidate of innerLines[segment[2]] ?? []) {
        if (candidate[0] > segment[3]) break
        match = candidate
      }
      // TypeScript maps every token of the code Oxc generated, where ngtsc maps a node's start
      // and end: segments that lead to the same place in Oxc's map are one.
      if (match === undefined || match.length === 1 || match === previous) continue
      previous = match
      composed.push([segment[0], match[1], match[2], match[3]])
    }
    return composed
  })
  return {
    ...outer,
    sources,
    ...(outer.sourcesContent && { sourcesContent: inner.sourcesContent }),
    mappings: encode(mappings),
  }
}
