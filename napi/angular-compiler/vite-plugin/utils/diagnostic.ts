import { existsSync } from 'node:fs'
import { dirname, isAbsolute, join } from 'node:path'

import type { Rolldown } from 'vite'

interface Diagnostic {
  message: string
  helpMessage?: string | null
  codeframe?: string | null
}

/**
 * The text to report for a compiler diagnostic. Rollup shows only this string, so the
 * help text is appended to it: for a template parse error that is where the error is
 * (`file:line:column`).
 */
export function describeDiagnostic(diagnostic: Diagnostic): string {
  return diagnostic.helpMessage
    ? `${diagnostic.message}\n${diagnostic.helpMessage}`
    : diagnostic.message
}

/** One error, with where it is if that is known. */
export interface ReportedError {
  message: string
  /** `line` starts at 1 and `column` at 0, like Rollup's. */
  loc?: { file: string; line: number; column: number }
}

/** What to report for a diagnostic of the compiled file `id`. */
export function reportedDiagnostic(diagnostic: Diagnostic, id: string): ReportedError {
  const message = describeDiagnostic(diagnostic)
  // The help text of a template error, else the header of the code frame.
  const [, file, line, column] =
    /^(.+):(\d+):(\d+)$/.exec(diagnostic.helpMessage ?? '') ??
    /,-\[(.+):(\d+):(\d+)\]/.exec(diagnostic.codeframe ?? '') ??
    []
  if (!file) return { message }
  // An external template has the name of its `templateUrl`, relative to the component.
  const path =
    file === id || (isAbsolute(file) && existsSync(file)) ? file : join(dirname(id), file)
  return { message, loc: { file: path, line: Number(line), column: Number(column) - 1 } }
}

/**
 * All errors of a file as the one error a hook can throw, as `ngc` and the Angular CLI report
 * every error: the messages joined, at the location of the first that has one.
 */
export function combineErrors(errors: ReportedError[]): Rolldown.RollupError | undefined {
  if (errors.length === 0) return undefined
  const loc = errors.find((error) => error.loc)?.loc
  return {
    message: errors.map((error) => error.message).join('\n\n'),
    ...(loc && { id: loc.file, loc }),
  }
}
