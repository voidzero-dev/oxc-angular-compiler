import { fileURLToPath } from 'node:url'

import type { ReportedError } from './diagnostic.js'

/**
 * What to report for an `error` that Vite's `preprocessCSS` threw for `stylePath`. `source` is the
 * file to name for a style that is no file of its own.
 */
export function styleError(error: unknown, stylePath: string, source = stylePath): ReportedError {
  // Sass has the position in the error and the file in `span`, PostCSS both in `loc`.
  const { message, line, column, loc, span } = error as Error & {
    line?: number
    column?: number
    loc?: { file?: string; line?: number; column?: number }
    span?: { url?: URL }
  }
  const file = span?.url?.protocol === 'file:' ? fileURLToPath(span.url) : (loc?.file ?? stylePath)
  const atLine = line ?? loc?.line
  // An error's own column starts at 1, that of a `loc` at 0.
  const atColumn = column === undefined ? loc?.column : column - 1
  return {
    message: `Failed to preprocess ${source === stylePath ? 'style' : 'an inline style'}: ${source}\n${message}`,
    // A line of an inline style is none of the file it is in.
    loc:
      atLine && !(source !== stylePath && file === stylePath)
        ? { file, line: atLine, column: atColumn || 0 }
        : undefined,
    framed: span !== undefined,
  }
}
